import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";

import { TestLabStore, computeValidationKey } from "../dist/index.js";

function withStore<T>(fn: (store: TestLabStore, dbPath: string) => T): T {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-hub-test-"));
  const dbPath = path.join(dir, "fullmagvalid.sqlite");
  const artifactsDir = path.join(dir, "artifacts");
  const store = new TestLabStore({ dbPath, artifactsDir });
  try {
    return fn(store, dbPath);
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
}

function seedSimpleSolverScenario(store: TestLabStore, id = "scn-dedup-fdm") {
  const ref = store.registerReferenceArtifact({
    name: `ref-${id}`,
    unit: "J",
    source_description: "Analytical reference",
    approved_by: "dev-a",
    data: { energy: -1.0 },
  });
  return store.createScenarioDraft({
    scenario_id: id,
    title: "Dedup FDM parity",
    goal: "Verify cross-developer run deduplication",
    author: "dev-a",
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-solver-cpu",
    timeout_s: 120,
    steps: [{ step_id: "run", action: "Run solver" }],
    assertions: [
      { assertion_id: "ok", step_id: "run", kind: "solver.completed" },
      {
        assertion_id: "energy",
        step_id: "run",
        kind: "numeric.close",
        actual: { artifact: "output/result.json", field: "energy" },
        reference: { field: "energy", source: "analytical", sha256: ref.sha256 },
        unit: "J",
        atol: 1e-6,
        rtol: 1e-4,
      },
    ],
  });
}

describe("FullMagValid Hub SQLite persistence (migration 007: auth, tokens, dedup, GH issues)", () => {
  it("stores only SHA-256 hashes for sessions and API tokens and enforces immediate revocation", () => {
    withStore((store, dbPath) => {
      const userA = store.upsertGitHubUser({
        github_id: 1001,
        github_login: "MateuszZelent",
        display_name: "Mateusz Zelent",
        avatar_url: "https://avatars.githubusercontent.com/u/1001",
        role: "admin",
      });
      const userB = store.upsertGitHubUser({
        github_id: 1002,
        github_login: "dev-b",
        display_name: "Dev B",
        avatar_url: null,
        role: "member",
      });

      const { rawToken: sessRaw, session } = store.createUserSession(userA.user_id, 3600);
      assert.ok(sessRaw.length >= 40);
      assert.equal(store.resolveUserSession(sessRaw)?.user.github_login, "MateuszZelent");
      assert.equal(store.resolveUserSession("wrong-session"), null);

      const { rawToken: apiRaw, token } = store.createApiToken({
        owner_user_id: userA.user_id,
        label: "GPU Workstation Lab 1",
        scopes: ["worker:solver", "reporter"],
        worker_id: "lab1-solver-gpu",
        worker_type: "runner-solver",
        allowed_environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(apiRaw.startsWith("fmv_"));
      assert.equal(token.token_prefix, apiRaw.slice(0, 12));
      assert.equal(store.resolveApiToken(apiRaw)?.token_id, token.token_id);

      // Verify raw secrets are NEVER persisted in SQLite.
      const inspectDb = new DatabaseSync(dbPath, { readOnly: true });
      try {
        const sessRow = inspectDb
          .prepare("SELECT token_hash FROM user_sessions WHERE session_id = ?")
          .get(session.session_id) as { token_hash: string };
        assert.notEqual(sessRow.token_hash, sessRaw);
        assert.equal(sessRow.token_hash.length, 64);

        const tokRow = inspectDb
          .prepare("SELECT token_hash FROM api_tokens WHERE token_id = ?")
          .get(token.token_id) as { token_hash: string };
        assert.notEqual(tokRow.token_hash, apiRaw);
        assert.equal(tokRow.token_hash.length, 64);
      } finally {
        inspectDb.close();
      }

      // Member B cannot revoke Admin A's token.
      assert.equal(store.revokeApiToken(token.token_id, userB.user_id, false), false);
      assert.ok(store.resolveApiToken(apiRaw));

      // Owner A revokes token -> immediate invalidation.
      assert.equal(store.revokeApiToken(token.token_id, userA.user_id, false), true);
      assert.equal(store.resolveApiToken(apiRaw), null);

      // Session revocation works immediately.
      store.revokeUserSession(sessRaw);
      assert.equal(store.resolveUserSession(sessRaw), null);
    });
  });

  it("deduplicates clean commit runs across developers (in_progress -> cache_hit), supports force_rerun, and isolates dirty runs", () => {
    withStore((store) => {
      seedSimpleSolverScenario(store, "scn-dedup-fdm");
      const commitSha = "a".repeat(40);

      assert.equal(
        computeValidationKey({
          commitSha,
          targetDirty: true,
          scenarioId: "scn-dedup-fdm",
          packageSha256: "b".repeat(64),
          requestedProfile: "fullmag-solver-cpu",
        }),
        null,
      );
      assert.equal(
        computeValidationKey({
          commitSha: "short",
          targetDirty: false,
          scenarioId: "scn-dedup-fdm",
          packageSha256: "b".repeat(64),
          requestedProfile: "fullmag-solver-cpu",
        }),
        null,
      );

      // Developer A starts a clean run on commit aaaa...
      const first = store.enqueueRun({
        scenario_id: "scn-dedup-fdm",
        environment_id: "env-fullmag-solver",
        target_checkout: "master",
        target_commit: commitSha,
        target_dirty: false,
        requested_by: "dev-a",
        machine_id: "workstation-a",
      });
      assert.equal(first.dedup_status, "executed");
      assert.equal(first.run.target_commit, commitSha);
      assert.equal(first.run.target_dirty, false);
      assert.ok(first.run.validation_key);

      // Developer B requests the same commit while Developer A is still queued/running -> in_progress dedup!
      const second = store.enqueueRun({
        scenario_id: "scn-dedup-fdm",
        environment_id: "env-fullmag-solver",
        target_checkout: "master",
        target_commit: commitSha,
        target_dirty: false,
        requested_by: "dev-b",
        machine_id: "workstation-b",
      });
      assert.equal(second.dedup_status, "in_progress");
      assert.equal(second.reused, true);
      assert.equal(second.run.lab_run_id, first.run.lab_run_id);

      // Dirty local checkout by Developer C MUST NOT hit cache and MUST NOT get a shared validation_key.
      const dirty = store.enqueueRun({
        scenario_id: "scn-dedup-fdm",
        environment_id: "env-fullmag-solver",
        target_checkout: "feat/local",
        target_commit: commitSha,
        target_dirty: true,
        requested_by: "dev-c",
        machine_id: "workstation-c",
      });
      assert.equal(dirty.dedup_status, "executed");
      assert.notEqual(dirty.run.lab_run_id, first.run.lab_run_id);
      assert.equal(dirty.run.target_dirty, true);
      assert.equal(dirty.run.validation_key, null);

      // Complete Developer A's run as passed.
      store.registerWorker({
        worker_id: "w-1",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      const claimed = store.claimNextAttempt({
        worker_id: "w-1",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      assert.equal(claimed?.lab_run_id, first.run.lab_run_id);
      store.uploadAttemptArtifact(claimed!.attempt_id, {
        worker_id: "w-1",
        lease_token: claimed!.lease_token,
        lease_generation: claimed!.lease_generation,
        relative_path: "output/result.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "J", energy: -1.0 }), "utf8").toString("base64"),
      });
      const completed = store.completeAttempt(claimed!.attempt_id, {
        worker_id: "w-1",
        lease_token: claimed!.lease_token,
        lease_generation: claimed!.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_execution_id: "fullmag-run-dedup-1",
        resolved_profile: "fullmag-solver-cpu",
        resolved_lane: "fdm_cpu",
        build_identity: {
          built_at_utc: "2026-12-07T10:00:00Z",
          git_commit: commitSha,
          worktree_state: "clean",
          source_snapshot_sha256: "f".repeat(64),
        },
        solver_duration_ms: 120,
        telemetry: {
          target_execution_id: "fullmag-run-dedup-1",
          requested_profile: "fullmag-solver-cpu",
          resolved_profile: "fullmag-solver-cpu",
          telemetry_profile_version: "telemetry/v1-cpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.1,
          cpu_avg_pct: 50,
          cpu_peak_pct: 80,
          ram_peak_bytes: 64 * 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(completed.verdict, "passed");

      // Developer B now gets cache_hit referencing Developer A's completed run!
      const cached = store.enqueueRun({
        scenario_id: "scn-dedup-fdm",
        environment_id: "env-fullmag-solver",
        target_checkout: "master",
        target_commit: commitSha,
        target_dirty: false,
        requested_by: "dev-b",
      });
      assert.equal(cached.dedup_status, "cache_hit");
      assert.equal(cached.reused, true);
      assert.equal(cached.run.lab_run_id, first.run.lab_run_id);
      assert.equal(cached.run.verdict, "passed");

      // force_rerun=true creates a fresh execution even when cached!
      const forced = store.enqueueRun({
        scenario_id: "scn-dedup-fdm",
        environment_id: "env-fullmag-solver",
        target_checkout: "master",
        target_commit: commitSha,
        target_dirty: false,
        force_rerun: true,
        requested_by: "dev-b",
      });
      assert.equal(forced.dedup_status, "executed");
      assert.equal(forced.reused, false);
      assert.notEqual(forced.run.lab_run_id, first.run.lab_run_id);
    });
  });

  it("tracks one deduplicated open GitHub issue link per (scenario_id, profile) and closes cleanly", () => {
    withStore((store) => {
      seedSimpleSolverScenario(store, "scn-gh-1");
      assert.equal(store.getOpenGitHubIssueLink("scn-gh-1", "fullmag-solver-cpu"), null);

      const link = store.upsertGitHubIssueLink({
        scenario_id: "scn-gh-1",
        profile: "fullmag-solver-cpu",
        repo: "MateuszZelent/fullmag",
        issue_number: 701,
        issue_url: "https://github.com/MateuszZelent/fullmag/issues/701",
        last_lab_run_id: "run_1",
        last_commit_sha: "c".repeat(40),
        state: "open",
      });
      assert.equal(link.issue_number, 701);
      assert.equal(store.getOpenGitHubIssueLink("scn-gh-1", "fullmag-solver-cpu")?.issue_number, 701);

      const closed = store.upsertGitHubIssueLink({
        scenario_id: "scn-gh-1",
        profile: "fullmag-solver-cpu",
        repo: "MateuszZelent/fullmag",
        issue_number: 701,
        issue_url: "https://github.com/MateuszZelent/fullmag/issues/701",
        last_lab_run_id: "run_2",
        last_commit_sha: "d".repeat(40),
        state: "closed",
      });
      assert.equal(closed.state, "closed");
      assert.equal(store.getOpenGitHubIssueLink("scn-gh-1", "fullmag-solver-cpu"), null);
    });
  });

  it("Phase 0 Bug 1: blocks passed verdict and shared cache poisoning when worker executes commit B instead of requested commit A", () => {
    withStore((store) => {
      seedSimpleSolverScenario(store, "scn-sha-guard");
      const shaA = "a".repeat(40);
      const shaB = "b".repeat(40);

      const ordered = store.enqueueRun({
        scenario_id: "scn-sha-guard",
        environment_id: "env-fullmag-solver",
        target_checkout: "master",
        target_commit: shaA,
        target_dirty: false,
        requested_by: "dev-a",
      });
      assert.equal(ordered.run.requested_commit_sha, shaA);
      assert.ok(ordered.run.validation_key);

      store.registerWorker({
        worker_id: "w-sha",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      const claimed = store.claimNextAttempt({
        worker_id: "w-sha",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(claimed);

      // Worker executes commit B instead of requested commit A!
      store.updateAttemptStage(claimed!.attempt_id, {
        worker_id: "w-sha",
        lease_token: claimed!.lease_token,
        lease_generation: claimed!.lease_generation,
        stage_key: "checkout_build",
        status: "completed",
        target_commit: shaB,
        target_software_version: `master@${shaB.slice(0, 8)}`,
      });
      store.uploadAttemptArtifact(claimed!.attempt_id, {
        worker_id: "w-sha",
        lease_token: claimed!.lease_token,
        lease_generation: claimed!.lease_generation,
        relative_path: "output/result.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "J", energy: -1.0 }), "utf8").toString("base64"),
      });

      const finished = store.completeAttempt(claimed!.attempt_id, {
        worker_id: "w-sha",
        lease_token: claimed!.lease_token,
        lease_generation: claimed!.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_confirmed_stopped: true,
        target_execution_id: "exec-sha-1",
        resolved_profile: "fullmag-solver-cpu",
        solver_duration_ms: 50,
        telemetry: {
          target_execution_id: "exec-sha-1",
          requested_profile: "fullmag-solver-cpu",
          resolved_profile: "fullmag-solver-cpu",
          telemetry_profile_version: "telemetry/v1-cpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.1,
          cpu_avg_pct: 50,
          cpu_peak_pct: 80,
          ram_peak_bytes: 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });

      // Verdict MUST NOT be passed, and validation_key MUST be cleared so A never receives B's result from cache!
      assert.equal(finished.verdict, "infra_error");
      assert.equal(finished.commit_mismatch, true);
      assert.equal(finished.requested_commit_sha, shaA);
      assert.equal(finished.executed_commit_sha, shaB);
      assert.equal(finished.validation_key, null);

      const retryA = store.enqueueRun({
        scenario_id: "scn-sha-guard",
        environment_id: "env-fullmag-solver",
        target_checkout: "master",
        target_commit: shaA,
        target_dirty: false,
        requested_by: "dev-b",
      });
      assert.equal(retryA.reused, false);
      assert.equal(retryA.dedup_status, "executed");
      assert.notEqual(retryA.run.lab_run_id, ordered.run.lab_run_id);
    });
  });

  it("Phase 0 Bug 2: fails closed when a required pipeline stage has its only scenario deleted before run", () => {
    withStore((store) => {
      seedSimpleSolverScenario(store, "scn-pipe-only");
      const pipe = store.createPipeline({
        name: "Release Gate",
        stages: [
          {
            stage_id: "gate",
            name: "Required Gate",
            scenario_ids: ["scn-pipe-only"],
            depends_on: [],
            required: true,
          },
        ],
      });

      // Delete the only required scenario before starting the pipeline.
      store.deleteScenario("scn-pipe-only");

      const { pipeline_run } = store.startPipelineRun(pipe.pipeline_id, {
        target_checkout: "master",
        target_commit: "c".repeat(40),
      });
      assert.equal(pipeline_run.status, "completed");
      assert.equal(pipeline_run.verdict, "failed");
      assert.equal(pipeline_run.stages[0]?.status, "failed");
      assert.match(pipeline_run.stages[0]?.blocked_reason ?? "", /MISSING_REQUIRED_SCENARIO|EMPTY_REQUIRED_STAGE/);
    });
  });

  it("Phase 0 Bug 3: fails numeric.close when actual is 2 T and reference artifact is 2 A/m (even with zero tolerance)", () => {
    withStore((store) => {
      const refAm = store.registerReferenceArtifact({
        name: "ref-field-am",
        unit: "A/m",
        source_description: "Reference in A/m",
        approved_by: "physicist",
        data: { field: 2 },
      });
      store.createScenarioDraft({
        scenario_id: "scn-unit-guard",
        title: "Unit mismatch guard",
        goal: "Ensure 2 T vs 2 A/m fails",
        author: "physicist",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        timeout_s: 60,
        steps: [{ step_id: "s1", action: "Compute field" }],
        assertions: [
          { assertion_id: "a_done", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a_field",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "output/field.json", field: "field" },
            reference: { field: "field", source: "ref-am", sha256: refAm.sha256 },
            unit: "T",
            atol: 0,
            rtol: 0,
          },
        ],
      });

      const { run } = store.enqueueRun({
        scenario_id: "scn-unit-guard",
        environment_id: "env-fullmag-solver",
      });
      store.registerWorker({
        worker_id: "w-unit",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      const claimed = store.claimNextAttempt({
        worker_id: "w-unit",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      assert.equal(claimed?.lab_run_id, run.lab_run_id);
      store.uploadAttemptArtifact(claimed!.attempt_id, {
        worker_id: "w-unit",
        lease_token: claimed!.lease_token,
        lease_generation: claimed!.lease_generation,
        relative_path: "output/field.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "T", field: 2 }), "utf8").toString("base64"),
      });
      const completed = store.completeAttempt(claimed!.attempt_id, {
        worker_id: "w-unit",
        lease_token: claimed!.lease_token,
        lease_generation: claimed!.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_confirmed_stopped: true,
        target_execution_id: "exec-unit-1",
        resolved_profile: "fullmag-solver-cpu",
        solver_duration_ms: 40,
        telemetry: {
          target_execution_id: "exec-unit-1",
          requested_profile: "fullmag-solver-cpu",
          resolved_profile: "fullmag-solver-cpu",
          telemetry_profile_version: "telemetry/v1-cpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.1,
          cpu_avg_pct: 40,
          cpu_peak_pct: 70,
          ram_peak_bytes: 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });

      assert.equal(completed.verdict, "failed");
      const numEv = completed.attempts[0]?.evidence.find((e) => e.assertion_id === "a_field");
      assert.equal(numEv?.passed, false);
      assert.equal(numEv?.deviation?.reason, "UNIT_MISMATCH");
      assert.equal(numEv?.deviation?.actual_unit, "T");
      assert.equal(numEv?.deviation?.reference_unit, "A/m");
      assert.equal(numEv?.deviation?.assertion_unit, "T");
    });
  });

  it("Phase 0: suite_runs freezes composition and inherits target_commit cleanly", () => {
    withStore((store) => {
      seedSimpleSolverScenario(store, "scn-suite-1");
      const suite = store.createSuite({
        name: "Smoke Suite",
        scenario_ids: ["scn-suite-1"],
      });
      const sha = "e".repeat(40);
      const { suite_run, runs } = store.runSuite(suite.suite_id, {
        target_checkout: "master",
        target_commit: sha,
        target_dirty: false,
      });
      assert.equal(suite_run.target_commit, sha);
      assert.equal(suite_run.total_count, 1);
      assert.equal(runs.length, 1);
      assert.equal(runs[0]?.requested_commit_sha, sha);
    });
  });
});

it("keeps explicitly targeted MicroLab work separate from local claims and cached runs", () => {
  withStore(store => {
    seedSimpleSolverScenario(store);
    const input = {
      scenario_id: "scn-dedup-fdm", environment_id: "env-fullmag-solver",
      target_commit: "a".repeat(40), requested_by: "operator",
    };
    const local = store.enqueueRun(input);
    const node = "microlab-pcss";
    const worker = { worker_id: "pcss", worker_type: "runner-solver" as const,
      node_id: node, capabilities: ["cpu", "microlab"] };
    assert.equal(store.claimNextAttempt(worker), null);
    const remote = store.enqueueRun({ ...input, requested_node_id: node });
    assert.notEqual(remote.run.lab_run_id, local.run.lab_run_id);
    assert.equal(store.claimNextAttempt({ ...worker, worker_id: "other", node_id: "microlab-other" }), null);
    assert.equal(store.claimNextAttempt(worker)?.lab_run_id, remote.run.lab_run_id);
    assert.throws(() => store.enqueueRun({ ...input, requested_node_id: node, target_dirty: true }), /MicroLab/);
  });
});

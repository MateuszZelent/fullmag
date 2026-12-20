import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { gzipSync } from "node:zlib";

import {
  evaluateScenarioFreshness,
  matchesGlobPattern,
  TestLabStore,
} from "../dist/index.js";

function withStore<T>(fn: (store: TestLabStore) => T): T {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-v2-"));
  const store = new TestLabStore({
    dbPath: path.join(dir, "fmv.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  });
  try {
    return fn(store);
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("Git comparison storage", () => {
  const base_sha = "3".repeat(40);
  const head_sha = "4".repeat(40);
  const files = Array.from({ length: 2400 }, (_, i) => `testlab/cases/zażółć/"${i}"/reference.mx3`);
  const diff = { base_sha, head_sha, status: "ahead", ahead_by: 3, behind_by: 0,
    changed_files: files, source: "provisioner_git" } as const;
  const job = { node_id: "eos", lane: "fast_rpc", payload: { rpc_kind: "git_diff_files", base_sha, head_sha } } as const;
  const result = { changed_files: files, files, ahead_by: 3, truncated: false };

  it("keeps complete Git paths and RPC results across restarts without storing large repeated lists verbatim", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-git-"));
    const options = { dbPath: path.join(dir, "hub.sqlite"), artifactsDir: path.join(dir, "artifacts") };
    try {
      const store = new TestLabStore(options);
      let jobId: string;
      try {
        const saved = store.upsertCommitDiff({ ...diff, changed_files: [...files, "  ", files[0]!] });
        assert.deepEqual(saved.changed_files, files);
        jobId = store.enqueueProvisionJob(job).job_id;
        const claim = store.claimNextProvisionJob({ node_id: "eos", lanes: ["fast_rpc"], claimed_by: "worker" });
        assert.equal(claim?.job_id, jobId);
        const done = store.completeProvisionJob({ job_id: jobId, claimed_by: "worker", status: "completed", result });
        assert.deepEqual(done.result, result);
      } finally {
        store.close();
      }
      const reopened = new TestLabStore(options);
      try {
        assert.deepEqual(reopened.getCommitDiff(base_sha, head_sha)?.changed_files, files);
        assert.deepEqual(reopened.getProvisionJob(jobId)?.result, result);
        const db = reopened["db"];
        const stored = db.prepare(`SELECT octet_length(changed_files_json) AS paths, octet_length(result_json) AS rpc,
            json_valid(changed_files_json) AND json_valid(result_json) AS valid
          FROM commit_diffs CROSS JOIN provision_jobs`).get()!;
        assert.equal(stored.valid, 1);
        assert.ok(Number(stored.paths) < Buffer.byteLength(JSON.stringify(files)) / 3);
        assert.ok(Number(stored.rpc) < Buffer.byteLength(JSON.stringify(result)) / 3);
      } finally {
        reopened.close();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("reads legacy JSON, keeps small diffs and unrelated jobs plain, and rejects damaged comparisons", () => {
    withStore((store) => {
      const db = store["db"];
      const readPaths = () => String(db.prepare("SELECT changed_files_json FROM commit_diffs").get()!.changed_files_json);
      const readResult = (id: string) => String(db.prepare("SELECT result_json FROM provision_jobs WHERE job_id = ?").get(id)!.result_json);
      const changePaths = db.prepare("UPDATE commit_diffs SET changed_files_json = ?");
      store.upsertCommitDiff(diff);
      const packed = JSON.parse(readPaths());
      assert.equal(typeof packed, "string");
      changePaths.run(JSON.stringify(packed.slice(0, -16)));
      assert.throws(() => store.getCommitDiff(base_sha, head_sha));
      const overLimit = JSON.stringify(["a".repeat(4 * 1024 * 1024)]);
      changePaths.run(JSON.stringify("fmv-git-gzip-v1:" + gzipSync(overLimit).toString("base64")));
      assert.throws(() => store.getCommitDiff(base_sha, head_sha), { code: "ERR_BUFFER_TOO_LARGE" });
      changePaths.run(JSON.stringify(files));
      assert.deepEqual(store.getCommitDiff(base_sha, head_sha)?.changed_files, files);
      store.upsertCommitDiff({ ...diff, changed_files: ["testlab/README.md"] });
      assert.equal(readPaths(), '["testlab/README.md"]');
      const noop = store.createCompletedNoopProvisionJob({ ...job, result });
      assert.deepEqual(noop.result, result);
      assert.equal(typeof JSON.parse(readResult(noop.job_id)), "string");
      db.prepare("UPDATE provision_jobs SET result_json = ? WHERE job_id = ?").run(JSON.stringify(result), noop.job_id);
      assert.deepEqual(store.getProvisionJob(noop.job_id)?.result, result);
      const translation = store.createCompletedNoopProvisionJob({
        ...job, payload: { rpc_kind: "translate_mx3" }, result: { python_script: packed, files },
      });
      assert.equal(readResult(translation.job_id), JSON.stringify({ python_script: packed, files }));
    });
  });
});

describe("Hub lease supervisor history queries", () => {
  it("uses the time cursor for master outcomes and the run index for GPU events", (t) => {
    withStore((store) => {
      const scenario_id = "supervisor-history";
      store.syncDeclarativeCatalog([{
        scenario_id, title: "Supervisor history", goal: "Keep lease supervision responsive",
        mode: "solver_headless", target: "fullmag-repo-unit", profile: "repo-unit-isolated",
        test_level: "unit", purposes: ["pr_gate"], product_area: "storage_build",
        evidence_tier: "source_unit", execution_adapter: "repo_command", repo_suite_key: "supervisor-history",
        steps: [{ step_id: "s1", action: "Run" }],
        assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
      }]);
      const runs = ["master", "refs/heads/master", "origin/master", "unrelated"].map((ref_name, index) =>
        store.ingestExternalReport({
          scenario_id, provider: "github_actions", external_run_id: String(1000 + index),
          ref_name, commit_sha: String(index + 1).repeat(40), verdict: "passed",
          cases: [{ name: "history", status: "passed" }],
        }).run,
      );
      const db = store["db"];
      // Equal timestamps must still use insertion order, not the randomly assigned run ID.
      db.exec("UPDATE lab_runs SET created_at = '2026-01-01T00:00:00.000Z'");
      const fault = runs[0]!.attempts[0]!.attempt_id;
      const clean = runs[1]!.attempts[0]!.attempt_id;
      db.prepare(`UPDATE run_attempts SET status = 'failed', verdict = 'infra_error',
                  allocated_gpu_uuid = 'GPU-test', allocated_node_id = 'eos' WHERE attempt_id IN (?, ?)`)
        .run(fault, clean);
      db.prepare(`INSERT INTO attempt_events (event_id, lab_run_id, attempt_id, seq, event_type, message, created_at)
                  VALUES ('fault', ?, ?, 999, 'warning', 'Xid 79', '2026-01-01T00:00:01.000Z')`)
        .run(runs[0]!.lab_run_id, fault);
      const prepare = t.mock.method(db, "prepare");
      const outcomes = store.listRecentMasterRunOutcomes(2);
      const faults = store.listRecentGpuHardwareFaultAttempts();
      const queries = prepare.mock.calls.map(call => call.arguments[0]);
      prepare.mock.restore();
      assert.deepEqual(outcomes.map(row => row.lab_run_id), [runs[2]!.lab_run_id, runs[1]!.lab_run_id]);
      assert.deepEqual(faults.map(row => row.attempt_id), [fault]);
      const recentSql = queries.find(sql => /FROM lab_runs\b/i.test(sql));
      const eventsSql = queries.find(sql => /(?:FROM|JOIN) attempt_events\b/i.test(sql));
      assert.ok(recentSql && eventsSql);
      const explain = (sql: string, value: string | number) =>
        db.prepare("EXPLAIN QUERY PLAN " + sql).all(value).map(row => row.detail).join("\n");
      assert.match(explain(recentSql, 2), /USING INDEX idx_lab_runs_cursor/);
      const plan = explain(eventsSql, fault);
      assert.match(plan, /SEARCH .*USING INDEX idx_events_run_seq/);
      assert.doesNotMatch(plan, /USE TEMP B-TREE/);
    });
  });
});

describe("FullMagValid v2: Continuous Remote Freshness & Path-Impact Analysis", () => {
  it("matches repository globs accurately and classifies current / stale_unrelated / needs_rerun", () => {
    assert.equal(matchesGlobPattern("crates/fullmag-engine/src/llg.rs", "crates/fullmag-engine/**"), true);
    assert.equal(matchesGlobPattern("crates/fullmag-fdm-cpu/src/demag.rs", "crates/fullmag-fdm-*/**"), true);
    assert.equal(matchesGlobPattern("docs/physics/0100-intro.md", "crates/fullmag-engine/**"), false);

    const shaOld = "a".repeat(40);
    const shaNew = "b".repeat(40);

    // 1. Current (green)
    const current = evaluateScenarioFreshness({
      scenario_id: "sp4-fdm",
      product_area: "fdm",
      active_version_id: "sp4-fdm@v1",
      ref_name: "master",
      remote_head_sha: shaNew,
      remote_head_date: "2026-12-07T12:00:00Z",
      last_verified_run: {
        lab_run_id: "run_1",
        verdict: "passed",
        executed_commit_sha: shaNew,
        version_id: "sp4-fdm@v1",
        created_at: "2026-12-07T12:05:00Z",
      },
      commit_diff: null,
    });
    assert.equal(current.status, "current");
    assert.equal(current.commits_behind, 0);

    // 2. Unrelated changes (yellow / stale_unrelated) — docs & control-room only
    const unrelated = evaluateScenarioFreshness({
      scenario_id: "sp4-fdm",
      product_area: "fdm",
      active_version_id: "sp4-fdm@v1",
      ref_name: "master",
      remote_head_sha: shaNew,
      remote_head_date: "2026-12-07T12:00:00Z",
      last_verified_run: {
        lab_run_id: "run_1",
        verdict: "passed",
        executed_commit_sha: shaOld,
        version_id: "sp4-fdm@v1",
        created_at: "2026-12-06T12:00:00Z",
      },
      commit_diff: {
        base_sha: shaOld,
        head_sha: shaNew,
        status: "ahead",
        ahead_by: 3,
        behind_by: 0,
        changed_files: ["docs/readme.md", "apps/control-room/src/App.tsx"],
        source: "github_api",
        synced_at: "2026-12-07T12:01:00Z",
      },
    });
    assert.equal(unrelated.status, "stale_unrelated");
    assert.equal(unrelated.commits_behind, 3);
    assert.equal(unrelated.impacting_files.length, 0);
    assert.equal(unrelated.unrelated_files_count, 2);

    // 3. Direct engine change (RED / needs_rerun)
    const impacted = evaluateScenarioFreshness({
      scenario_id: "sp4-fdm",
      product_area: "fdm",
      active_version_id: "sp4-fdm@v1",
      ref_name: "master",
      remote_head_sha: shaNew,
      remote_head_date: "2026-12-07T12:00:00Z",
      last_verified_run: {
        lab_run_id: "run_1",
        verdict: "passed",
        executed_commit_sha: shaOld,
        version_id: "sp4-fdm@v1",
        created_at: "2026-12-06T12:00:00Z",
      },
      commit_diff: {
        base_sha: shaOld,
        head_sha: shaNew,
        status: "ahead",
        ahead_by: 2,
        behind_by: 0,
        changed_files: ["docs/readme.md", "crates/fullmag-engine/src/llg.rs"],
        source: "github_api",
        synced_at: "2026-12-07T12:01:00Z",
      },
    });
    assert.equal(impacted.status, "needs_rerun");
    assert.deepEqual(impacted.impacting_files, ["crates/fullmag-engine/src/llg.rs"]);
    assert.equal(impacted.unrelated_files_count, 1);

    // 4. Scenario definition version changed -> RED / needs_rerun
    const driftedVersion = evaluateScenarioFreshness({
      scenario_id: "sp4-fdm",
      product_area: "fdm",
      active_version_id: "sp4-fdm@v2",
      ref_name: "master",
      remote_head_sha: shaNew,
      remote_head_date: "2026-12-07T12:00:00Z",
      last_verified_run: {
        lab_run_id: "run_1",
        verdict: "passed",
        executed_commit_sha: shaNew,
        version_id: "sp4-fdm@v1",
        created_at: "2026-12-07T12:00:00Z",
      },
      commit_diff: null,
    });
    assert.equal(driftedVersion.status, "needs_rerun");
    assert.equal(driftedVersion.scenario_version_changed, true);
  });

  it("enqueues only impacted (needs_rerun) scenarios pinned to remote master HEAD", (t) => {
    withStore((store) => {
      const sha1 = "1".repeat(40);
      const sha2 = "2".repeat(40);

      store.syncDeclarativeCatalog([
        {
          scenario_id: "unit-storage-guard",
          title: "Storage guard unit suite",
          goal: "Verify storage preflight guards",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          test_level: "unit",
          purposes: ["smoke", "pr_gate"],
          product_area: "storage_build",
          evidence_tier: "source_unit",
          execution_adapter: "repo_command",
          repo_suite_key: "contract-guard-storage",
          watch_paths: ["scripts/fullmag_storage.py", "scripts/test_fullmag_storage.py"],
          steps: [{ step_id: "s1", action: "Run storage unittest" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
        {
          scenario_id: "unit-docs-guard",
          title: "Docs guard unit suite",
          goal: "Verify docs links",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          test_level: "contract",
          purposes: ["pr_gate"],
          product_area: "docs_contracts",
          evidence_tier: "source_unit",
          execution_adapter: "repo_command",
          repo_suite_key: "docs-guard",
          watch_paths: ["docs/**"],
          steps: [{ step_id: "s1", action: "Run docs checks" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);

      // Both passed on sha1
      store.ingestExternalReport({
        scenario_id: "unit-storage-guard",
        provider: "github_actions",
        external_run_id: "1001",
        ref_name: "master",
        commit_sha: sha1,
        verdict: "passed",
        cases: [{ name: "test_storage", status: "passed" }],
      });
      store.ingestExternalReport({
        scenario_id: "unit-docs-guard",
        provider: "github_actions",
        external_run_id: "1002",
        ref_name: "master",
        commit_sha: sha1,
        verdict: "passed",
        cases: [{ name: "test_docs", status: "passed" }],
      });

      // Remote master advances to sha2 touching ONLY scripts/fullmag_storage.py
      store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: sha2,
        commit_date: "2026-12-07T14:00:00Z",
        source: "github_api",
      });
      // Check the query issued by the poller, including the path where no pairs are missing.
      const db = store["db"];
      const prepare = t.mock.method(db, "prepare");
      assert.deepEqual(store.getMissingDiffPairs(), [{ base_sha: sha1, head_sha: sha2 }]);
      const query = prepare.mock.calls.map(call => call.arguments[0]).find(sql => /FROM lab_runs\b/i.test(sql));
      prepare.mock.restore();
      assert.ok(query);
      const plan = db.prepare(`EXPLAIN QUERY PLAN ${query}`).all("master", "master");
      assert.match(JSON.stringify(plan), /idx_lab_runs_scenario_(ref_)?diff_base/);
      assert.doesNotMatch(JSON.stringify(plan), /USE TEMP B-TREE FOR DISTINCT/);

      store.upsertCommitDiff({
        base_sha: sha1,
        head_sha: sha2,
        status: "ahead",
        ahead_by: 1,
        behind_by: 0,
        changed_files: ["scripts/fullmag_storage.py"],
        source: "github_api",
      });

      // Discovering missing comparisons must not load and parse any cached file lists.
      const readFullDiff = store.getCommitDiff;
      try {
        store.getCommitDiff = () => { throw new Error("unnecessary diff hydration"); };
        assert.deepEqual(store.getMissingDiffPairs(), []);
      } finally {
        store.getCommitDiff = readFullDiff;
      }
      assert.equal(store.getScenarioFreshness("unit-storage-guard", "master")?.status, "needs_rerun");
      assert.equal(store.getScenarioFreshness("unit-docs-guard", "master")?.status, "stale_unrelated");

      const rerunOut = store.enqueueImpactedScenarios({ ref_name: "master", requested_by: "kkingstoun" });
      assert.equal(rerunOut.target_commit, sha2);
      assert.equal(rerunOut.enqueued.length, 1);
      assert.equal(rerunOut.enqueued[0]?.scenario_id, "unit-storage-guard");
      assert.equal(rerunOut.enqueued[0]?.requested_commit_sha, sha2);
    });
  });

  it("bounds getMissingDiffPairs to latest verified scenario baselines, prunes obsolete commit_diffs, and reverts undelivered claims cleanly", () => {
    withStore((store) => {
      const db = store["db"];
      const syncMode = db.prepare("PRAGMA synchronous;").get() as { synchronous?: number };
      assert.equal(Number(syncMode.synchronous), 1, "WAL mode must use PRAGMA synchronous = NORMAL (1)");

      const shaOld = "a".repeat(40);
      const shaLatest = "b".repeat(40);
      const shaMaster = "c".repeat(40);
      const shaRetiredHead = "d".repeat(40);

      store.syncDeclarativeCatalog([
        {
          scenario_id: "unit-diff-bound",
          title: "Diff bound check",
          goal: "Ensure obsolete historical SHAs do not accumulate in commit_diffs",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          test_level: "unit",
          purposes: ["pr_gate"],
          product_area: "storage_build",
          evidence_tier: "source_unit",
          execution_adapter: "external_ci",
          watch_paths: ["scripts/**"],
          steps: [{ step_id: "s1", action: "Run unit check" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);

      // Older run followed by newer run on the same scenario
      store.ingestExternalReport({
        scenario_id: "unit-diff-bound",
        provider: "github_actions",
        external_run_id: "2001",
        ref_name: "master",
        commit_sha: shaOld,
        verdict: "passed",
        finished_at: "2026-12-01T10:00:00.000Z",
        cases: [{ name: "old", status: "passed" }],
      });
      store.ingestExternalReport({
        scenario_id: "unit-diff-bound",
        provider: "github_actions",
        external_run_id: "2002",
        ref_name: "master",
        commit_sha: shaLatest,
        verdict: "passed",
        finished_at: "2026-12-02T10:00:00.000Z",
        cases: [{ name: "latest", status: "passed" }],
      });

      store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: shaMaster,
        source: "github_api",
      });

      // Only shaLatest (not superseded shaOld) is requested against shaMaster
      assert.deepEqual(store.getMissingDiffPairs("master"), [
        { base_sha: shaLatest, head_sha: shaMaster },
      ]);

      // Batch upsert + prune obsolete head_sha while retaining active remote_refs head
      const upserted = store.upsertCommitDiffsBatch([
        {
          base_sha: shaLatest,
          head_sha: shaMaster,
          status: "ahead",
          ahead_by: 1,
          behind_by: 0,
          changed_files: ["scripts/a.py"],
          source: "provisioner_git",
        },
        {
          base_sha: shaOld,
          head_sha: shaRetiredHead,
          status: "ahead",
          ahead_by: 2,
          behind_by: 0,
          changed_files: ["scripts/b.py"],
          source: "provisioner_git",
        },
      ]);
      assert.equal(upserted, 2);

      // Backdate two retired diffs and verify startup grace + bounded maxRows + full force prune
      const shaRetiredHead2 = "6".repeat(40);
      store.upsertCommitDiffsBatch([
        {
          base_sha: shaOld,
          head_sha: shaRetiredHead2,
          status: "ahead",
          ahead_by: 3,
          behind_by: 0,
          changed_files: ["scripts/c.py"],
          source: "provisioner_git",
        },
      ]);
      db.prepare("UPDATE commit_diffs SET synced_at = ? WHERE head_sha IN (?, ?)").run(
        "2026-12-01T00:00:00.000Z",
        shaRetiredHead,
        shaRetiredHead2,
      );
      // Startup grace window prevents immediate non-forced pruning right after boot
      assert.equal(store.pruneObsoleteCommitDiffs({ maxAgeHours: 24 }), 0);
      // Bounded non-forced batch after throttle interval deletes at most maxRows per call
      const bounded = store.pruneObsoleteCommitDiffs({
        maxAgeHours: 24,
        nowMs: Date.now() + 60 * 60 * 1000,
        maxRows: 1,
      });
      assert.equal(bounded, 1);
      // Forced prune clears the remaining obsolete row while retaining active remote_refs head
      const pruned = store.pruneObsoleteCommitDiffs({
        force: true,
        maxAgeHours: 24,
        nowMs: Date.parse("2026-12-05T00:00:00.000Z"),
      });
      assert.equal(pruned, 1);
      assert.equal(store.getCommitDiff(shaOld, shaRetiredHead), null);
      assert.equal(store.getCommitDiff(shaOld, shaRetiredHead2), null);
      assert.ok(store.getCommitDiff(shaLatest, shaMaster));

      // Verify releaseUndeliveredClaim restores queued state, frees exclusive reservations, and keeps fencing
      store.createScenarioDraft({
        scenario_id: "ui-ghost-claim-check",
        title: "UI Ghost Claim Guard",
        goal: "Verify undelivered claim rollback",
        author: "tester",
        mode: "ui",
        ui_scope: "interface_only",
        target: "fullmag-control-room",
        test_level: "ui_e2e",
        product_area: "control_room",
        purposes: ["regression"],
        entrypoint_source: "export default async function() {}",
        steps: [{ step_id: "open", action: "open" }],
        assertions: [
          {
            assertion_id: "a_ui",
            step_id: "open",
            kind: "ui.visible",
            locator: { test_id: "viewport-canvas" },
            expected: true,
          },
        ],
      });
      store.registerWorker({
        worker_id: "runner-ui-ghost",
        worker_type: "runner-ui",
        node_id: "eos",
        supported_modes: ["ui"],
        capabilities: ["chromium", "playwright", "trace-zip", "solver-evidence-read", "fullmag-checkout-provision"],
        environment_ids: ["env-fullmag-ui"],
      });
      const { run } = store.enqueueRun({
        scenario_id: "ui-ghost-claim-check",
        environment_id: "env-fullmag-ui",
        target_commit: shaMaster,
        requested_target_kind: "commit_sha",
        provision_mode: "none",
      });
      const claim1 = store.claimNextAttempt({
        worker_id: "runner-ui-ghost",
        worker_type: "runner-ui",
        node_id: "eos",
        supported_modes: ["ui"],
        capabilities: ["chromium", "playwright", "trace-zip", "solver-evidence-read", "fullmag-checkout-provision"],
        environment_ids: ["env-fullmag-ui"],
      });
      assert.ok(claim1);
      assert.equal(claim1.lease_generation, 1);
      assert.equal(store.getRun(run.lab_run_id)?.status, "running");

      // Wrong generation is rejected
      assert.equal(store.releaseUndeliveredClaim(claim1.attempt_id, "runner-ui-ghost", 99), false);
      // Matching generation reverts cleanly to queued and frees browser_session reservation
      assert.equal(store.releaseUndeliveredClaim(claim1.attempt_id, "runner-ui-ghost", 1), true);
      const afterRelease = store.getRun(run.lab_run_id)!;
      assert.equal(afterRelease.status, "queued");
      assert.equal(afterRelease.attempts[0]?.status, "queued");
      assert.equal(afterRelease.attempts[0]?.claimed_by_worker_id, null);

      // Re-claim succeeds immediately with monotonic generation 2 (old gen 1 stays fenced)
      const claim2 = store.claimNextAttempt({
        worker_id: "runner-ui-ghost",
        worker_type: "runner-ui",
        node_id: "eos",
        supported_modes: ["ui"],
        capabilities: ["chromium", "playwright", "trace-zip", "solver-evidence-read", "fullmag-checkout-provision"],
        environment_ids: ["env-fullmag-ui"],
      });
      assert.ok(claim2);
      assert.equal(claim2.attempt_id, claim1.attempt_id);
      assert.equal(claim2.lease_generation, 2);

      // Once running (heartbeat received), releaseUndeliveredClaim refuses to revert
      store.heartbeatAttempt(claim2.attempt_id, {
        worker_id: "runner-ui-ghost",
        lease_token: claim2.lease_token,
        lease_generation: claim2.lease_generation,
      });
      assert.equal(store.releaseUndeliveredClaim(claim2.attempt_id, "runner-ui-ghost", 2), false);

      // Verify per-attempt attempt_logs rolling cap (<= 2000 lines, preserving head + tail)
      for (let batch = 0; batch < 5; batch += 1) {
        const lines = Array.from({ length: 500 }, (_, idx) => ({
          stage_key: "execution" as const,
          stream: "stdout" as const,
          line: `line-${batch * 500 + idx}`,
        }));
        store.appendAttemptLogs(claim2.attempt_id, {
          worker_id: "runner-ui-ghost",
          lease_token: claim2.lease_token,
          lease_generation: claim2.lease_generation,
          lines,
        });
      }
      const logCountRow = db
        .prepare("SELECT COUNT(*) AS cnt FROM attempt_logs WHERE attempt_id = ?")
        .get(claim2.attempt_id) as { cnt?: number };
      assert.equal(Number(logCountRow.cnt), 2000, "attempt_logs must cap at 2000 lines per attempt");
      const headLogs = db
        .prepare("SELECT line FROM attempt_logs WHERE attempt_id = ? ORDER BY log_id ASC LIMIT 10")
        .all(claim2.attempt_id) as Array<{ line?: string }>;
      const lastLog = db
        .prepare("SELECT line FROM attempt_logs WHERE attempt_id = ? ORDER BY log_id DESC LIMIT 1")
        .get(claim2.attempt_id) as { line?: string };
      assert.ok(
        headLogs.some((r) => r.line === "line-0"),
        "earliest startup header lines must be preserved",
      );
      assert.equal(lastLog.line, "line-2499", "latest failure tail lines must be preserved");

      // Verify pruneDatabaseBloat cleans old exploratory logs & passed CI cases while keeping recent/failed ones
      const oldJob = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "cleanup",
        payload: { test: true },
      });
      db.prepare(
        "UPDATE provision_jobs SET status = 'completed', finished_at = ?, updated_at = ? WHERE job_id = ?",
      ).run("2026-11-01T00:00:00.000Z", "2026-11-01T00:00:00.000Z", oldJob.job_id);
      const bloatReport = store.pruneDatabaseBloat({
        nowMs: Date.parse("2026-12-10T00:00:00.000Z"),
        keepRecentProvisionJobs: 0,
        provisionJobMaxAgeDays: 7,
      });
      assert.equal(bloatReport.provision_jobs_deleted, 1);
    });

    // Verify cancel_requested_at on a claimed attempt causes releaseUndeliveredClaim to finalize as cancelled
    withStore((store) => {
      const shaMaster = "c".repeat(40);
      store.createScenarioDraft({
        scenario_id: "ui-cancel-undelivered",
        title: "UI Cancel Undelivered",
        goal: "Verify cancelled run is not re-queued on undelivered claim",
        author: "tester",
        mode: "ui",
        ui_scope: "interface_only",
        target: "fullmag-control-room",
        test_level: "ui_e2e",
        product_area: "control_room",
        purposes: ["regression"],
        entrypoint_source: "export default async function() {}",
        steps: [{ step_id: "open", action: "open" }],
        assertions: [
          {
            assertion_id: "a_ui",
            step_id: "open",
            kind: "ui.visible",
            locator: { test_id: "viewport-canvas" },
            expected: true,
          },
        ],
      });
      store.registerWorker({
        worker_id: "runner-ui-cancel",
        worker_type: "runner-ui",
        node_id: "eos",
        supported_modes: ["ui"],
        capabilities: ["chromium", "playwright", "trace-zip", "solver-evidence-read", "fullmag-checkout-provision"],
        environment_ids: ["env-fullmag-ui"],
      });
      const { run } = store.enqueueRun({
        scenario_id: "ui-cancel-undelivered",
        environment_id: "env-fullmag-ui",
        target_commit: shaMaster,
        requested_target_kind: "commit_sha",
        provision_mode: "none",
      });
      const claim = store.claimNextAttempt({
        worker_id: "runner-ui-cancel",
        worker_type: "runner-ui",
        node_id: "eos",
        supported_modes: ["ui"],
        capabilities: ["chromium", "playwright", "trace-zip", "solver-evidence-read", "fullmag-checkout-provision"],
        environment_ids: ["env-fullmag-ui"],
      });
      assert.ok(claim);
      store.cancelRun(run.lab_run_id, "operator");
      assert.equal(store.releaseUndeliveredClaim(claim.attempt_id, "runner-ui-cancel", claim.lease_generation), true);
      const after = store.getRun(run.lab_run_id)!;
      assert.equal(after.status, "cancelled");
      assert.equal(after.verdict, "cancelled");
      assert.equal(after.attempts[0]?.status, "cancelled");
    });
  });
});

describe("FullMagValid v2: Graduated Evidence Tiers, Regression Summary & CI Ingest", () => {
  it("enforces runtime_solver lane matching, rejects fabricated exec_ IDs, and flags unknown snapshots", () => {
    withStore((store) => {
      const ref = store.registerReferenceArtifact({
        name: "ref-sp4",
        unit: "1",
        source_description: "SP4",
        approved_by: "physicist",
        data: { mx: 0.9 },
      });
      store.createScenarioDraft({
        scenario_id: "fullmag-sp4-gpu",
        title: "SP4 GPU lane test",
        goal: "Ensure GPU lane cannot fall back silently to CPU",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-gpu",
        requested_lane: "fdm_gpu",
        evidence_tier: "runtime_solver",
        steps: [{ step_id: "s1", action: "Run SP4 on GPU" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "out.json", field: "mx" },
            reference: { field: "mx", sha256: ref.sha256 },
            unit: "1",
            atol: 1e-3,
            rtol: 1e-3,
          },
        ],
      });

      const sha = "a".repeat(40);
      store.registerWorker({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        capabilities: ["gpu", "nvidia-telemetry"],
        environment_ids: ["env-fullmag-solver-gpu"],
      });

      // Case 1: Worker reports resolved_lane='fdm_cpu' for requested 'fdm_gpu' -> MUST FAIL (LANE_MISMATCH)!
      store.enqueueRun({
        scenario_id: "fullmag-sp4-gpu",
        environment_id: "env-fullmag-solver-gpu",
        requested_profile: "fullmag-solver-gpu",
        requested_lane: "fdm_gpu",
        target_commit: sha,
        force_rerun: true,
      });
      const claim1 = store.claimNextAttempt({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        capabilities: ["gpu", "nvidia-telemetry"],
        environment_ids: ["env-fullmag-solver-gpu"],
      })!;
      store.uploadAttemptArtifact(claim1.attempt_id, {
        worker_id: "w-gpu",
        lease_token: claim1.lease_token,
        lease_generation: claim1.lease_generation,
        relative_path: "out.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", mx: 0.9 })).toString("base64"),
      });
      const done1 = store.completeAttempt(claim1.attempt_id, {
        worker_id: "w-gpu",
        lease_token: claim1.lease_token,
        lease_generation: claim1.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_execution_id: "fullmag-run-001",
        resolved_profile: "fullmag-solver-gpu",
        resolved_lane: "fdm_cpu",
        build_identity: {
          built_at_utc: "2026-12-07T11:00:00Z",
          git_commit: sha,
          worktree_state: "clean",
          source_snapshot_sha256: "unknown",
        },
        solver_duration_ms: 80,
        telemetry: {
          target_execution_id: "fullmag-run-001",
          requested_profile: "fullmag-solver-gpu",
          resolved_profile: "fullmag-solver-gpu",
          telemetry_profile_version: "telemetry/v1-gpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.1,
          cpu_avg_pct: 40,
          cpu_peak_pct: 50,
          ram_peak_bytes: 1024 * 1024,
          gpu_device_id: "gpu-0",
          gpu_driver_version: "560",
          gpu_avg_util_pct: 75,
          gpu_peak_util_pct: 90,
          vram_peak_bytes: 256 * 1024 * 1024,
          telemetry_jsonl_path: null,
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(done1.verdict, "failed");
      assert.equal(done1.provenance_completeness, "incomplete_snapshot");
      assert.ok(done1.missing_provenance_fields?.includes("build_identity.source_snapshot_sha256"));
      assert.ok(done1.attempts[0]?.result?.verification_reasons.some((r) => r.startsWith("LANE_MISMATCH")));

      // Case 2: Worker fabricates target_execution_id='exec_fake123' -> incomplete (UNVERIFIED_EXECUTION_ID)
      store.enqueueRun({
        scenario_id: "fullmag-sp4-gpu",
        environment_id: "env-fullmag-solver-gpu",
        requested_profile: "fullmag-solver-gpu",
        requested_lane: "fdm_gpu",
        target_commit: sha,
        force_rerun: true,
      });
      const claim2 = store.claimNextAttempt({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        gpu_devices: [{ uuid: "GPU-UNIT-0", model: "NVIDIA GPU", index: 0 }],
        capabilities: ["gpu", "nvidia-telemetry"],
        environment_ids: ["env-fullmag-solver-gpu"],
      })!;
      store.uploadAttemptArtifact(claim2.attempt_id, {
        worker_id: "w-gpu",
        lease_token: claim2.lease_token,
        lease_generation: claim2.lease_generation,
        relative_path: "out.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", mx: 0.9 })).toString("base64"),
      });
      const done2 = store.completeAttempt(claim2.attempt_id, {
        worker_id: "w-gpu",
        lease_token: claim2.lease_token,
        lease_generation: claim2.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_execution_id: "exec_fake123",
        resolved_profile: "fullmag-solver-gpu",
        resolved_lane: "fdm_gpu",
        build_identity: {
          built_at_utc: "2026-12-07T11:00:00Z",
          git_commit: sha,
          worktree_state: "clean",
          source_snapshot_sha256: "d".repeat(64),
        },
        solver_duration_ms: 80,
        telemetry: {
          target_execution_id: "exec_fake123",
          requested_profile: "fullmag-solver-gpu",
          resolved_profile: "fullmag-solver-gpu",
          telemetry_profile_version: "telemetry/v1-gpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.1,
          cpu_avg_pct: 40,
          cpu_peak_pct: 50,
          ram_peak_bytes: 1024 * 1024,
          gpu_device_id: "gpu-0",
          gpu_driver_version: "560",
          gpu_avg_util_pct: 75,
          gpu_peak_util_pct: 90,
          vram_peak_bytes: 256 * 1024 * 1024,
          telemetry_jsonl_path: null,
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(done2.verdict, "incomplete");
      assert.ok(done2.attempts[0]?.result?.verification_reasons.includes("UNVERIFIED_EXECUTION_ID"));
      assert.equal(done2.allocated_gpu_uuid, "GPU-UNIT-0");
      assert.equal(done2.confirmed_gpu_uuid, null);
      assert.equal(done2.attempts[0]?.result?.gpu_uuid, null);
      assert.ok(done2.attempts[0]?.result?.verification_reasons.includes("GPU_UUID_UNVERIFIED"));
      const trends = store.getStudyCheckoutTrends({ scenarioId: "fullmag-sp4-gpu", gpuUuid: "GPU-UNIT-0" });
      assert.deepEqual(trends.available_gpus, []);
      assert.deepEqual(trends.series, []);
    });
  });

  it("enforces strict non-mutating CI ingest, idempotent replay vs new run_attempt, and regression summary diff", () => {
    withStore((store) => {
      // Unknown scenario MUST be rejected
      assert.throws(() => {
        store.ingestExternalReport({
          scenario_id: "unknown-ci-scenario",
          provider: "github_actions",
          external_run_id: "9001",
          commit_sha: "a".repeat(40),
          verdict: "passed",
          cases: [{ name: "t1", status: "passed" }],
        });
      }, /nie istnieje w katalogu FullMagValid/);

      store.syncDeclarativeCatalog([
        {
          scenario_id: "contract-guard-storage",
          title: "Contract Guard Storage",
          goal: "Run storage guards",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          test_level: "unit",
          purposes: ["smoke", "pr_gate"],
          product_area: "storage_build",
          evidence_tier: "source_unit",
          execution_adapter: "repo_command",
          repo_suite_key: "contract-guard-storage",
          steps: [{ step_id: "s1", action: "Run storage tests" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);

      const shaPass = "1".repeat(40);
      const shaFail = "2".repeat(40);

      // 1. PASS on shaPass (attempt 1)
      const first = store.ingestExternalReport({
        scenario_id: "contract-guard-storage",
        provider: "github_actions",
        external_run_id: "5001",
        external_run_attempt: 1,
        job_name: "storage-guards (ubuntu-latest)",
        external_job_url: "https://github.com/MateuszZelent/fullmag/actions/runs/5001",
        ref_name: "master",
        commit_sha: shaPass,
        verdict: "passed",
        started_at: "2026-12-07T09:00:00Z",
        finished_at: "2026-12-07T09:00:10Z",
        cases: [
          { name: "test_root_resolution", status: "passed", duration_ms: 12 },
          { name: "test_worktree_cleanup", status: "passed", duration_ms: 15 },
        ],
      });
      assert.equal(first.deduplicated, false);
      assert.equal(first.run.verdict, "passed");

      // Re-sending identical report keeps 1 observation (deduplicated=true)
      const replay = store.ingestExternalReport({
        scenario_id: "contract-guard-storage",
        provider: "github_actions",
        external_run_id: "5001",
        external_run_attempt: 1,
        job_name: "storage-guards (ubuntu-latest)",
        ref_name: "master",
        commit_sha: shaPass,
        verdict: "passed",
        cases: [
          { name: "test_root_resolution", status: "passed", duration_ms: 12 },
          { name: "test_worktree_cleanup", status: "passed", duration_ms: 15 },
        ],
      });
      assert.equal(replay.deduplicated, true);
      assert.equal(replay.run.lab_run_id, first.run.lab_run_id);

      // Re-running workflow (external_run_attempt = 2) creates a distinct observation!
      const rerunAttempt = store.ingestExternalReport({
        scenario_id: "contract-guard-storage",
        provider: "github_actions",
        external_run_id: "5001",
        external_run_attempt: 2,
        job_name: "storage-guards (ubuntu-latest)",
        ref_name: "master",
        commit_sha: shaPass,
        verdict: "passed",
        started_at: "2026-12-07T09:10:00Z",
        finished_at: "2026-12-07T09:10:12Z",
        cases: [
          { name: "test_root_resolution", status: "passed", duration_ms: 11 },
          { name: "test_worktree_cleanup", status: "passed", duration_ms: 14 },
        ],
      });
      assert.equal(rerunAttempt.deduplicated, false);
      assert.notEqual(rerunAttempt.run.lab_run_id, first.run.lab_run_id);

      // 2. Regression FAIL on shaFail
      const failed = store.ingestExternalReport({
        scenario_id: "contract-guard-storage",
        provider: "github_actions",
        external_run_id: "5002",
        external_run_attempt: 1,
        job_name: "storage-guards (ubuntu-latest)",
        external_job_url: "https://github.com/MateuszZelent/fullmag/actions/runs/5002",
        ref_name: "master",
        commit_sha: shaFail,
        verdict: "failed",
        started_at: "2026-12-07T10:00:00Z",
        finished_at: "2026-12-07T10:00:08Z",
        cases: [
          { name: "test_root_resolution", status: "passed", duration_ms: 10 },
          {
            name: "test_worktree_cleanup",
            status: "failed",
            duration_ms: 9,
            message: "Expected stray target check to fail closed",
          },
        ],
      });
      assert.equal(failed.run.verdict, "failed");

      // Golden Acceptance Criterion: history + regression summary pinpoints exact changed case!
      const history = store.listScenarioHistory("contract-guard-storage");
      assert.equal(history.total, 3);
      assert.equal(history.items[0]?.executed_commit_sha, shaFail);
      assert.equal(history.items[0]?.cases_total, 2);
      assert.equal(history.items[0]?.cases_failed, 1);

      const summary = store.getScenarioRegressionSummary("contract-guard-storage", { branch: "master" });
      assert.equal(summary.state, "regressed");
      assert.equal(summary.last_comparable_pass?.executed_commit_sha, shaPass);
      assert.equal(summary.first_failure?.executed_commit_sha, shaFail);
      assert.equal(summary.changed_cases.length, 1);
      assert.equal(summary.changed_cases[0]?.name, "test_worktree_cleanup");
      assert.equal(summary.changed_cases[0]?.pass_status, "passed");
      assert.equal(summary.changed_cases[0]?.fail_status, "failed");

      // Regression Matrix
      const matrix = store.getRegressionMatrix({ branch: "master" });
      assert.equal(matrix.rows.length, 1);
      assert.equal(matrix.rows[0]?.cells[shaFail]?.verdict, "failed");
      assert.equal(matrix.rows[0]?.cells[shaPass]?.verdict, "passed");
    });
  });

  it("enforces hardening invariants: CI ingest tier checks, URL/SHA validation, behind/diverged unknown, runSuite idempotency, and binary mismatch", () => {
    withStore((store) => {
      // 1. behind/diverged diff MUST classify as unknown (fail-closed, never stale_unrelated)
      const behindFreshness = evaluateScenarioFreshness({
        scenario_id: "fdm-test",
        product_area: "fdm",
        active_version_id: "fdm-test@v1",
        ref_name: "master",
        remote_head_sha: "b".repeat(40),
        remote_head_date: "2026-12-07T12:00:00Z",
        last_verified_run: {
          lab_run_id: "r1",
          verdict: "passed",
          executed_commit_sha: "a".repeat(40),
          version_id: "fdm-test@v1",
          created_at: "2026-12-07T10:00:00Z",
        },
        commit_diff: {
          base_sha: "a".repeat(40),
          head_sha: "b".repeat(40),
          status: "behind",
          ahead_by: 0,
          behind_by: 3,
          changed_files: [],
          source: "github_api",
          synced_at: "2026-12-07T12:00:00Z",
        },
      });
      assert.equal(behindFreshness.status, "unknown");

      // 2. Register a strict runtime_solver scenario and test CI ingest cannot forge PASS or poison cache
      store.syncDeclarativeCatalog([
        {
          scenario_id: "strict-fdm-solver",
          title: "Strict FDM Solver",
          goal: "Verify FDM CPU physics",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-cpu",
          test_level: "physics_validation",
          purposes: ["regression"],
          product_area: "fdm",
          evidence_tier: "runtime_solver",
          execution_adapter: "fullmag_solver",
          requested_lane: "fdm_cpu",
          entrypoint_source: "import fullmag as fm\nstudy = fm.study('strict_fdm_solver')\n",
          steps: [{ step_id: "s1", action: "Run FDM" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "out.json", field: "mx" },
              reference: { field: "mx", source: "sp4" },
              expected_value: 1,
              unit: "1",
              atol: 1e-3,
              rtol: 1e-3,
            },
          ],
        },
      ]);

      // Reject all-zero SHA and non-https external_job_url
      assert.throws(() => {
        store.ingestExternalReport({
          scenario_id: "strict-fdm-solver",
          provider: "github_actions",
          external_run_id: "z1",
          commit_sha: "0".repeat(40),
          verdict: "passed",
        });
      }, /commit_sha/);

      assert.throws(() => {
        store.ingestExternalReport({
          scenario_id: "strict-fdm-solver",
          provider: "github_actions",
          external_run_id: "z2",
          external_job_url: "javascript:alert(1)",
          commit_sha: "c".repeat(40),
          verdict: "passed",
        });
      }, /https:\/\//);

      // Missing build_identity / target_execution_id / resolved_lane on runtime_solver downgrades PASS -> incomplete and skips cache
      const forged = store.ingestExternalReport({
        scenario_id: "strict-fdm-solver",
        provider: "github_actions",
        external_run_id: "z3",
        commit_sha: "c".repeat(40),
        verdict: "passed",
      });
      assert.equal(forged.run.verdict, "incomplete");
      const cacheCheck = store.lookupValidationCache({
        scenario_id: "strict-fdm-solver",
        target_commit: "c".repeat(40),
        requested_lane: "fdm_cpu",
      });
      assert.equal(cacheCheck.status, "miss");

      // 3. runSuite idempotent replay returns existing suite_run without UNIQUE constraint error
      const suite = store.createSuite({
        name: "Idem Suite",
        scenario_ids: ["strict-fdm-solver"],
      });
      const sr1 = store.runSuite(suite.suite_id, {
        target_commit: "d".repeat(40),
        idempotency_key: "suite-idem-001",
      });
      const sr2 = store.runSuite(suite.suite_id, {
        target_commit: "d".repeat(40),
        idempotency_key: "suite-idem-001",
      });
      assert.equal(sr2.suite_run.suite_run_id, sr1.suite_run.suite_run_id);

      // 4. BINARY_COMMIT_MISMATCH detected when worker checkout SHA differs from binary build_identity.git_commit
      store.registerWorker({
        worker_id: "w-cpu-bin",
        worker_type: "runner-solver",
        capabilities: ["cpu"],
        environment_ids: ["env-fullmag-solver"],
      });
      const enqBin = store.enqueueRun({
        scenario_id: "strict-fdm-solver",
        environment_id: "env-fullmag-solver",
        requested_lane: "fdm_cpu",
        force_rerun: true,
      });
      assert.equal(enqBin.reused, false);
      const claimBin = store.claimNextAttempt({
        worker_id: "w-cpu-bin",
        worker_type: "runner-solver",
        capabilities: ["cpu"],
        environment_ids: ["env-fullmag-solver"],
      })!;
      const completedBin = store.completeAttempt(claimBin.attempt_id, {
        worker_id: "w-cpu-bin",
        lease_token: claimBin.lease_token,
        lease_generation: claimBin.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        executed_commit_sha: "1".repeat(40),
        target_execution_id: "fullmag-run-bin-1",
        resolved_lane: "fdm_cpu",
        build_identity: {
          built_at_utc: "2026-12-07T10:00:00Z",
          git_commit: "2".repeat(40),
          worktree_state: "dirty",
          source_snapshot_sha256: "e".repeat(64),
        },
      });
      assert.equal(completedBin.verdict, "infra_error");
      assert.equal(completedBin.commit_mismatch, true);
      assert.equal(completedBin.target_dirty, true);
    });
  });

  it("accepts server-trusted solver-equivalent binary commits on clean checkouts and rejects untrusted binary SHAs", () => {
    withStore((store) => {
      const ref = store.registerReferenceArtifact({
        name: "ref-equiv-bin",
        unit: "1",
        source_description: "Unit test reference",
        approved_by: "physicist",
        data: { mx: 1.0 },
      });
      store.syncDeclarativeCatalog([
        {
          scenario_id: "equiv-fdm-solver",
          title: "Equivalent Binary FDM Solver",
          goal: "Verify server-trusted solver-equivalent binary reuse.",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-cpu",
          test_level: "physics_validation",
          purposes: ["regression"],
          product_area: "fdm",
          evidence_tier: "runtime_solver",
          execution_adapter: "fullmag_solver",
          requested_lane: "fdm_cpu",
          entrypoint_source: "import fullmag as fm\nstudy = fm.study('equiv_fdm_solver')\n",
          steps: [{ step_id: "s1", action: "Run FDM" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "observables.json", field: "mx" },
              reference: { field: "mx", sha256: ref.sha256 },
              unit: "1",
              atol: 1e-3,
              rtol: 1e-3,
            },
          ],
        },
      ]);
      store.registerWorker({
        worker_id: "w-cpu-equiv",
        worker_type: "runner-solver",
        capabilities: ["cpu"],
        environment_ids: ["env-fullmag-solver"],
      });

      const checkoutSha = "3".repeat(40);
      const binarySha = "4".repeat(40);

      // 1. Server-trusted solver-equivalent binary commit passes cleanly
      const enqTrusted = store.enqueueRun({
        scenario_id: "equiv-fdm-solver",
        environment_id: "env-fullmag-solver",
        requested_lane: "fdm_cpu",
        target_commit: checkoutSha,
        force_rerun: true,
      });
      assert.equal(enqTrusted.reused, false);
      const claimTrusted = store.claimNextAttempt({
        worker_id: "w-cpu-equiv",
        worker_type: "runner-solver",
        capabilities: ["cpu"],
        environment_ids: ["env-fullmag-solver"],
      })!;
      assert.ok(claimTrusted);
      store.uploadAttemptArtifact(claimTrusted.attempt_id, {
        worker_id: "w-cpu-equiv",
        lease_token: claimTrusted.lease_token,
        lease_generation: claimTrusted.lease_generation,
        kind: "json",
        relative_path: "observables.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", mx: 1.0 }), "utf8").toString("base64"),
      });
      const completedTrusted = store.completeAttempt(
        claimTrusted.attempt_id,
        {
          worker_id: "w-cpu-equiv",
          lease_token: claimTrusted.lease_token,
          lease_generation: claimTrusted.lease_generation,
          status: "completed",
          target_confirmed_stopped: true,
          verify_artifacts: true,
          solver_completed: true,
          executed_commit_sha: checkoutSha,
          target_execution_id: "run-session-trusted-1",
          resolved_profile: "fullmag-solver-cpu",
          resolved_lane: "fdm_cpu",
          solver_duration_ms: 50,
          build_identity: {
            built_at_utc: "2026-12-12T13:49:18Z",
            git_commit: binarySha,
            worktree_state: "clean",
            source_snapshot_sha256: "f".repeat(64),
          },
          telemetry: {
            target_execution_id: "run-session-trusted-1",
            requested_profile: "fullmag-solver-cpu",
            resolved_profile: "fullmag-solver-cpu",
            telemetry_profile_version: "telemetry/v1-cpu",
            telemetry_complete: true,
            missing_required_metrics: [],
            cpu_time_s: 0.1,
            cpu_avg_pct: 40,
            cpu_peak_pct: 50,
            ram_peak_bytes: 1024 * 1024,
            gpu_device_id: null,
            gpu_driver_version: null,
            gpu_avg_util_pct: null,
            gpu_peak_util_pct: null,
            vram_peak_bytes: null,
            telemetry_jsonl_path: null,
            telemetry_jsonl_sha256: null,
          },
        },
        {
          trustedEquivalentBinaryCommitSha: binarySha,
          trustedEquivalentCheckoutCommitSha: checkoutSha,
        },
      );
      assert.equal(completedTrusted.verdict, "passed");
      assert.equal(completedTrusted.commit_mismatch, false);

      // 2. Different/untrusted binary SHA must still fail closed with BINARY_COMMIT_MISMATCH
      const enqWrongBin = store.enqueueRun({
        scenario_id: "equiv-fdm-solver",
        environment_id: "env-fullmag-solver",
        requested_lane: "fdm_cpu",
        target_commit: checkoutSha,
        force_rerun: true,
      });
      assert.equal(enqWrongBin.reused, false);
      const claimWrongBin = store.claimNextAttempt({
        worker_id: "w-cpu-equiv",
        worker_type: "runner-solver",
        capabilities: ["cpu"],
        environment_ids: ["env-fullmag-solver"],
      })!;
      assert.ok(claimWrongBin);
      const completedWrongBin = store.completeAttempt(
        claimWrongBin.attempt_id,
        {
          worker_id: "w-cpu-equiv",
          lease_token: claimWrongBin.lease_token,
          lease_generation: claimWrongBin.lease_generation,
          status: "completed",
          target_confirmed_stopped: true,
          verify_artifacts: true,
          solver_completed: true,
          executed_commit_sha: checkoutSha,
          target_execution_id: "run-session-wrong-1",
          resolved_lane: "fdm_cpu",
          build_identity: {
            built_at_utc: "2026-12-12T13:49:18Z",
            git_commit: "5".repeat(40),
            worktree_state: "clean",
            source_snapshot_sha256: "f".repeat(64),
          },
        },
        {
          trustedEquivalentBinaryCommitSha: binarySha,
          trustedEquivalentCheckoutCommitSha: checkoutSha,
        },
      );
      assert.equal(completedWrongBin.verdict, "infra_error");
      assert.equal(completedWrongBin.commit_mismatch, true);
    });
  });

  it("coalesces batch remote ref upserts into at most one SSE event and emits zero events when unchanged", () => {
    withStore((store) => {
      const remoteEvents: unknown[] = [];
      const unsubscribe = store.subscribe((msg) => {
        if (msg.type === "remote.updated") {
          remoteEvents.push(msg.payload);
        }
      });
      try {
        const refs = Array.from({ length: 120 }, (_, i) => ({
          ref_name: i === 0 ? "master" : `branch-${i}`,
          ref_kind: "branch" as const,
          commit_sha: `${i.toString(16).padStart(4, "0")}${"a".repeat(36)}`,
          source: "provisioner_git" as const,
        }));

        const first = store.upsertRemoteRefsBatch(refs);
        assert.equal(first.upserted, 120);
        assert.equal(first.changed, 120);
        assert.equal(remoteEvents.length, 1);

        // Identical re-sync emits ZERO SSE events
        const second = store.upsertRemoteRefsBatch(refs);
        assert.equal(second.upserted, 120);
        assert.equal(second.changed, 0);
        assert.equal(remoteEvents.length, 1);

        // Changing one ref emits exactly ONE coalesced SSE event
        const mutated = refs.map((r, idx) =>
          idx === 0 ? { ...r, commit_sha: "b".repeat(40) } : r,
        );
        const third = store.upsertRemoteRefsBatch(mutated);
        assert.equal(third.changed, 1);
        assert.equal(remoteEvents.length, 2);
      } finally {
        unsubscribe();
      }
    });
  });

  it("evaluates freshness across 100 scenarios and 2100 changed files without blocking the event loop", () => {
    const changedFiles = Array.from({ length: 2100 }, (_, i) =>
      i === 1500
        ? "crates/fullmag-fdm-cpu/src/demag_fft.rs"
        : `docs/reports/2026/sample_file_${i}/nested/output_${i}.md`,
    );
    const t0 = performance.now();
    for (let s = 0; s < 100; s += 1) {
      const res = evaluateScenarioFreshness({
        scenario_id: `perf-scenario-${s}`,
        product_area: "fdm",
        watch_paths: null,
        active_version_id: "v1",
        ref_name: "master",
        remote_head_sha: "5".repeat(40),
        remote_head_date: "2026-12-08T00:00:00Z",
        last_verified_run: {
          lab_run_id: `run-${s}`,
          verdict: "passed",
          executed_commit_sha: "a".repeat(40),
          version_id: "v1",
          created_at: "2026-12-07T00:00:00Z",
        },
        commit_diff: {
          base_sha: "a".repeat(40),
          head_sha: "5".repeat(40),
          status: "ahead",
          ahead_by: 313,
          behind_by: 0,
          changed_files: changedFiles,
          source: "provisioner_git",
          synced_at: "2026-12-08T09:26:16Z",
        },
      });
      assert.equal(res.status, "needs_rerun");
      assert.deepEqual(res.impacting_files, ["crates/fullmag-fdm-cpu/src/demag_fft.rs"]);
    }
    const elapsedMs = performance.now() - t0;
    assert.ok(elapsedMs < 500, `Expected < 500 ms for 100x2100 freshness evaluation, got ${elapsedMs.toFixed(1)} ms`);
  });
});

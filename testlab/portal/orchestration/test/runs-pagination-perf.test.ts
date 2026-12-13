import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { performance } from "node:perf_hooks";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";

import { ActivityTouchBuffer, TestLabStore } from "../dist/index.js";

describe("Cursor pagination < 15 ms at 10,000 runs, batched hydration & buffered activity touches", () => {
  it("serves 50 summary runs out of 10,000 in < 15 ms without N+1 queries and buffers token touches until flush", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-perf-runs-"));
    const dbPath = path.join(dir, "perf.sqlite");
    const store = new TestLabStore({
      dbPath,
      artifactsDir: path.join(dir, "artifacts"),
    });
    try {
      store.createScenarioDraft({
        scenario_id: "perf-bench-scen",
        title: "Perf bench",
        goal: "Seed 10k runs",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            reference: { field: "mx_final" },
            expected_value: 0,
            atol: 1e-6,
            rtol: 1e-4,
            unit: "1",
          },
        ],
      });

      // Bulk-seed 10,000 lab_runs + run_attempts inside one SQLite setup transaction
      store.seedSyntheticRunsForBenchmark("perf-bench-scen", 10_000);

      // Warm 1 call, then measure cursor pages
      store.listRunsPage({ limit: 50, view: "summary" });
      const t0 = performance.now();
      const page1 = store.listRunsPage({ limit: 50, view: "summary" });
      const elapsedMs = performance.now() - t0;
      console.log(`[perf] listRunsPage(50, summary) at 10,000 runs: ${elapsedMs.toFixed(2)} ms`);

      assert.equal(page1.runs.length, 50);
      assert.equal(page1.limit, 50);
      assert.ok(page1.next_cursor, "Expected non-null next_cursor on page 1");
      assert.ok(
        elapsedMs < 15,
        `Expected listRunsPage(50) < 15 ms at 10k runs, took ${elapsedMs.toFixed(2)} ms`,
      );

      // Summary view hydrates attempts, reservations, and telemetry without loading heavy artifacts/cases
      assert.equal(page1.runs[0]?.attempts.length, 1);
      assert.equal(page1.runs[0]?.attempts[0]?.reservations.length, 1);
      assert.ok(page1.runs[0]?.attempts[0]?.telemetry);
      assert.deepEqual(page1.runs[0]?.attempts[0]?.artifacts, []);
      assert.deepEqual(page1.runs[0]?.attempts[0]?.cases, []);

      const page2 = store.listRunsPage({
        limit: 50,
        cursor: page1.next_cursor,
        view: "summary",
      });
      assert.equal(page2.runs.length, 50);
      assert.notEqual(page2.runs[0]?.lab_run_id, page1.runs[0]?.lab_run_id);

      // Verify zero overlap and strict (created_at DESC, lab_run_id DESC) ordering across page boundary
      const page1Ids = new Set(page1.runs.map((r) => r.lab_run_id));
      for (const r of page2.runs) {
        assert.ok(!page1Ids.has(r.lab_run_id), `Duplicate run across cursor boundary: ${r.lab_run_id}`);
      }
      const combined = [...page1.runs, ...page2.runs];
      for (let i = 1; i < combined.length; i += 1) {
        const prev = combined[i - 1]!;
        const curr = combined[i]!;
        const validOrder =
          prev.created_at > curr.created_at ||
          (prev.created_at === curr.created_at && prev.lab_run_id > curr.lab_run_id);
        assert.ok(
          validOrder,
          `Expected strict cursor ordering at index ${i}: (${prev.created_at}, ${prev.lab_run_id}) > (${curr.created_at}, ${curr.lab_run_id})`,
        );
      }

      // ActivityTouchBuffer: 200 resolveApiToken & resolveUserSession calls perform 0 synchronous SQLite writes until flushActivityTouches()
      const admin = store.upsertGitHubUser({
        github_id: 1,
        github_login: "admin",
        is_bootstrap_admin: true,
      });
      const tok = store.createApiToken({
        owner_user_id: admin.user_id,
        label: "poll",
        scopes: ["reporter"],
      });
      const sess = store.createUserSession(admin.user_id, 3600);
      const initialSessionSeenAt = sess.session.last_seen_at;

      for (let i = 0; i < 200; i += 1) {
        assert.ok(store.resolveApiToken(tok.rawToken));
        assert.ok(store.resolveUserSession(sess.rawToken));
      }

      const inspectDb = new DatabaseSync(dbPath);
      try {
        const rawTokBefore = inspectDb
          .prepare("SELECT last_used_at FROM api_tokens WHERE token_id = ?")
          .get(tok.record.token_id) as { last_used_at: string | null };
        assert.equal(
          rawTokBefore.last_used_at,
          null,
          "Expected 0 synchronous SQLite writes to api_tokens.last_used_at before flushActivityTouches()",
        );
        const rawSessBefore = inspectDb
          .prepare("SELECT last_seen_at FROM user_sessions WHERE session_id = ?")
          .get(sess.session.session_id) as { last_seen_at: string };
        assert.equal(
          rawSessBefore.last_seen_at,
          initialSessionSeenAt,
          "Expected 0 synchronous SQLite writes to user_sessions.last_seen_at before flushActivityTouches()",
        );
      } finally {
        inspectDb.close();
      }

      const flushed = store.flushActivityTouches();
      assert.equal(flushed.tokensUpdated, 1);
      assert.equal(flushed.sessionsUpdated, 1);

      const inspectDbAfter = new DatabaseSync(dbPath);
      try {
        const rawTokAfter = inspectDbAfter
          .prepare("SELECT last_used_at FROM api_tokens WHERE token_id = ?")
          .get(tok.record.token_id) as { last_used_at: string | null };
        assert.ok(rawTokAfter.last_used_at, "Expected persisted last_used_at after flushActivityTouches()");
      } finally {
        inspectDbAfter.close();
      }
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces <= 4 SQL queries on summary listRunsPage, supports filters/full view/limit clamp, and flushes pending touches on store.close()", () => {
    assert.equal(
      typeof ActivityTouchBuffer,
      "function",
      "Expected ActivityTouchBuffer re-exported from @testlab/orchestration",
    );

    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-page-filters-"));
    const dbPath = path.join(dir, "filters.sqlite");
    const store = new TestLabStore({
      dbPath,
      artifactsDir: path.join(dir, "artifacts"),
    });
    try {
      store.createScenarioDraft({
        scenario_id: "scen-alpha",
        title: "Alpha",
        goal: "Filter alpha",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            reference: { field: "mx_final" },
            expected_value: 0,
            atol: 1e-6,
            rtol: 1e-4,
            unit: "1",
          },
        ],
      });
      store.createScenarioDraft({
        scenario_id: "scen-beta",
        title: "Beta",
        goal: "Filter beta",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            reference: { field: "mx_final" },
            expected_value: 0,
            atol: 1e-6,
            rtol: 1e-4,
            unit: "1",
          },
        ],
      });

      store.seedSyntheticRunsForBenchmark("scen-alpha", 5);
      const enqBeta = store.enqueueRun({ scenario_id: "scen-beta" });
      const claimBeta = store.claimNextAttempt({
        worker_id: "w-cpu-1",
        worker_type: "runner-solver",
        capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
        environment_ids: [enqBeta.run.environment_id],
      });
      assert.ok(claimBeta);
      store.uploadAttemptArtifact(claimBeta.attempt_id, {
        worker_id: "w-cpu-1",
        lease_token: claimBeta.lease_token,
        lease_generation: claimBeta.lease_generation,
        relative_path: "summary-check.txt",
        content_type: "text/plain",
        content_base64: Buffer.from("hello", "utf8").toString("base64"),
      });

      // Instrument internal DatabaseSync.prepare to verify <= 4 SQL statements in summary view
      const internalDb = (store as any).db as DatabaseSync;
      const origPrepare = internalDb.prepare.bind(internalDb);
      let sqlQueryCount = 0;
      (internalDb as any).prepare = (sql: string) => {
        sqlQueryCount += 1;
        return origPrepare(sql);
      };
      let summaryPage: ReturnType<TestLabStore["listRunsPage"]>;
      try {
        summaryPage = store.listRunsPage({ limit: 50, view: "summary" });
      } finally {
        (internalDb as any).prepare = origPrepare;
      }
      assert.ok(
        sqlQueryCount <= 4,
        `Expected listRunsPage({ view: 'summary' }) to execute <= 4 SQL queries, executed ${sqlQueryCount}`,
      );
      assert.equal(summaryPage.runs.length, 6);
      assert.equal(summaryPage.next_cursor, null);

      const betaSummary = summaryPage.runs.find((r) => r.lab_run_id === enqBeta.run.lab_run_id);
      assert.ok(betaSummary);
      assert.deepEqual(betaSummary.attempts[0]!.artifacts, []);

      // Full view hydrates attempt_artifacts
      const fullPage = store.listRunsPage({
        scenario_id: "scen-beta",
        status: "running",
        limit: 999,
        view: "full",
      });
      assert.equal(fullPage.limit, 200, "Expected limit clamped to 200");
      assert.equal(fullPage.runs.length, 1);
      assert.equal(fullPage.runs[0]?.attempts[0]?.artifacts.length, 1);
      assert.equal(fullPage.runs[0]?.attempts[0]?.artifacts[0]?.relative_path, "summary-check.txt");

      // Pending token touch is flushed automatically during store.close()
      const user = store.upsertGitHubUser({
        github_id: 2,
        github_login: "closer",
        is_bootstrap_admin: true,
      });
      const tok = store.createApiToken({
        owner_user_id: user.user_id,
        label: "close-flush",
        scopes: ["reporter"],
      });
      assert.ok(store.resolveApiToken(tok.rawToken));
      store.close();

      const verifyDb = new DatabaseSync(dbPath);
      try {
        const row = verifyDb
          .prepare("SELECT last_used_at FROM api_tokens WHERE token_id = ?")
          .get(tok.record.token_id) as { last_used_at: string | null };
        assert.ok(row.last_used_at, "Expected store.close() to flush buffered token touch");
      } finally {
        verifyDb.close();
      }
    } finally {
      try {
        store.close();
      } catch {
        // Already closed above
      }
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("stores multi-MB oracle_result_cache series on disk with inline fallback, batches campaign hydration, and indexes provision_jobs(attempt_id, status)", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-oracle-disk-"));
    const dbPath = path.join(dir, "oracle.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath, artifactsDir });
    try {
      // 1. Verify Task 2 carried index idx_provision_jobs_attempt & slot_id fallback from result_json
      const rawCheck = new DatabaseSync(dbPath);
      try {
        const indexes = (
          rawCheck.prepare("SELECT name FROM sqlite_master WHERE type = 'index'").all() as Array<{
            name: string;
          }>
        ).map((r) => r.name);
        assert.ok(
          indexes.includes("idx_provision_jobs_attempt"),
          "Missing idx_provision_jobs_attempt in Migration 012",
        );
      } finally {
        rawCheck.close();
      }

      store.createScenarioDraft({
        scenario_id: "prov-slot-fallback",
        title: "Slot fallback",
        goal: "Verify rec.slot_id ?? r.slot_id fallback",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            reference: { field: "mx_final" },
            expected_value: 0,
            atol: 1e-6,
            rtol: 1e-4,
            unit: "1",
          },
        ],
      });
      const provRun = store.enqueueRun({ scenario_id: "prov-slot-fallback" });
      const provAttemptId = provRun.run.attempts[0]!.attempt_id;
      const job = store.enqueueProvisionJob({
        attempt_id: provAttemptId,
        node_id: "node-wsl-1",
        lane: "build_up",
        payload: { mode: "reuse_or_build" },
      });
      const claimedJob = store.claimNextProvisionJob({
        node_id: "node-wsl-1",
        lanes: ["build_up"],
        claimed_by: "prov-1",
      });
      assert.equal(claimedJob?.job_id, job.job_id);
      store.completeProvisionJob({
        job_id: job.job_id,
        claimed_by: "prov-1",
        status: "completed",
        result: {
          slot_id: "valid-slot-2",
          backend_container: "fullmag-worktree-valid-slot-2-backend-1",
        },
      });
      const activeTarget = store.getActiveAttemptProvisionTarget(provAttemptId);
      assert.equal(activeTarget?.slot_id, "valid-slot-2");

      // 2. Verify oracle_result_cache writes large series.json to artifacts/oracle-cache/<cache_key>/series.json
      const study = store.createScenarioDraft({
        scenario_id: "oracle-disk-series",
        title: "Oracle disk series",
        goal: "Verify disk-backed oracle series",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-fdm-cpu-fp64",
        package_files: {
          "scenario.py": "print('ok')\n",
          "reference.mx3": "SetGridsize(16, 16, 1)\nSetCellsize(4e-9, 4e-9, 4e-9)\nRun(1e-10)\n",
        },
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "parity.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            baseline: { source: "oracle_mumax3", artifact: "observables.json", field: "ovf_mx_final" },
            atol: 1e-3,
            rtol: 1e-2,
            unit: "1",
          },
        ],
      });
      const camp = store.createComparisonCampaign(study.scenario_id, {
        include_oracle: true,
        target_commit: "a".repeat(40),
        variants: [
          {
            variant_id: "fdm-cpu",
            label: "FDM CPU",
            enabled: true,
            spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
          },
        ],
      });
      const mxClaim = store.claimNextAttempt({
        worker_id: "w-mx-disk",
        worker_type: "runner-solver",
        capabilities: ["python3", "gpu", "mumax3"],
        environment_ids: ["env-mumax3-oracle"],
      });
      assert.ok(mxClaim);
      const largeSeriesObj = {
        t: Array.from({ length: 2000 }, (_, idx) => idx * 1e-12),
        mx: Array.from({ length: 2000 }, (_, idx) => Math.cos(idx * 0.01)),
      };
      const largeSeriesJson = JSON.stringify(largeSeriesObj);
      store.uploadAttemptArtifact(mxClaim.attempt_id, {
        worker_id: "w-mx-disk",
        lease_token: mxClaim.lease_token,
        lease_generation: mxClaim.lease_generation,
        relative_path: "observables.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ ovf_mx_final: 0.5, mx_final: 0.5 }), "utf8").toString(
          "base64",
        ),
      });
      store.uploadAttemptArtifact(mxClaim.attempt_id, {
        worker_id: "w-mx-disk",
        lease_token: mxClaim.lease_token,
        lease_generation: mxClaim.lease_generation,
        relative_path: "series.json",
        content_type: "application/json",
        content_base64: Buffer.from(largeSeriesJson, "utf8").toString("base64"),
      });
      const refInfo = store.getScenarioOracleReference(study.scenario_id);
      store.completeAttempt(mxClaim.attempt_id, {
        worker_id: "w-mx-disk",
        lease_token: mxClaim.lease_token,
        lease_generation: mxClaim.lease_generation,
        status: "completed",
        resolved_profile: "mumax3-cuda-fp32",
        target_execution_id: "mx-disk-1",
        solver_completed: true,
        solver_duration_ms: 95,
        telemetry: {
          target_execution_id: "mx-disk-1",
          requested_profile: "mumax3-cuda-fp32",
          resolved_profile: "mumax3-cuda-fp32",
          telemetry_profile_version: "telemetry/v1",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.1,
          cpu_avg_pct: 25,
          cpu_peak_pct: 50,
          ram_peak_bytes: 32 * 1024 * 1024,
          gpu_device_id: "GPU-0",
          gpu_driver_version: "560.35",
          gpu_avg_util_pct: 50,
          gpu_peak_util_pct: 80,
          vram_peak_bytes: 64 * 1024 * 1024,
          gpu_devices: [],
          telemetry_jsonl_path: null,
          telemetry_jsonl_sha256: null,
        },
        resolved_solver_spec: {
          engine: "mumax3",
          discretization: "fdm",
          device: "gpu",
          precision: "single",
          oracle_version: "mumax 3.10",
          script_sha256: refInfo.script_sha256!,
        },
        fidelity_status: "verified",
      });

      const cacheDb = new DatabaseSync(dbPath);
      let cacheKey = "";
      try {
        const cacheRow = cacheDb
          .prepare("SELECT oracle_cache_key, series_json FROM oracle_result_cache WHERE attempt_id = ?")
          .get(mxClaim.attempt_id) as { oracle_cache_key: string; series_json: string | null };
        assert.ok(cacheRow);
        cacheKey = cacheRow.oracle_cache_key;
        assert.ok(cacheRow.series_json);
        assert.ok(
          cacheRow.series_json.length < 300,
          `Expected lightweight pointer in SQLite series_json (< 300 chars), got ${cacheRow.series_json.length}`,
        );
        const diskSeriesPath = path.join(artifactsDir, "oracle-cache", cacheKey, "series.json");
        assert.ok(existsSync(diskSeriesPath), `Expected disk series file at ${diskSeriesPath}`);
        assert.equal(readFileSync(diskSeriesPath, "utf8"), largeSeriesJson);

        // Insert a legacy inline series_json row to verify backward-compatible fallback read
        cacheDb
          .prepare(
            `INSERT INTO oracle_result_cache (
              oracle_cache_key, script_sha256, oracle_version, gpu_arch,
              lab_run_id, attempt_id, observables_json, series_json, created_at
            ) SELECT 'legacy-inline-key', script_sha256, oracle_version, gpu_arch,
              lab_run_id, attempt_id, observables_json, '{"t":[0,1],"mx":[1,0]}', created_at
            FROM oracle_result_cache WHERE oracle_cache_key = ?`,
          )
          .run(cacheKey);
      } finally {
        cacheDb.close();
      }

      assert.equal(store.readOracleCacheSeries(cacheKey), largeSeriesJson);
      assert.equal(store.readOracleCacheSeries("legacy-inline-key"), '{"t":[0,1],"mx":[1,0]}');

      // Tampering with disk series invalidates sha256 verification
      writeFileSync(path.join(artifactsDir, "oracle-cache", cacheKey, "series.json"), '{"tampered":true}');
      assert.equal(store.readOracleCacheSeries(cacheKey), null);

      // 3. Verify listScenarioCampaigns uses batched hydration instead of per-run getRun() loop
      let getRunCalls = 0;
      const origGetRun = store.getRun.bind(store);
      (store as any).getRun = (id: string) => {
        getRunCalls += 1;
        return origGetRun(id);
      };
      try {
        const listed = store.listScenarioCampaigns(study.scenario_id, 10);
        assert.equal(listed.length, 1);
        assert.equal(listed[0]?.campaign_id, camp.campaign_id);
        const oracleNode = listed[0]?.nodes.find((n) => n.kind === "oracle");
        assert.equal(oracleNode?.attempt_id, mxClaim.attempt_id);
        assert.equal(oracleNode?.vram_peak_bytes, 64 * 1024 * 1024);
        assert.equal(getRunCalls, 0, "Expected listScenarioCampaigns to use batched hydration with 0 getRun() calls");
      } finally {
        (store as any).getRun = origGetRun;
      }
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

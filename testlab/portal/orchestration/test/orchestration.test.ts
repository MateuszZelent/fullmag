import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";

import {
  ConflictError,
  LeaseMismatchError,
  TestLabStore,
  ValidationError,
} from "../dist/index.js";

function createTempPaths() {
  const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-orch-"));
  return {
    dir,
    dbPath: path.join(dir, "db", "testlab.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  };
}

describe("TestLabStore SQLite persistence & orchestration", () => {
  it("persists scenario drafts, immutable versions, and queue items across store restarts", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store1 = new TestLabStore({ dbPath, artifactsDir });
      const created = store1.createScenarioDraft({
        scenario_id: "solver-persist-01",
        title: "Persistent solver draft",
        goal: "Verify SQLite persistence across restarts.",
        author: "qa-engineer",
        mode: "solver_headless",
        target: "solver-runtime-cpu",
        profile: "solver-cpu-default",
        timeout_s: 120,
        steps: [{ step_id: "s1", action: "Execute neutral solver script." }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "output/result.json", field: "energy" },
            reference: { field: "energy", source: "neutral-ref" },
            unit: "J",
            atol: 1e-6,
            rtol: 1e-4,
          },
        ],
      });

      assert.equal(created.latest_version.version_id, "solver-persist-01@v1");
      assert.equal(created.mode, "solver_headless");
      assert.equal(created.ui_scope, null);

      const enqueued = store1.enqueueRun({
        scenario_id: "solver-persist-01",
        idempotency_key: "run-key-001",
        requested_by: "qa-engineer",
      });
      assert.equal(enqueued.reused, false);
      assert.equal(enqueued.run.status, "queued");
      assert.equal(enqueued.run.attempts.length, 1);
      const runId = enqueued.run.lab_run_id;
      store1.close();

      // Simulate portal restart by opening a fresh store on the same SQLite path.
      const store2 = new TestLabStore({ dbPath, artifactsDir });
      const loadedScenario = store2.getScenario("solver-persist-01");
      assert.ok(loadedScenario);
      assert.equal(loadedScenario.latest_version.version_id, "solver-persist-01@v1");
      assert.equal(loadedScenario.versions.length, 1);

      const loadedRun = store2.getRun(runId);
      assert.ok(loadedRun);
      assert.equal(loadedRun.status, "queued");
      assert.equal(loadedRun.version_id, "solver-persist-01@v1");
      assert.equal(store2.getRunEvents(runId).length, 1);
      store2.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces idempotency reuse and conflict (409) on POST runs", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store = new TestLabStore({ dbPath, artifactsDir });
      store.createScenarioDraft({
        scenario_id: "ui-idem-01",
        title: "UI Idempotency test",
        goal: "Test run idempotency key semantics.",
        mode: "ui",
        ui_scope: "interface_only",
        steps: [{ step_id: "s1", action: "Open view." }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { test_id: "root" },
            expected: true,
          },
        ],
      });

      const first = store.enqueueRun({
        scenario_id: "ui-idem-01",
        idempotency_key: "idem-same",
        requested_profile: "chromium-headless",
      });
      const second = store.enqueueRun({
        scenario_id: "ui-idem-01",
        idempotency_key: "idem-same",
        requested_profile: "chromium-headless",
      });
      assert.equal(second.reused, true);
      assert.equal(second.run.lab_run_id, first.run.lab_run_id);

      assert.throws(
        () =>
          store.enqueueRun({
            scenario_id: "ui-idem-01",
            idempotency_key: "idem-same",
            requested_profile: "chromium-different",
          }),
        ConflictError,
      );
      store.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("dispatches attempts transactionally with mode isolation, resource reservations, and lease generation checks", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store = new TestLabStore({ dbPath, artifactsDir });
      store.createScenarioDraft({
        scenario_id: "solver-queue-01",
        title: "Solver queue dispatch test",
        goal: "Ensure runner-ui cannot claim solver work and busy resource blocks second attempt.",
        mode: "solver_headless",
        steps: [{ step_id: "s1", action: "Run script." }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "out.json", field: "v" },
            reference: { field: "v" },
            unit: "1",
            atol: 1e-6,
            rtol: 1e-4,
          },
        ],
      });

      const run1 = store.enqueueRun({ scenario_id: "solver-queue-01" }).run;
      const run2 = store.enqueueRun({ scenario_id: "solver-queue-01" }).run;

      // Wrong worker mode claim is rejected if requesting unsupported mode
      assert.throws(
        () =>
          store.claimNextAttempt({
            worker_id: "w-ui-1",
            worker_type: "runner-ui",
            supported_modes: ["solver_headless"],
          }),
        ValidationError,
      );

      // runner-ui polling its own mode sees nothing
      const uiClaim = store.claimNextAttempt({
        worker_id: "w-ui-1",
        worker_type: "runner-ui",
      });
      assert.equal(uiClaim, null);

      // runner-solver claims run1 and acquires solver_compute reservation
      const claim1 = store.claimNextAttempt({
        worker_id: "w-solver-1",
        worker_type: "runner-solver",
      });
      assert.ok(claim1);
      assert.equal(claim1.lab_run_id, run1.lab_run_id);
      assert.equal(claim1.lease_generation, 1);
      assert.deepEqual(claim1.required_resources, ["solver_compute"]);

      // Second solver worker cannot claim run2 while env-solver-cpu is reserved
      const claim2Blocked = store.claimNextAttempt({
        worker_id: "w-solver-2",
        worker_type: "runner-solver",
      });
      assert.equal(claim2Blocked, null);
      const waitingRun2 = store.getRun(run2.lab_run_id);
      assert.match(waitingRun2?.attempts[0]?.wait_reason ?? "", /solver_compute/);

      // Stale lease generation or wrong worker is rejected on heartbeat/complete
      assert.throws(
        () =>
          store.heartbeatAttempt(claim1.attempt_id, {
            worker_id: "w-solver-1",
            lease_token: claim1.lease_token,
            lease_generation: 99,
          }),
        LeaseMismatchError,
      );

      // Valid completion releases reservation and records evidence & telemetry
      const completedRun1 = store.completeAttempt(claim1.attempt_id, {
        worker_id: "w-solver-1",
        lease_token: claim1.lease_token,
        lease_generation: claim1.lease_generation,
        status: "completed",
        target_execution_id: "exec-neutral-001",
        resolved_profile: "solver-cpu-default",
        solver_duration_ms: 420,
        evidence: [
          {
            assertion_id: "a1",
            producer_id: "w-solver-1",
            target_execution_id: "exec-neutral-001",
            kind: "solver.completed",
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: true,
            observed: true,
            deviation: null,
            passed: true,
            observed_at: new Date().toISOString(),
          },
          {
            assertion_id: "a2",
            producer_id: "w-solver-1",
            target_execution_id: "exec-neutral-001",
            kind: "numeric.close",
            artifact_path: "output/out.json",
            artifact_sha256: null,
            reference_id: null,
            expected: 1.0,
            observed: 1.0,
            deviation: { max_deviation: 0 },
            passed: true,
            observed_at: new Date().toISOString(),
          },
        ],
        telemetry: {
          target_execution_id: "exec-neutral-001",
          requested_profile: "solver-cpu-default",
          resolved_profile: "solver-cpu-default",
          telemetry_profile_version: "telemetry/v1",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.38,
          cpu_avg_pct: 95.0,
          cpu_peak_pct: 100.0,
          ram_peak_bytes: 67108864,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "attempts/att/telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(completedRun1.status, "completed");
      assert.equal(completedRun1.verdict, "passed");

      // Now second attempt can be claimed immediately
      const claim2 = store.claimNextAttempt({
        worker_id: "w-solver-2",
        worker_type: "runner-solver",
      });
      assert.ok(claim2);
      assert.equal(claim2.lab_run_id, run2.lab_run_id);

      store.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces portal verdict evaluation in completeAttempt and rejects worker verdict bypasses", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store = new TestLabStore({ dbPath, artifactsDir });
      store.createScenarioDraft({
        scenario_id: "solver-verdict-guard",
        title: "Portal verdict enforcement test",
        goal: "Verify worker cannot forge passed verdict when evidence, target_execution_id, or telemetry fail.",
        mode: "solver_headless",
        steps: [{ step_id: "s1", action: "Run script." }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "result_summary.json", field: "v" },
            reference: { field: "v" },
            unit: "1",
            atol: 1e-6,
            rtol: 1e-4,
          },
        ],
      });

      const makePassedEvidence = () => [
        {
          assertion_id: "a1",
          producer_id: "w-solver-1",
          target_execution_id: "exec-01",
          kind: "solver.completed" as const,
          artifact_path: null,
          artifact_sha256: null,
          reference_id: null,
          expected: true,
          observed: true,
          deviation: null,
          passed: true,
          observed_at: new Date().toISOString(),
        },
        {
          assertion_id: "a2",
          producer_id: "w-solver-1",
          target_execution_id: "exec-01",
          kind: "numeric.close" as const,
          artifact_path: "result_summary.json",
          artifact_sha256: null,
          reference_id: null,
          expected: 1.0,
          observed: 1.0,
          deviation: { max_deviation: 0 },
          passed: true,
          observed_at: new Date().toISOString(),
        },
      ];

      // 1. Missing required assertions + worker tries verdict: "passed" -> portal returns "incomplete"
      store.enqueueRun({ scenario_id: "solver-verdict-guard" });
      const claim1 = store.claimNextAttempt({ worker_id: "w-solver-1", worker_type: "runner-solver" })!;
      const run1 = store.completeAttempt(claim1.attempt_id, {
        worker_id: "w-solver-1",
        lease_token: claim1.lease_token,
        lease_generation: claim1.lease_generation,
        status: "completed",
        verdict: "passed",
        target_execution_id: "exec-01",
        evidence: [makePassedEvidence()[0]!],
      });
      assert.equal(run1.verdict, "incomplete");

      // 2. Failed assertion + worker tries verdict: "passed" -> portal returns "failed"
      store.enqueueRun({ scenario_id: "solver-verdict-guard" });
      const claim2 = store.claimNextAttempt({ worker_id: "w-solver-1", worker_type: "runner-solver" })!;
      const evFailed = makePassedEvidence();
      evFailed[1] = { ...evFailed[1]!, passed: false };
      const run2 = store.completeAttempt(claim2.attempt_id, {
        worker_id: "w-solver-1",
        lease_token: claim2.lease_token,
        lease_generation: claim2.lease_generation,
        status: "completed",
        verdict: "passed",
        target_execution_id: "exec-01",
        evidence: evFailed,
      });
      assert.equal(run2.verdict, "failed");

      // 3. Missing target_execution_id + worker tries verdict: "passed" -> portal returns "incomplete"
      store.enqueueRun({ scenario_id: "solver-verdict-guard" });
      const claim3 = store.claimNextAttempt({ worker_id: "w-solver-1", worker_type: "runner-solver" })!;
      const run3 = store.completeAttempt(claim3.attempt_id, {
        worker_id: "w-solver-1",
        lease_token: claim3.lease_token,
        lease_generation: claim3.lease_generation,
        status: "completed",
        verdict: "passed",
        target_execution_id: null,
        evidence: makePassedEvidence(),
      });
      assert.equal(run3.verdict, "incomplete");

      // 4. Incomplete telemetry + worker tries verdict: "passed" -> portal returns "incomplete"
      store.enqueueRun({ scenario_id: "solver-verdict-guard" });
      const claim4 = store.claimNextAttempt({ worker_id: "w-solver-1", worker_type: "runner-solver" })!;
      const run4 = store.completeAttempt(claim4.attempt_id, {
        worker_id: "w-solver-1",
        lease_token: claim4.lease_token,
        lease_generation: claim4.lease_generation,
        status: "completed",
        verdict: "passed",
        target_execution_id: "exec-01",
        evidence: makePassedEvidence(),
        telemetry: {
          target_execution_id: "exec-01",
          requested_profile: "solver-cpu-default",
          resolved_profile: "solver-cpu-default",
          telemetry_profile_version: "telemetry/v1",
          telemetry_complete: false,
          missing_required_metrics: ["cpu_time_s"],
          cpu_time_s: null,
          cpu_avg_pct: null,
          cpu_peak_pct: null,
          ram_peak_bytes: null,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: null,
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(run4.verdict, "incomplete");

      // 5. status: "failed" with verdict: "passed" cannot pass even if evidence rows are green
      store.enqueueRun({ scenario_id: "solver-verdict-guard" });
      const claim5 = store.claimNextAttempt({ worker_id: "w-solver-1", worker_type: "runner-solver" })!;
      const run5 = store.completeAttempt(claim5.attempt_id, {
        worker_id: "w-solver-1",
        lease_token: claim5.lease_token,
        lease_generation: claim5.lease_generation,
        status: "failed",
        verdict: "passed",
        target_execution_id: "exec-01",
        evidence: makePassedEvidence(),
      });
      assert.equal(run5.verdict, "failed");

      // 6. Terminal infra_error and timed_out verdicts remain cleanly supported
      store.enqueueRun({ scenario_id: "solver-verdict-guard" });
      const claim6 = store.claimNextAttempt({ worker_id: "w-solver-1", worker_type: "runner-solver" })!;
      const run6 = store.completeAttempt(claim6.attempt_id, {
        worker_id: "w-solver-1",
        lease_token: claim6.lease_token,
        lease_generation: claim6.lease_generation,
        status: "failed",
        verdict: "infra_error",
      });
      assert.equal(run6.verdict, "infra_error");

      store.enqueueRun({ scenario_id: "solver-verdict-guard" });
      const claim7 = store.claimNextAttempt({ worker_id: "w-solver-1", worker_type: "runner-solver" })!;
      const run7 = store.completeAttempt(claim7.attempt_id, {
        worker_id: "w-solver-1",
        lease_token: claim7.lease_token,
        lease_generation: claim7.lease_generation,
        status: "failed",
        verdict: "timed_out",
      });
      assert.equal(run7.verdict, "timed_out");

      store.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("rejects duplicate complete/heartbeat on terminal attempts and blocks stale heartbeat resurrection of expired leases", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store = new TestLabStore({ dbPath, artifactsDir });
      store.createScenarioDraft({
        scenario_id: "ui-lease-guard",
        title: "Lease lifecycle guard",
        goal: "Verify terminal rejection and expired lease reconciliation on read paths.",
        mode: "ui",
        ui_scope: "interface_only",
        steps: [{ step_id: "s1", action: "Open panel." }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { test_id: "panel" },
            expected: true,
          },
        ],
      });

      // Invalid lease_ttl_s rejected with ValidationError (400) rather than RangeError (500)
      for (const badTtl of ["abc", null, Number.NaN, Number.POSITIVE_INFINITY, 0, 5, 9999]) {
        assert.throws(
          () =>
            store.claimNextAttempt({
              worker_id: "w-ui-1",
              worker_type: "runner-ui",
              lease_ttl_s: badTtl as unknown as number,
            }),
          ValidationError,
        );
      }

      // 1. Terminal attempt rejects duplicate /complete and /heartbeat with LeaseMismatchError
      const run1 = store.enqueueRun({ scenario_id: "ui-lease-guard" }).run;
      const claim1 = store.claimNextAttempt({ worker_id: "w-ui-1", worker_type: "runner-ui" })!;

      assert.throws(
        () =>
          store.heartbeatAttempt(claim1.attempt_id, {
            worker_id: "w-ui-1",
            lease_token: claim1.lease_token,
            lease_generation: claim1.lease_generation,
            lease_ttl_s: "invalid" as unknown as number,
          }),
        ValidationError,
      );

      const done1 = store.completeAttempt(claim1.attempt_id, {
        worker_id: "w-ui-1",
        lease_token: claim1.lease_token,
        lease_generation: claim1.lease_generation,
        status: "completed",
        evidence: [
          {
            assertion_id: "a1",
            producer_id: "w-ui-1",
            target_execution_id: null,
            kind: "ui.visible",
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: true,
            observed: true,
            deviation: null,
            passed: true,
            observed_at: new Date().toISOString(),
          },
        ],
      });
      assert.equal(done1.verdict, "passed");
      assert.equal(done1.attempts[0]?.evidence.length, 1);

      assert.throws(
        () =>
          store.completeAttempt(claim1.attempt_id, {
            worker_id: "w-ui-1",
            lease_token: claim1.lease_token,
            lease_generation: claim1.lease_generation,
            status: "completed",
            evidence: [
              {
                assertion_id: "a1",
                producer_id: "w-ui-1",
                target_execution_id: null,
                kind: "ui.visible",
                artifact_path: null,
                artifact_sha256: null,
                reference_id: null,
                expected: true,
                observed: false,
                deviation: null,
                passed: false,
                observed_at: new Date().toISOString(),
              },
            ],
          }),
        LeaseMismatchError,
      );

      assert.throws(
        () =>
          store.heartbeatAttempt(claim1.attempt_id, {
            worker_id: "w-ui-1",
            lease_token: claim1.lease_token,
            lease_generation: claim1.lease_generation,
            status: "running",
          }),
        LeaseMismatchError,
      );

      // Evidence was not duplicated and verdict was not overwritten
      const reloaded1 = store.getRun(run1.lab_run_id)!;
      assert.equal(reloaded1.verdict, "passed");
      assert.equal(reloaded1.attempts[0]?.evidence.length, 1);

      // 2. Expired lease transitions to reconciling on read paths (getRun / listRuns / getStatusSnapshot)
      //    and cannot be resurrected to running by a stale heartbeat
      const run2 = store.enqueueRun({ scenario_id: "ui-lease-guard" }).run;
      const claim2 = store.claimNextAttempt({ worker_id: "w-ui-1", worker_type: "runner-ui" })!;

      const rawDb = new DatabaseSync(dbPath);
      rawDb
        .prepare("UPDATE run_attempts SET lease_expires_at = ? WHERE attempt_id = ?")
        .run("2020-01-01T00:00:00.000Z", claim2.attempt_id);
      rawDb.close();

      const statusSnap = store.getStatusSnapshot(new Date().toISOString());
      assert.equal(statusSnap.counts.queue_reconciling, 1);
      assert.equal(statusSnap.counts.queue_running, 0);

      const listed = store.listRuns({ status: "reconciling" });
      assert.equal(listed.length, 1);
      assert.equal(listed[0]?.lab_run_id, run2.lab_run_id);

      const fetched = store.getRun(run2.lab_run_id)!;
      assert.equal(fetched.status, "reconciling");
      assert.equal(fetched.attempts[0]?.status, "reconciling");
      assert.equal(fetched.attempts[0]?.reservations[0]?.status, "held_reconciling");

      // Stale worker heartbeat must fail with LeaseMismatchError and NOT resurrect status to running
      assert.throws(
        () =>
          store.heartbeatAttempt(claim2.attempt_id, {
            worker_id: "w-ui-1",
            lease_token: claim2.lease_token,
            lease_generation: claim2.lease_generation,
            status: "running",
          }),
        LeaseMismatchError,
      );
      const afterStaleHb = store.getRun(run2.lab_run_id)!;
      assert.equal(afterStaleHb.status, "reconciling");
      assert.equal(afterStaleHb.attempts[0]?.status, "reconciling");
      assert.equal(afterStaleHb.attempts[0]?.reservations[0]?.status, "held_reconciling");

      store.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("propagates cancel_requested and cancel_requested_at in RunAttemptRecord and heartbeat responses", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store = new TestLabStore({ dbPath, artifactsDir });
      store.createScenarioDraft({
        scenario_id: "ui-cancel-prop",
        title: "Cancel propagation check",
        goal: "Verify active worker detects cancel_requested via heartbeat.",
        mode: "ui",
        ui_scope: "interface_only",
        steps: [{ step_id: "s1", action: "Open screen." }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { test_id: "panel" },
            expected: true,
          },
        ],
      });

      // Queued run cancels immediately
      const queuedRun = store.enqueueRun({ scenario_id: "ui-cancel-prop" }).run;
      const cancelledQueued = store.cancelRun(queuedRun.lab_run_id, "operator-1");
      assert.equal(cancelledQueued.status, "cancelled");
      assert.equal(cancelledQueued.verdict, "cancelled");
      assert.equal(cancelledQueued.attempts[0]?.cancel_requested, true);
      assert.ok(cancelledQueued.attempts[0]?.cancel_requested_at);

      // Active run records cancel_requested_at, keeps reservation active, and propagates via heartbeat
      const activeRun = store.enqueueRun({ scenario_id: "ui-cancel-prop" }).run;
      const claim = store.claimNextAttempt({ worker_id: "w-ui-1", worker_type: "runner-ui" })!;

      const hbBefore = store.heartbeatAttempt(claim.attempt_id, {
        worker_id: "w-ui-1",
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
      });
      assert.equal(hbBefore.cancel_requested, false);
      assert.equal(hbBefore.cancel_requested_at, null);

      const cancelRequested = store.cancelRun(activeRun.lab_run_id, "operator-2");
      assert.equal(cancelRequested.status, "running");
      assert.ok(cancelRequested.cancel_requested_at);
      assert.equal(cancelRequested.attempts[0]?.reservations[0]?.status, "active");

      const hbAfter = store.heartbeatAttempt(claim.attempt_id, {
        worker_id: "w-ui-1",
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
      });
      assert.equal(hbAfter.cancel_requested, true);
      assert.equal(hbAfter.cancel_requested_at, cancelRequested.cancel_requested_at);

      const finished = store.completeAttempt(claim.attempt_id, {
        worker_id: "w-ui-1",
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
        status: "cancelled",
      });
      assert.equal(finished.status, "cancelled");
      assert.equal(finished.verdict, "cancelled");
      assert.equal(finished.attempts[0]?.reservations[0]?.status, "released");

      store.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("replays the exact matched version on createScenarioVersion Idempotency-Key reuse after newer versions exist", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store = new TestLabStore({ dbPath, artifactsDir });
      store.createScenarioDraft({
        scenario_id: "ui-version-idem",
        title: "Versioned UI scenario v1",
        goal: "Initial version goal.",
        mode: "ui",
        ui_scope: "interface_only",
        steps: [{ step_id: "s1", action: "Open view v1." }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { test_id: "root" },
            expected: true,
          },
        ],
      });

      const v2Payload = {
        title: "Versioned UI scenario v2",
        goal: "Second immutable version goal.",
        mode: "ui" as const,
        ui_scope: "interface_only" as const,
        steps: [{ step_id: "s1", action: "Open view v2." }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible" as const,
            locator: { test_id: "root-v2" },
            expected: true,
          },
        ],
      };

      const v3Payload = {
        title: "Versioned UI scenario v3",
        goal: "Third immutable version goal.",
        mode: "ui" as const,
        ui_scope: "interface_only" as const,
        steps: [{ step_id: "s1", action: "Open view v3." }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible" as const,
            locator: { test_id: "root-v3" },
            expected: true,
          },
        ],
      };

      const createdV2 = store.createScenarioVersion("ui-version-idem", v2Payload, "ver-key-2");
      assert.equal(createdV2.reused, false);
      assert.equal(createdV2.version.version_id, "ui-version-idem@v2");
      assert.equal(createdV2.version.version_number, 2);

      const createdV3 = store.createScenarioVersion("ui-version-idem", v3Payload, "ver-key-3");
      assert.equal(createdV3.reused, false);
      assert.equal(createdV3.version.version_id, "ui-version-idem@v3");
      assert.equal(createdV3.scenario.latest_version.version_id, "ui-version-idem@v3");

      // Replaying v2's key returns exact v2 (not v3) with reused: true
      const replayedV2 = store.createScenarioVersion("ui-version-idem", v2Payload, "ver-key-2");
      assert.equal(replayedV2.reused, true);
      assert.equal(replayedV2.version.version_id, "ui-version-idem@v2");
      assert.equal(replayedV2.version.version_number, 2);
      assert.equal(replayedV2.scenario.latest_version.version_id, "ui-version-idem@v3");
      assert.equal(replayedV2.scenario.versions.length, 3);

      // Reusing v2's key with a different payload throws ConflictError
      assert.throws(
        () => store.createScenarioVersion("ui-version-idem", v3Payload, "ver-key-2"),
        ConflictError,
      );

      store.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces partial unique index on active/held_reconciling reservations and upgrades existing 001 DBs cleanly", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store1 = new TestLabStore({ dbPath, artifactsDir });
      store1.createScenarioDraft({
        scenario_id: "solver-idx-check",
        title: "Reservation unique index test",
        goal: "Verify partial unique index blocks concurrent active/reconciling reservations.",
        mode: "solver_headless",
        steps: [{ step_id: "s1", action: "Run solver." }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "result_summary.json", field: "v" },
            reference: { field: "v" },
            unit: "1",
            atol: 1e-6,
            rtol: 1e-4,
          },
        ],
      });
      const r1 = store1.enqueueRun({ scenario_id: "solver-idx-check" }).run;
      const r2 = store1.enqueueRun({ scenario_id: "solver-idx-check" }).run;
      const claim1 = store1.claimNextAttempt({ worker_id: "w-s-1", worker_type: "runner-solver" })!;
      store1.close();

      // Simulate an existing pre-002 persistent DB by removing migration 002 & index, then reopening store
      const rawDb = new DatabaseSync(dbPath);
      rawDb.exec("DROP INDEX IF EXISTS idx_reservations_exclusive_active;");
      rawDb
        .prepare("DELETE FROM schema_migrations WHERE id = ?")
        .run("002_active_reservation_unique_index");
      rawDb.close();

      // Reopening applies 002 cleanly without losing existing data
      const store2 = new TestLabStore({ dbPath, artifactsDir });
      assert.ok(store2.getScenario("solver-idx-check"));
      assert.ok(store2.getRun(r1.lab_run_id));
      assert.ok(store2.getRun(r2.lab_run_id));

      // Verify DB-level partial unique index rejects a second active/held_reconciling reservation
      const checkDb = new DatabaseSync(dbPath);
      const migrations = checkDb
        .prepare("SELECT id FROM schema_migrations ORDER BY id ASC")
        .all() as Array<{ id: string }>;
      assert.ok(migrations.some((m) => m.id === "002_active_reservation_unique_index"));

      const now = new Date().toISOString();
      assert.throws(() => {
        checkDb
          .prepare(
            `INSERT INTO resource_reservations (
              reservation_id, attempt_id, environment_id, resource_kind,
              lease_generation, holder_worker_id, status, acquired_at, expires_at, released_at
            ) VALUES (?, ?, ?, ?, ?, ?, 'held_reconciling', ?, ?, NULL)`,
          )
          .run(
            "res_dup_test",
            r2.attempts[0]!.attempt_id,
            claim1.environment.environment_id,
            "solver_compute",
            1,
            "w-s-2",
            now,
            now,
          );
      }, /UNIQUE constraint failed/);

      // Historical released reservations are NOT blocked by the partial unique index
      assert.doesNotThrow(() => {
        checkDb
          .prepare(
            `INSERT INTO resource_reservations (
              reservation_id, attempt_id, environment_id, resource_kind,
              lease_generation, holder_worker_id, status, acquired_at, expires_at, released_at
            ) VALUES (?, ?, ?, ?, ?, ?, 'released', ?, ?, ?)`,
          )
          .run(
            "res_released_hist_1",
            r2.attempts[0]!.attempt_id,
            claim1.environment.environment_id,
            "solver_compute",
            1,
            "w-s-2",
            now,
            now,
            now,
          );
      });
      checkDb.close();
      store2.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("verifies numeric.close independently against registered reference_artifacts, enforces GPU telemetry completeness, and certifies result.json", () => {
    const { dir, dbPath, artifactsDir } = createTempPaths();
    try {
      const store = new TestLabStore({ dbPath, artifactsDir });

      // 1. Register an approved neutral reference artifact
      const ref = store.registerReferenceArtifact({
        name: "neutral-scalar-ref-v1",
        unit: "1",
        source_description: "Analytical baseline for Stage 2 verification test",
        approved_by: "qa-lead",
        data: { scalar_value: 1.0, curve: [1.0, 2.0, 3.0] },
      });
      assert.match(ref.sha256, /^[a-f0-9]{64}$/);
      assert.equal(store.getReferenceArtifact(ref.sha256)?.reference_id, ref.reference_id);

      // 2. Create solver scenario with entrypoint_source and pinned reference SHA-256
      const created = store.createScenarioDraft({
        scenario_id: "solver-stage2-verify",
        title: "Portal numeric verification test",
        goal: "Confirm portal verifies raw artifacts against reference SHA-256 and GPU telemetry.",
        mode: "solver_headless",
        profile: "solver-cpu-default",
        entrypoint_source: "print('neutral')\n",
        steps: [{ step_id: "s1", action: "Run neutral python script." }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "result_summary.json", field: "scalar_value" },
            reference: { sha256: ref.sha256, field: "scalar_value", source: ref.name },
            unit: "1",
            atol: 1e-4,
            rtol: 1e-4,
          },
        ],
      });
      assert.ok(created.latest_version.package_files.includes("scenario.py"));
      const pkg = store.readPackageBundle(created.latest_version.package_sha256);
      assert.equal(pkg?.files["scenario.py"], "print('neutral')\n");

      // Case A: PASS when actual artifact matches reference within tolerance + complete CPU telemetry
      store.enqueueRun({ scenario_id: "solver-stage2-verify" });
      const claimPass = store.claimNextAttempt({ worker_id: "w-s2", worker_type: "runner-solver" })!;
      store.uploadAttemptArtifact(claimPass.attempt_id, {
        worker_id: "w-s2",
        lease_token: claimPass.lease_token,
        lease_generation: claimPass.lease_generation,
        relative_path: "result_summary.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", scalar_value: 1.00005 })).toString("base64"),
      });
      const runPass = store.completeAttempt(claimPass.attempt_id, {
        worker_id: "w-s2",
        lease_token: claimPass.lease_token,
        lease_generation: claimPass.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_execution_id: "exec-pass-1",
        resolved_profile: "solver-cpu-default",
        solver_duration_ms: 85,
        telemetry: {
          target_execution_id: "exec-pass-1",
          requested_profile: "solver-cpu-default",
          resolved_profile: "solver-cpu-default",
          telemetry_profile_version: "telemetry/v1-cpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.05,
          cpu_avg_pct: 50,
          cpu_peak_pct: 80,
          ram_peak_bytes: 16 * 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(runPass.verdict, "passed");
      const passResult = store.getAttemptResult(claimPass.attempt_id);
      assert.equal(passResult?.verdict, "passed");
      assert.equal(passResult?.physical_verification_passed, true);
      assert.ok(passResult?.artifacts.some((a) => a.relative_path === "result.json"));

      // Case B: FAIL when tolerance is exceeded
      store.enqueueRun({ scenario_id: "solver-stage2-verify" });
      const claimFail = store.claimNextAttempt({ worker_id: "w-s2", worker_type: "runner-solver" })!;
      store.uploadAttemptArtifact(claimFail.attempt_id, {
        worker_id: "w-s2",
        lease_token: claimFail.lease_token,
        lease_generation: claimFail.lease_generation,
        relative_path: "result_summary.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", scalar_value: 1.5 })).toString("base64"),
      });
      const runFail = store.completeAttempt(claimFail.attempt_id, {
        worker_id: "w-s2",
        lease_token: claimFail.lease_token,
        lease_generation: claimFail.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_execution_id: "exec-fail-1",
        resolved_profile: "solver-cpu-default",
        solver_duration_ms: 80,
        telemetry: {
          target_execution_id: "exec-fail-1",
          requested_profile: "solver-cpu-default",
          resolved_profile: "solver-cpu-default",
          telemetry_profile_version: "telemetry/v1-cpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.05,
          cpu_avg_pct: 50,
          cpu_peak_pct: 80,
          ram_peak_bytes: 16 * 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(runFail.verdict, "failed");
      const failEvidence = runFail.attempts[0]?.evidence.find((e) => e.assertion_id === "a2");
      assert.equal(failEvidence?.passed, false);
      assert.equal(failEvidence?.producer_id, "portal-verifier");
      assert.equal((failEvidence?.deviation as { reason?: string })?.reason, "TOLERANCE_EXCEEDED");

      // Case C: INCOMPLETE when GPU profile lacks GPU metrics while preserving physical_verification_passed === true
      store.enqueueRun({
        scenario_id: "solver-stage2-verify",
        environment_id: "env-solver-gpu",
        requested_profile: "solver-gpu-default",
      });
      const claimGpuMissing = store.claimNextAttempt({ worker_id: "w-s2", worker_type: "runner-solver" })!;
      store.uploadAttemptArtifact(claimGpuMissing.attempt_id, {
        worker_id: "w-s2",
        lease_token: claimGpuMissing.lease_token,
        lease_generation: claimGpuMissing.lease_generation,
        relative_path: "result_summary.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", scalar_value: 1.0 })).toString("base64"),
      });
      const runGpuMissing = store.completeAttempt(claimGpuMissing.attempt_id, {
        worker_id: "w-s2",
        lease_token: claimGpuMissing.lease_token,
        lease_generation: claimGpuMissing.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_execution_id: "exec-gpu-missing",
        resolved_profile: "solver-gpu-default",
        solver_duration_ms: 95,
        telemetry: {
          target_execution_id: "exec-gpu-missing",
          requested_profile: "solver-gpu-default",
          resolved_profile: "solver-gpu-default",
          telemetry_profile_version: "telemetry/v1-gpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.05,
          cpu_avg_pct: 50,
          cpu_peak_pct: 80,
          ram_peak_bytes: 16 * 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(runGpuMissing.verdict, "incomplete");
      const gpuMissingResult = store.getAttemptResult(claimGpuMissing.attempt_id);
      assert.equal(gpuMissingResult?.physical_verification_passed, true);
      assert.equal(gpuMissingResult?.telemetry_complete, false);
      assert.ok(gpuMissingResult?.telemetry_summary?.missing_required_metrics.includes("gpu_util_pct"));
      assert.ok(gpuMissingResult?.telemetry_summary?.missing_required_metrics.includes("vram_peak_bytes"));

      // Case D: INCOMPLETE when reference artifact is missing
      store.createScenarioDraft({
        scenario_id: "solver-missing-ref",
        title: "Missing reference scenario",
        goal: "Verify missing reference yields incomplete rather than pass or fail.",
        mode: "solver_headless",
        steps: [{ step_id: "s1", action: "Run neutral solver." }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "result_summary.json", field: "scalar_value" },
            reference: { sha256: "f".repeat(64), field: "scalar_value" },
            unit: "1",
            atol: 1e-4,
            rtol: 1e-4,
          },
        ],
      });
      store.enqueueRun({ scenario_id: "solver-missing-ref" });
      const claimNoRef = store.claimNextAttempt({ worker_id: "w-s2", worker_type: "runner-solver" })!;
      store.uploadAttemptArtifact(claimNoRef.attempt_id, {
        worker_id: "w-s2",
        lease_token: claimNoRef.lease_token,
        lease_generation: claimNoRef.lease_generation,
        relative_path: "result_summary.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ unit: "1", scalar_value: 1.0 })).toString("base64"),
      });
      const runNoRef = store.completeAttempt(claimNoRef.attempt_id, {
        worker_id: "w-s2",
        lease_token: claimNoRef.lease_token,
        lease_generation: claimNoRef.lease_generation,
        status: "completed",
        verify_artifacts: true,
        solver_completed: true,
        target_execution_id: "exec-noref",
        resolved_profile: "solver-cpu-default",
        solver_duration_ms: 50,
        telemetry: {
          target_execution_id: "exec-noref",
          requested_profile: "solver-cpu-default",
          resolved_profile: "solver-cpu-default",
          telemetry_profile_version: "telemetry/v1-cpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.03,
          cpu_avg_pct: 40,
          cpu_peak_pct: 50,
          ram_peak_bytes: 8 * 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(runNoRef.verdict, "incomplete");
      const noRefResult = store.getAttemptResult(claimNoRef.attempt_id);
      assert.ok(noRefResult?.verification_reasons.some((r) => r.includes("MISSING_REFERENCE_ARTIFACT")));

      store.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

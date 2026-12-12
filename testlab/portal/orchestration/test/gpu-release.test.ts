import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { test, type TestContext } from "node:test";
import { LeaseMismatchError, TestLabStore } from "../dist/index.js";

const gpu = { uuid: "GPU-1234", model: "NVIDIA RTX", index: 0 };

function createStudy(t: TestContext, onDisk = false) {
  const artifactsDir = mkdtempSync(path.join(tmpdir(), "testlab-gpu-stop-"));
  const dbPath = onDisk ? path.join(artifactsDir, "testlab.sqlite") : ":memory:";
  const store = new TestLabStore({ dbPath, artifactsDir });
  t.after(() => {
    store.close();
    rmSync(artifactsDir, { recursive: true, force: true });
  });
  const scenario = store.createScenarioDraft({
    scenario_id: "gpu-stop",
    title: "GPU reservation lifecycle",
    goal: "Keep the card assigned until the first solver stops",
    mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-gpu",
    source_kind: "mx3", evidence_tier: "legacy_compat",
    entrypoint_source: "# study\n",
    package_files: { "reference.mx3": "Run(1e-9)\n" },
    steps: [{ step_id: "s1", action: "Run" }],
    assertions: [
      { assertion_id: "solver", step_id: "s1", kind: "solver.completed" },
      {
        assertion_id: "value", step_id: "s1", kind: "numeric.close",
        actual: { artifact: "observables.json", field: "mz" }, reference: { field: "mz" },
        expected_value: 1, atol: 0.01, rtol: 0, unit: "1",
      },
    ],
  });
  return { store, scenario };
}

function queuedPair(t: TestContext, legacy = false, onDisk = false, heartbeat = true) {
  const { store, scenario } = createStudy(t, onDisk);
  for (const engine of ["mumax3", "fullmag"] as const) {
    store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: engine === "mumax3" ? "env-mumax3-oracle" : "env-fullmag-solver-gpu",
      requested_profile: engine === "mumax3" ? "mumax3-cuda-fp32" : "fullmag-solver-gpu",
      requested_solver_spec: {
        engine, device: "gpu", discretization: "fdm", precision: engine === "mumax3" ? "single" : "double",
      },
      force_rerun: true,
    });
  }
  const claim = (worker: string) => store.claimNextAttempt({
    worker_type: "runner-solver", worker_id: worker, node_id: "same-host",
    environment_ids: [worker === "mx" ? "env-mumax3-oracle" : "env-fullmag-solver-gpu"],
    capabilities: ["gpu", "mumax3"], ...(legacy ? {} : { gpu_devices: [gpu] }),
  });
  const first = claim("mx")!;
  if (!legacy) assert.equal(first.allocated_gpu?.uuid, gpu.uuid);
  const lease = {
    worker_id: "mx", lease_token: first.lease_token, lease_generation: first.lease_generation,
  };
  if (heartbeat) store.heartbeatAttempt(first.attempt_id, { ...lease, target_execution_id: "mumax3_running" });
  return { store, first, lease, claim };
}

for (const verdict of ["cancelled", "failed", "timed_out", "infra_error"] as const) {
  test(`an unconfirmed ${verdict} MuMax3 attempt holds its GPU across environments`, (t) => {
    const { store, first, lease, claim } = queuedPair(t);
    if (verdict === "cancelled") store.cancelRun(first.lab_run_id);
    const run = store.completeAttempt(first.attempt_id, {
      ...lease, status: verdict === "cancelled" ? "cancelled" : "failed", verdict,
      target_confirmed_stopped: false,
      // A completion missing a native ID must not erase the submitted job's ID.
      ...(verdict === "timed_out" ? { target_execution_id: null } : {}),
    });
    assert.equal(run.status, "reconciling");
    assert.equal(run.attempts[0]?.target_execution_id, "mumax3_running");
    assert.equal(run.attempts[0]?.reservations[0]?.status, "held_reconciling");
    assert.equal(claim("other"), null);
    assert.throws(() => store.heartbeatAttempt(first.attempt_id, lease), LeaseMismatchError);
    const reconciled = store.reconcileAttempt(first.attempt_id, { confirmed_target_state: "stopped" });
    assert.equal(reconciled.verdict, verdict);
    assert.equal(reconciled.status, verdict === "cancelled" ? "cancelled" : "completed");
    assert.equal(reconciled.attempts[0]?.status, verdict === "cancelled" ? "cancelled" : "failed");
    assert.equal(claim("other")?.allocated_gpu?.uuid, gpu.uuid);
  });
}

test("an explicitly unconfirmed GPU job remains held even without the first heartbeat", t => {
  const { store, first, lease, claim } = queuedPair(t, false, false, false);
  const run = store.completeAttempt(first.attempt_id, {
    ...lease, status: "failed", verdict: "timed_out", target_execution_id: null, target_confirmed_stopped: false,
  });
  assert.equal(run.status, "reconciling");
  assert.ok(run.attempts[0]?.wait_reason?.includes(first.attempt_id));
  assert.equal(run.attempts[0]?.target_execution_id, null);
  assert.equal(claim("other"), null);
});

test("a second heartbeat cannot replace a live MuMax3 target", t => {
  const { store, first, lease } = queuedPair(t);
  assert.throws(() => store.heartbeatAttempt(first.attempt_id, {
    ...lease, target_execution_id: "different",
  }), { code: "TARGET_EXECUTION_ID_MISMATCH" });
  const stillRunning = store.heartbeatAttempt(first.attempt_id, { ...lease, target_execution_id: "  " });
  assert.equal(stillRunning.target_execution_id, "mumax3_running");
});

test("MuMax3 completion for a conflicting target cannot clear the original reservation", t => {
  const { store, first, lease, claim } = queuedPair(t);
  const run = store.completeAttempt(first.attempt_id, {
    ...lease, status: "failed", verdict: "timed_out", target_execution_id: "other", target_confirmed_stopped: true,
  });
  assert.equal(run.status, "reconciling");
  assert.equal(run.attempts[0]?.target_execution_id, "mumax3_running");
  assert.equal(claim("other"), null);
});

test("reconciliation cannot release a GPU using another target's stop confirmation", (t) => {
  const { store, first, lease, claim } = queuedPair(t);
  store.completeAttempt(first.attempt_id, {
    ...lease, status: "failed", verdict: "infra_error", target_confirmed_stopped: false,
  });
  assert.throws(() => store.reconcileAttempt(first.attempt_id, {
    confirmed_target_state: "stopped", target_execution_id: "another_target",
  }), { code: "TARGET_EXECUTION_ID_MISMATCH" });
  const held = store.getRun(first.lab_run_id)?.attempts[0];
  assert.equal(held?.target_execution_id, "mumax3_running");
  assert.equal(held?.reservations[0]?.status, "held_reconciling");
  assert.equal(claim("other"), null);
  const released = store.reconcileAttempt(first.attempt_id, {
    confirmed_target_state: "stopped", target_execution_id: null,
  });
  assert.equal(released.attempts[0]?.target_execution_id, "mumax3_running");
  assert.equal(claim("other")?.allocated_gpu?.uuid, gpu.uuid);
});

test("a Fullmag label or variant ID cannot stand in for a MuMax3 oracle", (t) => {
  const { store, scenario } = createStudy(t);
  const spec = { engine: "fullmag", device: "cpu", discretization: "fdm", precision: "double" } as const;
  const campaign = store.createComparisonCampaign(scenario.scenario_id, {
    include_mumax3_oracle: false, force_rerun: true,
    variants: [
      { variant_id: "reference", label: "mumax3-oracle", enabled: true, spec, override_script: "# first\n" },
      { variant_id: "candidate", label: "Fullmag", enabled: true, spec, override_script: "# second\n" },
    ],
  });
  assert.equal(campaign.run_ids.length, 2);
  for (const id of campaign.run_ids) {
    const job = store.claimNextAttempt({
      worker_id: "cpu", worker_type: "runner-solver", capabilities: ["cpu", "python3"],
      environment_ids: ["env-fullmag-solver"],
    })!;
    const lease = { worker_id: "cpu", lease_token: job.lease_token, lease_generation: job.lease_generation };
    store.uploadAttemptArtifact(job.attempt_id, {
      ...lease, relative_path: "observables.json", content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mz: 1 })).toString("base64"),
    });
    const run = store.completeAttempt(job.attempt_id, {
      ...lease, status: "completed", solver_completed: true, solver_exit_code: 0, solver_duration_ms: 100,
      target_execution_id: id, resolved_profile: job.requested_profile, resolved_solver_spec: spec,
      resolved_lane: "fdm_cpu", fidelity_status: "verified",
      telemetry: {
        requested_profile: job.requested_profile, resolved_profile: job.requested_profile,
        target_execution_id: id, telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true, missing_required_metrics: [], cpu_time_s: 0.1, cpu_avg_pct: 50,
        cpu_peak_pct: 80, ram_peak_bytes: 4096, gpu_device_id: null, gpu_driver_version: null,
        gpu_avg_util_pct: null, gpu_peak_util_pct: null, vram_peak_bytes: null, gpu_devices: [],
        telemetry_jsonl_path: null, telemetry_jsonl_sha256: null,
      },
    });
    assert.equal(run.verdict, "passed", run.attempts[0]?.result?.verification_reasons.join(", "));
  }
  // Exercise both the run's own reference and its sibling's campaign reference.
  for (const lab_run_id of campaign.run_ids) {
    for (const variant_id of ["reference", "mumax3-oracle"]) {
      for (const source of ["baseline_variant", "oracle_mumax3"] as const) {
        const preview = store.evaluateDraftCriteria(scenario.scenario_id, {
          lab_run_id, assertions: [{
            assertion_id: "parity", step_id: "s1", kind: "parity.close",
            actual: { artifact: "observables.json", field: "mz" },
            baseline: { source, variant_id, field: "mz" }, atol: 0.01, rtol: 0, unit: "1",
          }],
        });
        const valid = source === "baseline_variant" && variant_id === "reference";
        assert.equal(preview.would_pass, valid);
        assert.equal(preview.results[0]?.expected, valid ? 1 : null);
      }
    }
  }
});

test("cancellation with confirmed stop releases the GPU immediately", (t) => {
  const { store, first, lease, claim } = queuedPair(t);
  store.cancelRun(first.lab_run_id);
  const run = store.completeAttempt(first.attempt_id, {
    ...lease, status: "cancelled", target_confirmed_stopped: true,
  });
  assert.equal(run.status, "cancelled");
  assert.equal(claim("other")?.allocated_gpu?.uuid, gpu.uuid);
});

for (const mode of ["missing", "different", "banner-only", "confirmed", "legacy"] as const) {
  test(`MuMax3 with ${mode} GPU evidence only supplies a reference when eligible`, (t) => {
    const { store, first, lease } = queuedPair(t, mode === "legacy", mode === "confirmed");
    store.uploadAttemptArtifact(first.attempt_id, {
      ...lease, relative_path: "observables.json", content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mz: 1 })).toString("base64"),
    });
    store.uploadAttemptArtifact(first.attempt_id, {
      ...lease, relative_path: "series.json", content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({
        x_label: "t", x_unit: "s", x: [0, 1], channels: { mz: { unit: "1", values: [0, 1] } },
      })).toString("base64"),
    });
    const uuid = mode === "confirmed" || mode === "banner-only"
      ? gpu.uuid.toLowerCase() : mode === "different" ? "GPU-9999" : null;
    const proof = {
      check_id: "mumax3_compute_gpu", label: "MuMax3 CUDA process GPU UUID", expected: gpu.uuid,
      observed: uuid, passed: mode === "confirmed", severity: "warning" as const,
    };
    const run = store.completeAttempt(first.attempt_id, {
      ...lease, status: "completed", solver_exit_code: 0, solver_completed: true,
      target_confirmed_stopped: true, confirmed_gpu_uuid: uuid, resolved_profile: first.requested_profile,
      resolved_solver_spec: {
        engine: "mumax3", discretization: "fdm", device: "gpu", precision: "single",
        gpu_uuid: uuid, oracle_version: "3.10",
      },
      fidelity_status: "verified", fidelity_checks: mode === "legacy" || mode === "banner-only" ? [] : [proof],
      solver_duration_ms: 100, executed_commit_sha: "a".repeat(40),
      telemetry: {
        requested_profile: first.requested_profile, resolved_profile: first.requested_profile,
        target_execution_id: "mumax3_running", telemetry_profile_version: "telemetry/v1-gpu",
        telemetry_complete: true, missing_required_metrics: [], cpu_time_s: 0.1, cpu_avg_pct: 50,
        cpu_peak_pct: 80, ram_peak_bytes: 4096, gpu_device_id: gpu.uuid, gpu_driver_version: "560",
        gpu_avg_util_pct: 60, gpu_peak_util_pct: 80, vram_peak_bytes: 4096, gpu_devices: [],
        telemetry_jsonl_path: null, telemetry_jsonl_sha256: null,
      },
    });
    const eligible = mode === "legacy" || mode === "confirmed";
    assert.equal(run.verdict, eligible ? "passed" : mode === "different" ? "infra_error" : "incomplete",
      run.attempts[0]?.result?.verification_reasons.join(", "));
    const reference = store.getScenarioOracleReference(first.scenario_id);
    assert.equal(reference.lab_run_id, eligible ? run.lab_run_id : null);
    if (mode === "banner-only") {
      assert.equal(run.confirmed_gpu_uuid, null);
      assert.ok(run.attempts[0]?.result?.verification_reasons.includes("GPU_UUID_UNVERIFIED"));
    }

    const selection = { scenarioId: first.scenario_id, metricKey: "mz", runIds: [run.lab_run_id] };
    const checkComparison = (qualified: boolean) => {
      const preview = store.evaluateDraftCriteria(first.scenario_id, {
        lab_run_id: run.lab_run_id,
        assertions: [{
          assertion_id: "preview", step_id: "s1", kind: "parity.close",
          actual: { artifact: "observables.json", field: "mz" },
          baseline: { source: "oracle_mumax3", field: "mz" }, atol: 0.01, rtol: 0, unit: "1",
        }],
      });
      assert.equal(preview.would_pass, qualified);
      assert.equal(preview.results[0]?.observed, 1);
      assert.equal(preview.results[0]?.expected, qualified ? 1 : null);
      for (const baselineRunId of [undefined, run.lab_run_id]) {
        const view = store.compareStudyResults({ ...selection, baselineRunId });
        assert.equal(view.baseline_run_id, qualified ? run.lab_run_id : null);
        assert.equal(view.channels[0]?.is_baseline, qualified);
        assert.equal(view.channels[0]?.passed, qualified);
        assert.deepEqual(view.channels[0]?.y_values, [0, 1]);
        if (!qualified) assert.deepEqual(view.channels[0]?.delta_values, []);
      }
    };
    checkComparison(eligible);
    if (mode !== "confirmed") return;
    assert.equal(store.getStudyCheckoutTrends(selection).series.length, 1);

    // Simulate older cache rows that copied the allocated UUID from a GPU model banner.
    // The attempt stays in history, but only a matching process observation is reusable.
    const db = new DatabaseSync(store.dbPath);
    try {
      const setChecks = db.prepare("UPDATE run_attempts SET fidelity_checks_json = ? WHERE attempt_id = ?");
      for (const checks of [
        [], [{ ...proof, passed: false }], [{ ...proof, observed: "GPU-9999" }],
        [{ ...proof, expected: "GPU-9999" }], [proof, { ...proof, observed: "GPU-9999" }],
      ]) {
        setChecks.run(JSON.stringify(checks), first.attempt_id);
        assert.equal(store.getScenarioOracleReference(first.scenario_id).found, false);
        assert.equal(store.getRun(run.lab_run_id)?.verdict, "passed");
        checkComparison(false);
        const trends = store.getStudyCheckoutTrends(selection);
        assert.equal(trends.series.length, 0);
        assert.equal(trends.excluded_attempt_count, 1);
      }
      setChecks.run(JSON.stringify([proof]), first.attempt_id);
      assert.equal(store.getScenarioOracleReference(first.scenario_id).lab_run_id, run.lab_run_id);

      checkComparison(true);
      assert.equal(store.getStudyCheckoutTrends(selection).series.length, 1);

      // Before per-device reservations neither the grant nor its identity was recorded.
      db.prepare(`UPDATE run_attempts SET allocated_gpu_uuid = NULL, confirmed_gpu_uuid = NULL,
        fidelity_checks_json = '[]' WHERE attempt_id = ?`).run(first.attempt_id);
      assert.equal(store.getScenarioOracleReference(first.scenario_id).lab_run_id, run.lab_run_id);
      checkComparison(true);
    } finally {
      db.close();
    }
  });
}

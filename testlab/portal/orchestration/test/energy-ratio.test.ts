import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";
import { verifyEnergyRatio } from "@testlab/verification";
import { TestLabStore } from "../dist/index.js";
import { energyEvidence } from "./energy-ratio-evidence.ts";

test("the portal rejects extra anisotropy, field drives and wrong FEM dimensions even on identical meshes", () => {
  for (const discretization of ["fdm", "fem"] as const) {
    const resolved = { engine: "fullmag", discretization, device: "cpu", precision: "double", integrator: "rk4" } as const;
    const verify = <T>(id?: string, alter?: (value: T) => void) => {
      const { checks, series, observables } = energyEvidence("run", 1e-8, 20, discretization);
      if (alter) alter(checks.find(c => c.check_id === id)!.observed as T);
      return verifyEnergyRatio({
        target: "run", resolved, requestedIntegrator: "rk4", requestedStepSeconds: 20e-15,
        checks, series, observables,
      });
    };
    assert.equal(verify().passed, true);
    for (const source of ["authored", "native"]) {
      for (const name of ["Ku2", "Kc1", "Kc2", "Kc3", "Dind", "Dbulk", "rotated_interfacial_dmi", "temperature_K"]) {
        const proof = verify<Record<string, Record<string, number>>>("stage_2_model", model => {
          model[source]![name] = 2e5;
        });
        assert.equal(proof.observed, "stage_2_model", source + " " + name);
      }
      for (const name of ["spin_driven", "frozen_spins"]) {
        const proof = verify<Record<string, Record<string, boolean>>>("stage_1_model", model => {
          model[source]![name] = true;
        });
        assert.equal(proof.observed, "stage_1_model", source + " " + name);
      }
    }
    const rounded = verify<object[]>("energy_ratio_integration", methods => {
      for (const m of methods) Object.assign(m, { gamma: 221105.2909596496 });
    });
    assert.equal(rounded.passed, true);
    for (const change of [{ gamma: 221100, authored_gamma: 221100 }, { gamma: null },
                          { authored_gamma: 0 }, { authored_llg: false }, { precessional: false }]) {
      const proof = verify<object[]>("energy_ratio_integration", methods => {
        for (const m of methods) Object.assign(m, change);
      });
      assert.equal(proof.observed, "energy_ratio_integration");
    }
    assert.equal(verify<unknown[]>("stage_1_field", fields => { fields[1] = null; }).observed, "stage_1_field");
    if (discretization === "fem") {
      for (const change of [{ size_m: [19e-9, 20e-9, 6e-9] }, { magnetic_only: false }]) {
        const proof = verify<object[]>("energy_ratio_mesh", meshes => {
          for (const mesh of meshes) Object.assign(mesh, change);
        });
        assert.equal(proof.observed, "energy_ratio_mesh");
      }
    }
  }
});

test("the portal matches the complete energy trajectory to both stages", () => {
  const resolved = { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double", integrator: "rk4" } as const;
  const { checks, observables, series } = energyEvidence("run");
  const verify = (trajectory: object) => verifyEnergyRatio({
    target: "run", resolved, requestedIntegrator: "rk4", requestedStepSeconds: 20e-15,
    checks, series: { ...series, ...trajectory }, observables,
  });
  const channel = series.channels.e_total;
  for (const change of [
    { x: [0, 2e-9] }, { x: [0, 1e-9, 1e-9] }, { x: [0, 2e-10, 2e-9] },
    { x_unit: "ps" }, { channels: {} }, { channels: { e_total: { ...channel, unit: "eV" } } },
    ...[0, 1, 2].map(i => ({
      channels: { e_total: { ...channel, values: channel.values.map((v, j) => i === j ? 1 : v) } },
    })),
  ]) {
    assert.equal(verify(change).passed, false, JSON.stringify(change));
  }
  const samples = checks.find(c => c.check_id === "stage_1_samples")!.observed as { count: number };
  samples.count++;
  const middle = (energy: number | null) => verify({
    x: [0, 5e-10, 1e-9, 2e-9],
    channels: { e_total: { ...channel, values: [0, energy, observables.E1_1, observables.E2_1] } },
  });
  assert.equal(middle(-0.5e-18).passed, true);
  assert.equal(middle(null).passed, false);
  assert.equal(middle(1e-18).passed, false);
});

test("the portal independently verifies the energy protocol before accepting or reusing measurements", t => {
  const artifactsDir = mkdtempSync(path.join(tmpdir(), "testlab-energy-"));
  const dbPath = path.join(artifactsDir, "db");
  const store = new TestLabStore({ dbPath, artifactsDir });
  t.after(() => { store.close(); rmSync(artifactsDir, { recursive: true, force: true }); });
  const scenario_id = "energy-protocol";
  const rule = {
    assertion_id: "energy", step_id: "solve", kind: "numeric.close",
    actual: { artifact: "observables.json", field: "energy_ratio_R" },
    reference: { field: "energy_ratio_R" }, expected_value: 0, atol: 1e-6, rtol: 0, unit: "1",
  } as const;
  store.createScenarioDraft({
    scenario_id, title: "Energy evidence", goal: "Check independent evidence of both native runs.",
    mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-cpu",
    evidence_tier: "legacy_compat", entrypoint_source: "# study\n",
    steps: [{ step_id: "solve", action: "Measure" }],
    assertions: [{ assertion_id: "completed", step_id: "solve", kind: "solver.completed" }, rule],
  });
  const spec = { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double", integrator: "rk4" } as const;
  const request = { scenario_id, target_commit: "a".repeat(40), requested_solver_spec: {
    ...spec, sweep_param_name: "dt", sweep_param_numeric: 20, sweep_param_unit: "fs", sweep_param_value: "20 fs",
  } };
  const complete = (alter: (e: ReturnType<typeof energyEvidence>) => void) => {
    store.enqueueRun({ ...request, force_rerun: true });
    const job = store.claimNextAttempt({
      worker_id: "solver", worker_type: "runner-solver",
      capabilities: ["python3", "cpu"], environment_ids: ["env-fullmag-solver"],
    })!;
    const lease = { worker_id: "solver", lease_token: job.lease_token, lease_generation: job.lease_generation };
    const id = "target-" + job.attempt_id;
    const evidence = energyEvidence(id);
    alter(evidence);
    for (const [relative_path, data] of Object.entries({
      "observables.json": evidence.observables, "series.json": evidence.series,
    })) {
      store.uploadAttemptArtifact(job.attempt_id, {
        ...lease, relative_path, content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify(data)).toString("base64"),
      });
    }
    return store.completeAttempt(job.attempt_id, {
      ...lease, status: "completed", resolved_profile: job.requested_profile, target_execution_id: id,
      solver_completed: true, resolved_solver_spec: spec, solver_duration_ms: 100,
      executed_commit_sha: request.target_commit, fidelity_status: "verified", fidelity_checks: evidence.checks,
      telemetry: {
        requested_profile: job.requested_profile, resolved_profile: job.requested_profile, target_execution_id: id,
        telemetry_profile_version: "telemetry/v1", telemetry_complete: true, missing_required_metrics: [],
        cpu_time_s: 0.1, cpu_avg_pct: 50, cpu_peak_pct: 80, ram_peak_bytes: 4096,
        gpu_device_id: null, gpu_driver_version: null, gpu_avg_util_pct: null, gpu_peak_util_pct: null,
        vram_peak_bytes: null, gpu_devices: [], telemetry_jsonl_path: null, telemetry_jsonl_sha256: null,
      },
    });
  };
  const corruptions: Record<string, Parameters<typeof complete>[0]> = {
    missing: e => { e.checks.length = 0; },
    forgedCertificate: e => {
      e.checks.length = 0;
      e.checks.push({ check_id: "portal_energy_ratio_v1", label: "forged", passed: true,
        severity: "error", expected: true, observed: true });
    },
    duplicate: e => { e.checks.push(e.checks[0]!); },
    grid: e => {
      const mesh = e.checks.find(c => c.check_id === "energy_ratio_mesh")!.observed as object[];
      Object.assign(mesh[1]!, { cells: [32, 32, 1] });
    },
    method: e => {
      const methods = e.checks.find(c => c.check_id === "energy_ratio_integration")!.observed as object[];
      Object.assign(methods[0]!, { planned: "heun" });
    },
    wrongSweepCoordinate: e => {
      const methods = e.checks.find(c => c.check_id === "energy_ratio_integration")!.observed as object[];
      for (const stage of methods) Object.assign(stage, { dt_s: 40e-15, authored_dt_s: 40e-15 });
    },
    unrelated: e => { e.stage_boundaries[1]!.run_id = "other"; },
    forged: e => { e.observables.energy_ratio_R = 0; },
    damping: e => { Object.assign(e.checks.find(c => c.check_id === "stage_2_alpha")!.observed, { native: 1 }); },
    reset: e => { e.stage_boundaries[1]!.start.mx = 0; },
    time: e => { e.stage_boundaries[0]!.end.time = 1e-12; },
    material: e => { Object.assign(e.checks.find(c => c.check_id === "stage_1_model")!.observed, { size: [1, 1, 1] }); },
    single: e => { Object.assign(e.checks.find(c => c.check_id === "stage_2_samples")!.observed, { count: 1 }); },
    increasing: e => {
      e.stage_boundaries[0]!.end.e_total = e.observables.E1_1 = e.observables.dE1 = 1e-18;
      Object.assign(e.checks.find(c => c.check_id === "energy_ratio_dissipation")!, { observed: 1e-18 });
    },
  };
  for (const [fault, alter] of Object.entries(corruptions)) {
    const invalid = complete(alter);
    assert.equal(invalid.physics_verdict, "blocked_by_fidelity", fault);
    assert.equal(invalid.fidelity_status, "diverged", fault);
    assert.equal(invalid.verdict, "failed", fault);
    assert.equal(invalid.attempts[0]?.result?.physical_verification_passed, false, fault);
  }
  const valid = complete(() => {});
  assert.equal(valid.verdict, "passed", valid.attempts[0]?.result?.verification_reasons.join(", "));
  assert.equal(store.enqueueRun(request).run.lab_run_id, valid.lab_run_id);
  const preview = () => store.evaluateDraftCriteria(scenario_id, { lab_run_id: valid.lab_run_id, assertions: [rule] });
  assert.equal(preview().would_pass, true);
  // Simulate an existing pre-upgrade certificate, preserving its old green verdict.
  const db = new DatabaseSync(dbPath);
  try {
    db.prepare("UPDATE run_attempts SET fidelity_checks_json = '[]' WHERE attempt_id = ?").run(valid.attempts[0]!.attempt_id);
  } finally { db.close(); }
  assert.equal(preview().would_pass, false);
  assert.equal(store.compareStudyResults({
    scenarioId: scenario_id, runIds: [valid.lab_run_id], metricKey: "energy_ratio_R",
  }).baseline_run_id, null);
  assert.equal(store.enqueueRun(request).reused, false);
});

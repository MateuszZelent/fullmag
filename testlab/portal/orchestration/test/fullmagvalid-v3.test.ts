import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  analyzeMx3Source,
  canonicalSolverSpecHash,
  checkSolverSpecLegality,
  generateVariantScript,
  getPlannerCapabilityMatrix,
  renderVariantPlan,
  TestLabStore,
} from "../dist/index.js";

function createTempStore(): { store: TestLabStore; dir: string } {
  const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-v3-"));
  const store = new TestLabStore({
    dbPath: path.join(dir, "testlab.sqlite"),
    artifactsDir: path.join(dir, "artifacts"),
  });
  return { store, dir };
}

test("Planner capability matrix enforces exact Fullmag FDM/FEM precision and Airbox legality", () => {
  const matrix = getPlannerCapabilityMatrix();
  assert.ok(matrix.length >= 10);

  const fdmCpuFp32 = checkSolverSpecLegality({
    engine: "fullmag",
    discretization: "fdm",
    device: "cpu",
    precision: "single",
  });
  assert.equal(fdmCpuFp32.supported, false);
  assert.match(fdmCpuFp32.reason, /fdm\.rs:2639/);

  const femGpuFp32 = checkSolverSpecLegality({
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "single",
  });
  assert.equal(femGpuFp32.supported, false);
  assert.match(femGpuFp32.reason, /fem\.rs:2831/);

  const fkWithAirbox = checkSolverSpecLegality({
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "fredkin_koehler",
    fem_airbox: {
      padding_factor: 3,
      boundary: "poisson_robin",
      hmax_nm: 8,
      growth_rate: 1.35,
    },
  });
  assert.equal(fkWithAirbox.supported, false);
  assert.match(fkWithAirbox.reason, /Fredkin-Koehler/);

  const fdmGpuFp32 = checkSolverSpecLegality({
    engine: "fullmag",
    discretization: "fdm",
    device: "gpu",
    precision: "single",
  });
  assert.equal(fdmGpuFp32.supported, true);
  assert.equal(fdmGpuFp32.precisionPolicyId, "single_storage_fp64_reduction.v1");

  const femRobinAirbox = checkSolverSpecLegality({
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: {
      padding_factor: 3,
      boundary: "poisson_robin",
      hmax_nm: 6,
      growth_rate: 1.3,
    },
  });
  assert.equal(femRobinAirbox.supported, true);
});

test("analyzeMx3Source detects mid-stage m reset and alpha mutation and emits FEM/FDM variant scripts", () => {
  const anisenergyMx3 = [
    "SetGridsize(32, 32, 1)",
    "SetCellsize(4e-9, 4e-9, 4e-9)",
    "Msat = 800e3",
    "Aex = 13e-12",
    "Ku1 = 5e5",
    "anisU = vector(0, 0, 1)",
    "EnableDemag = false",
    "m = uniform(1, 0, 0.1)",
    "alpha = 1",
    "Run(1e-9)",
    "m = uniform(1, 0, 0.1)",
    "alpha = 0",
    "Run(1e-9)",
    'expect("dE0/dE1", dE0/dE1, 0, 1e-6)',
  ].join("\n");

  const translated = analyzeMx3Source(anisenergyMx3);
  assert.deepEqual(translated.detected_grid, [32, 32, 1]);
  assert.equal(translated.stages_detected, 2);
  assert.equal(translated.fidelity_status, "warning");
  assert.equal(translated.diagnostics.length, 2);
  assert.equal(translated.diagnostics[0]!.symbol, "m");
  assert.equal(translated.diagnostics[0]!.line, 11);
  assert.equal(translated.diagnostics[1]!.symbol, "alpha");
  assert.equal(translated.diagnostics[1]!.line, 12);
  assert.equal(translated.extracted_expects.length, 1);
  assert.equal(translated.extracted_expects[0]!.tolerance, 1e-6);

  const femScript = generateVariantScript(translated.study_py, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: {
      padding_factor: 4,
      boundary: "poisson_robin",
      hmax_nm: 5,
      hmin_nm: 1.5,
      growth_rate: 1.25,
    },
  });
  assert.match(femScript, /FEM_AIRBOX_CONFIG/);
  assert.match(femScript, /"padding_factor": 4/);
  assert.match(femScript, /"hmax_nm": 5/);

  const fkScript = generateVariantScript(translated.study_py, {
    engine: "fullmag",
    discretization: "fem",
    device: "cpu",
    precision: "double",
    fem_demag: "fredkin_koehler",
  });
  assert.match(fkScript, /FEM_AIRBOX_CONFIG = None/);

  const plan = renderVariantPlan({
    study_py: translated.study_py,
    reference_mx3: anisenergyMx3,
    include_mumax3_oracle: true,
    sweep_param_name: "dt",
    sweep_param_unit: "fs",
    sweep_points: [
      { label: "40fs", value: 40 },
      { label: "20fs", value: 20 },
    ],
    variants: [
      {
        variant_id: "fdm-gpu-fp64",
        label: "FDM GPU FP64",
        enabled: true,
        spec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
        override_script: "# custom user override\n",
      },
      {
        variant_id: "fdm-cpu-fp32",
        label: "FDM CPU FP32 (blocked)",
        enabled: true,
        spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "single" },
      },
    ],
  });

  // 1 MuMax3 baseline + 2 runnable FDM GPU FP64 + 2 blocked FDM CPU FP32 = 5 total, 3 runnable, 2 blocked
  assert.equal(plan.total_simulations, 5);
  assert.equal(plan.runnable_simulations, 3);
  assert.equal(plan.blocked_simulations, 2);
  const overrideJob = plan.jobs.find((j) => j.variant_id === "fdm-gpu-fp64");
  assert.equal(overrideJob?.script_source, "user_override");
  assert.equal(overrideJob?.effective_script, "# custom user override\n");
});

test("End-to-end v3 campaign, fidelity gate, oracle cache isolation, convergence order, checkout trends, and dry-run criteria", () => {
  const { store, dir } = createTempStore();
  try {
    const scenario = store.createScenarioDraft({
      scenario_id: "anisenergy-v3-test",
      title: "Anisenergy Parity & Convergence",
      goal: "Verify MuMax3 vs Fullmag energy conservation and dt convergence.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      source_kind: "mx3",
      study_family: "anisotropy_energy",
      evidence_tier: "legacy_compat",
      entrypoint_source: "print('base study')\n",
      package_files: {
        "reference.mx3": "SetGridsize(32, 32, 1)\nRun(1e-9)\n",
        "variants/fdm_gpu_fp64_40fs.py": "print('variant override')\n",
      },
      steps: [{ step_id: "s1", action: "Run solver" }],
      assertions: [
        {
          assertion_id: "solver_ok",
          step_id: "s1",
          kind: "solver.completed",
        },
        {
          assertion_id: "energy_ratio",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "energy_ratio_R" },
          reference: { sha256: "", field: "energy_ratio_R" },
          expected_value: 0,
          atol: 1e-6,
          rtol: 0,
          unit: "1",
        },
      ],
    });

    // Multi-file inspection & path traversal protection
    const files = store.listVersionPackageFiles(scenario.latest_version_id);
    assert.ok(files.includes("reference.mx3"));
    assert.ok(files.includes("scenario.py"));
    const mx3File = store.readVersionPackageFile(scenario.latest_version_id, "reference.mx3");
    assert.ok(mx3File?.content.includes("SetGridsize"));
    assert.throws(() => store.readVersionPackageFile(scenario.latest_version_id, "../secret.txt"));
    assert.throws(() => store.readVersionPackageFile(scenario.latest_version_id, "/etc/passwd"));

    // Distinct cache keys for FP32 vs FP64
    const hashFp64 = canonicalSolverSpecHash({
      engine: "fullmag",
      discretization: "fdm",
      device: "gpu",
      precision: "double",
    });
    const hashFp32 = canonicalSolverSpecHash({
      engine: "fullmag",
      discretization: "fdm",
      device: "gpu",
      precision: "single",
    });
    assert.notEqual(hashFp64, hashFp32);

    // Create comparison campaign with MuMax3 Oracle + FDM CPU FP64 sweep (dt = 40, 20, 10) + blocked FDM CPU FP32
    const commitA = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const commitB = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const campaign = store.createComparisonCampaign(scenario.scenario_id, {
      title: "Anisenergy dt sweep",
      target_commit: commitA,
      target_ref: "master",
      include_mumax3_oracle: true,
      sweep_param_name: "dt",
      sweep_param_unit: "fs",
      sweep_points: [
        { label: "40fs", value: 40 },
        { label: "20fs", value: 20 },
        { label: "10fs", value: 10 },
      ],
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
        },
        {
          variant_id: "fdm-cpu-fp32",
          label: "FDM CPU FP32",
          enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "single" },
        },
      ],
    });

    assert.equal(campaign.execution_summary.total, 7); // 1 oracle + 3 cpu fp64 + 3 blocked cpu fp32
    assert.equal(campaign.execution_summary.unsupported, 3);
    assert.equal(campaign.run_ids.length, 4);

    // Register workers: 1 MuMax3 GPU worker, 1 CPU worker
    store.registerWorker({
      worker_id: "w-mumax",
      worker_type: "runner-solver",
      capabilities: ["mumax3", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-mumax3-oracle", "env-fullmag-solver-gpu"],
    });
    store.registerWorker({
      worker_id: "w-cpu",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });

    // Claim & complete MuMax3 oracle run
    const oracleAssign = store.claimNextAttempt({
      worker_id: "w-mumax",
      worker_type: "runner-solver",
      capabilities: ["mumax3", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(oracleAssign);
    assert.equal(oracleAssign.execution_adapter, "mumax3_oracle");

    const uploadJson = (attemptId: string, workerId: string, leaseToken: string, gen: number, relPath: string, obj: unknown) => {
      store.uploadAttemptArtifact(attemptId, {
        worker_id: workerId,
        lease_token: leaseToken,
        lease_generation: gen,
        relative_path: relPath,
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify(obj), "utf8").toString("base64"),
      });
    };

    uploadJson(oracleAssign.attempt_id, "w-mumax", oracleAssign.lease_token, oracleAssign.lease_generation, "observables.json", {
      energy_ratio_R: 5.78e-7,
      mz_final: 0.998,
    });
    uploadJson(oracleAssign.attempt_id, "w-mumax", oracleAssign.lease_token, oracleAssign.lease_generation, "series.json", {
      x_label: "t",
      x_unit: "ns",
      x: [0, 0.5, 1.0],
      channels: { mz: { unit: "1", values: [0.1, 0.6, 0.998] } },
    });
    const oracleCompleted = store.completeAttempt(oracleAssign.attempt_id, {
      worker_id: "w-mumax",
      lease_token: oracleAssign.lease_token,
      lease_generation: oracleAssign.lease_generation,
      status: "completed",
      resolved_profile: "mumax3-cuda-fp32",
      target_execution_id: "mumax3-run-1",
      solver_completed: true,
      solver_duration_ms: 420,
      telemetry: {
        target_execution_id: "mumax3-run-1",
        requested_profile: "mumax3-cuda-fp32",
        resolved_profile: "mumax3-cuda-fp32",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.4,
        cpu_avg_pct: 25,
        cpu_peak_pct: 50,
        ram_peak_bytes: 256 * 1024 * 1024,
        gpu_device_id: "GPU-0",
        gpu_driver_version: "560.0",
        gpu_avg_util_pct: 80,
        gpu_peak_util_pct: 95,
        vram_peak_bytes: 512 * 1024 * 1024,
        gpu_devices: [],
        telemetry_jsonl_path: null,
        telemetry_jsonl_sha256: null,
      },
      resolved_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        oracle_version: "mumax3.10",
        gpu_name: "RTX 4090",
      },
      fidelity_status: "verified",
    });
    assert.equal(oracleCompleted.verdict, "passed");

    // Complete the 3 FDM CPU FP64 sweep points with exact 2nd-order error decay (4e-7, 1e-7, 2.5e-8)
    const sweepErrors = [4e-7, 1e-7, 2.5e-8];
    const completedCpuRuns: string[] = [];
    for (let i = 0; i < 3; i += 1) {
      const assign = store.claimNextAttempt({
        worker_id: "w-cpu",
        worker_type: "runner-solver",
        capabilities: ["python3", "cpu"],
        environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(assign);
      uploadJson(assign.attempt_id, "w-cpu", assign.lease_token, assign.lease_generation, "observables.json", {
        energy_ratio_R: sweepErrors[i]!,
        mz_final: 0.998 - sweepErrors[i]!,
      });
      uploadJson(assign.attempt_id, "w-cpu", assign.lease_token, assign.lease_generation, "series.json", {
        x_label: "t",
        x_unit: "ns",
        x: [0, 0.5, 1.0],
        channels: { mz: { unit: "1", values: [0.1, 0.6 - sweepErrors[i]!, 0.998 - sweepErrors[i]!] } },
      });
      const completed = store.completeAttempt(assign.attempt_id, {
        worker_id: "w-cpu",
        lease_token: assign.lease_token,
        lease_generation: assign.lease_generation,
        status: "completed",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        executed_commit_sha: commitA,
        target_execution_id: `fullmag-cpu-${i}`,
        solver_completed: true,
        solver_duration_ms: 1200 + i * 300,
        telemetry: {
          target_execution_id: `fullmag-cpu-${i}`,
          requested_profile: "fullmag-fdm-cpu-fp64",
          resolved_profile: "fullmag-fdm-cpu-fp64",
          telemetry_profile_version: "telemetry/v1",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 1.2 + i * 0.3,
          cpu_avg_pct: 95,
          cpu_peak_pct: 100,
          ram_peak_bytes: 512 * 1024 * 1024,
          gpu_device_id: null,
          gpu_driver_version: null,
          gpu_avg_util_pct: null,
          gpu_peak_util_pct: null,
          vram_peak_bytes: null,
          gpu_devices: [],
          telemetry_jsonl_path: null,
          telemetry_jsonl_sha256: null,
        },
        resolved_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "cpu",
          precision: "double",
          fdm_precision_policy: "full_double.v1",
        },
        fidelity_status: "verified",
      });
      assert.equal(completed.verdict, "passed");
      assert.equal(completed.physics_verdict, "passed");
      completedCpuRuns.push(completed.lab_run_id);
    }

    // Verify campaign converged to completed
    const refreshed = store.getCampaignDetail(campaign.campaign_id);
    assert.ok(refreshed);
    assert.equal(refreshed.status, "completed");
    assert.equal(refreshed.execution_summary.completed, 4);
    assert.equal(refreshed.physics_summary.passed, 4);

    // Verify results comparison (aligned curves + residuals + KPIs)
    const comparison = store.compareStudyResults({
      scenarioId: scenario.scenario_id,
      campaignId: campaign.campaign_id,
      metricKey: "mz",
    });
    assert.equal(comparison.channels.length, 4);
    assert.equal(comparison.baseline_run_id, oracleCompleted.lab_run_id);
    assert.equal(comparison.x_values.length, 3);

    // Verify convergence order p == 2.0 on energy_ratio_R over dt = 40, 20, 10 fs!
    const convergence = store.getStudyConvergence({
      scenarioId: scenario.scenario_id,
      campaignId: campaign.campaign_id,
      metricKey: "energy_ratio_R",
    });
    assert.equal(convergence.series.length, 1);
    assert.ok(convergence.series[0]!.observed_order_p !== null);
    assert.ok(Math.abs(convergence.series[0]!.observed_order_p! - 2.0) < 1e-6);

    // Verify independent MuMax3 Oracle cache hits even on a DIFFERENT Fullmag commit B!
    const oracleOnCommitB = store.enqueueRun({
      scenario_id: scenario.scenario_id,
      target_commit: commitB,
      requested_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        script_path: "reference.mx3",
      },
    });
    assert.equal(oracleOnCommitB.reused, true);
    assert.equal(oracleOnCommitB.dedup_status, "cache_hit");
    assert.equal(oracleOnCommitB.run.lab_run_id, oracleCompleted.lab_run_id);

    // Verify Experiment Fidelity Gate blocks false 'passed' even when numbers match!
    const divergedEnq = store.enqueueRun({
      scenario_id: scenario.scenario_id,
      target_commit: commitB,
      force_rerun: true,
      requested_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
    });
    const divAssign = store.claimNextAttempt({
      worker_id: "w-cpu",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(divAssign);
    uploadJson(divAssign.attempt_id, "w-cpu", divAssign.lease_token, divAssign.lease_generation, "observables.json", {
      energy_ratio_R: 1e-8,
    });
    const divDone = store.completeAttempt(divAssign.attempt_id, {
      worker_id: "w-cpu",
      lease_token: divAssign.lease_token,
      lease_generation: divAssign.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      executed_commit_sha: commitB,
      target_execution_id: "fullmag-div-1",
      solver_completed: true,
      telemetry: {
        target_execution_id: "fullmag-div-1",
        requested_profile: "fullmag-fdm-cpu-fp64",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 1.0,
        cpu_avg_pct: 90,
        cpu_peak_pct: 100,
        ram_peak_bytes: 256 * 1024 * 1024,
        gpu_device_id: null,
        gpu_driver_version: null,
        gpu_avg_util_pct: null,
        gpu_peak_util_pct: null,
        vram_peak_bytes: null,
        gpu_devices: [],
        telemetry_jsonl_path: null,
        telemetry_jsonl_sha256: null,
      },
      fidelity_status: "diverged",
      fidelity_checks: [
        {
          check_id: "stage2_m_reset",
          label: "Stage 2 initial mz",
          expected: 0.0995,
          observed: 1.0,
          passed: false,
          severity: "error",
          source_line: 11,
        },
      ],
    });
    assert.equal(divDone.fidelity_status, "diverged");
    assert.equal(divDone.physics_verdict, "blocked_by_fidelity");
    assert.equal(divDone.verdict, "failed");

    // Verify checkout trends across commitA and commitB
    const trends = store.getStudyCheckoutTrends({
      scenarioId: scenario.scenario_id,
      metricKey: "energy_ratio_R",
    });
    const cpuSeries = trends.series.find((s) => s.device === "cpu");
    assert.ok(cpuSeries);
    assert.equal(cpuSeries.points.length, 2);
    assert.equal(cpuSeries.points[0]!.run_count, 3);
    assert.equal(cpuSeries.points[1]!.run_count, 1);

    // Verify dry-run criteria evaluation on saved run WITHOUT mutating DB
    const dryRunTight = store.evaluateDraftCriteria(scenario.scenario_id, {
      lab_run_id: completedCpuRuns[0]!,
      assertions: [
        {
          assertion_id: "energy_ratio",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "energy_ratio_R" },
          reference: { sha256: "", field: "energy_ratio_R" },
          expected_value: 0,
          atol: 1e-7, // tighter than 4e-7 -> must fail dry run
          rtol: 0,
          unit: "1",
        },
      ],
    });
    assert.equal(dryRunTight.would_pass, false);
    assert.equal(dryRunTight.results[0]!.passed, false);

    // Confirm original run verdict is untouched
    const originalRun = store.getRun(completedCpuRuns[0]!);
    assert.equal(originalRun?.verdict, "passed");
    assert.equal(divergedEnq.run.lab_run_id, divDone.lab_run_id);
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

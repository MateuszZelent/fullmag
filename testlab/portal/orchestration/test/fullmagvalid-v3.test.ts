import assert from "node:assert/strict";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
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
  assert.equal(
    fdmGpuFp32.precisionPolicyId,
    "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1",
  );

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
  assert.match(femScript, /import fullmag as fm/);
  assert.match(femScript, /study\.engine\("fem"\)/);
  assert.match(femScript, /study\.device\("gpu", precision="double"\)/);
  assert.match(femScript, /study\.universe\.mesh\(/);
  assert.match(femScript, /maximum_element_size=5e-9/);
  assert.match(femScript, /growth_rate=1\.25/);
  assert.match(femScript, /film\.mesh\.configure\(/);
  assert.match(femScript, /study\.build_domain_mesh\(\)/);
  assert.doesNotMatch(femScript, /study\.fem_demag_solver\(/, "disable_demag study must not emit fem_demag_solver");
  assert.doesNotMatch(femScript, /VARIANT_DEFAULT_SPEC|fullmagvalid_harness/);

  const fkScript = generateVariantScript(translated.study_py, {
    engine: "fullmag",
    discretization: "fem",
    device: "cpu",
    precision: "double",
    fem_demag: "fredkin_koehler",
  });
  assert.match(fkScript, /study\.engine\("fem"\)/);
  assert.match(fkScript, /study\.device\("cpu", precision="double"\)/);
  assert.match(fkScript, /film\.mesh\.configure\(/);
  assert.match(fkScript, /study\.build_domain_mesh\(\)/);
  assert.doesNotMatch(fkScript, /study\.universe\.mesh\(/);
  assert.doesNotMatch(fkScript, /study\.universe\(/);

  // Stage-ordered B_ext + demag enabled + symbolic Box variables regression check
  const sp4Mx3 = [
    "SetGridsize(128, 32, 1)",
    "SetCellsize(3.90625e-9, 3.90625e-9, 3e-9)",
    "Msat = 800e3",
    "Aex = 13e-12",
    "alpha = 0.02",
    "EnableDemag = true",
    "m = uniform(1, 0.25, 0.1)",
    "Relax()",
    "B_ext = vector(-0.0246, 0.0043, 0)",
    "Run(1e-9)",
  ].join("\n");
  const sp4Translated = analyzeMx3Source(sp4Mx3);
  const relaxIdx = sp4Translated.study_py.indexOf("study.stages.add_relax(");
  const bExtIdx = sp4Translated.study_py.indexOf("study.b_ext(-0.0246, 0.0043, 0)");
  const runIdx = sp4Translated.study_py.indexOf("study.stages.add_run(");
  assert.ok(relaxIdx > 0 && bExtIdx > relaxIdx && runIdx > bExtIdx, "B_ext set after Relax() must appear between Relax and Run");
  const sp4Fem = generateVariantScript(sp4Translated.study_py, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: { padding_factor: 3, boundary: "poisson_robin", hmax_nm: 8, hmin_nm: 2, growth_rate: 1.35 },
  });
  assert.match(sp4Fem, /study\.demag\(realization="poisson_robin"\)/);
  assert.match(sp4Fem, /study\.fem_demag_solver\(/);

  const symbolicPy = [
    "import fullmag as fm",
    "LX, LY, LZ = 100e-9, 50e-9, 5e-9",
    'study = fm.study("sym_box")',
    'study.engine("fdm")',
    'study.device("gpu", precision="double")',
    'study.mode("strict")',
    'film = study.geometry(fm.Box(LX, LY, LZ), name="film")',
    "film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))",
    "study.exchange()",
    "study.demag()",
    'study.stages.add_run(1e-9, stage_id="s1")',
  ].join("\n");
  const symFem = generateVariantScript(symbolicPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: { padding_factor: 4, boundary: "poisson_robin", hmax_nm: 6, hmin_nm: 2, growth_rate: 1.3 },
  });
  assert.match(symFem, /size=\(4\.0 \* \(LX\), 4\.0 \* \(LY\), 4\.0 \* \(LZ\)\)/);
  assert.doesNotMatch(symFem, /3\.0 \* L/);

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
        x: i === 0 ? [0, 0.5] : i === 1 ? [0.5, 1.0] : [0, 0.5, 1.0],
        channels: {
          mz: {
            unit: "1",
            values: (i === 0 ? [0.1, 0.6] : i === 1 ? [0.6, 0.998] : [0.1, 0.6, 0.998]),
          },
        },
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
    assert.deepEqual(comparison.x_values, [0, 0.5, 1.0]);
    for (const [i, expectedX, expectedY] of [
      [0, [0, 0.5], [0.1, 0.6]],
      [1, [0.5, 1.0], [0.6, 0.998]],
      [2, [0, 0.5, 1.0], [0.1, 0.6, 0.998]],
    ] as const) {
      const curve = comparison.channels.find((ch) => ch.run_id === completedCpuRuns[i]);
      assert.ok(curve);
      assert.deepEqual(curve.x_values ?? comparison.x_values, expectedX);
      assert.deepEqual(curve.y_values, expectedY);
      assert.deepEqual(curve.delta_values, expectedX.map(() => 0));
      assert.equal(curve.max_abs_error, 0);
    }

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
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
        fdm_precision_policy: "full_double.v1",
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

test("parity.close stays pending until baseline completes, re-evaluates siblings, persists campaign scripts, and resolves draft parity criteria", () => {
  const { store, dir } = createTempStore();
  try {
    const scenario = store.createScenarioDraft({
      scenario_id: "parity-pending-v3-test",
      title: "Parity Pending & Re-evaluation Study",
      goal: "Verify parity.close never reports false-green before baseline completes.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      source_kind: "mx3",
      study_family: "parity_regression",
      evidence_tier: "legacy_compat",
      entrypoint_source: "print('base parity study')\n",
      package_files: {
        "reference.mx3": "SetGridsize(16, 16, 1)\nRun(1e-9)\n",
      },
      steps: [{ step_id: "s1", action: "Run parity study" }],
      assertions: [
        { assertion_id: "solver_ok", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "mz_parity",
          step_id: "s1",
          kind: "parity.close",
          actual: { artifact: "observables.json", field: "mz_final" },
          baseline: { source: "oracle_mumax3", variant_id: "mumax3-oracle", field: "mz_final" },
          atol: 1e-2,
          rtol: 0,
          unit: "1",
        },
      ],
    });

    const commitA = "1111111111111111111111111111111111111111";
    const commitB = "2222222222222222222222222222222222222222";
    const campaignEvents: Array<{ campaign_id: string; status: string }> = [];
    const unsubscribe = store.subscribe((msg) => {
      if (msg.type === "campaign.updated") {
        const c = (msg.payload as { campaign?: { campaign_id: string; status: string } }).campaign;
        if (c) campaignEvents.push({ campaign_id: c.campaign_id, status: c.status });
      }
    });

    const customOverride = "# explicit user override for parity test\nprint('override')\n";
    const campaign = store.createComparisonCampaign(scenario.scenario_id, {
      title: "Parity Out-of-Order Campaign",
      target_commit: commitA,
      include_mumax3_oracle: true,
      sweep_param_name: "cells",
      sweep_points: [{ label: "16", value: 16 }],
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
          override_script: customOverride,
        },
      ],
    });

    // Verify campaign persisted the user override script into the version package storage matching spec.script_path + SHA-256
    const cpuNode = campaign.nodes.find((n) => n.branch_id === "fdm-cpu-fp64");
    assert.ok(cpuNode?.spec?.script_path);
    const persistedFile = store.readVersionPackageFile(
      scenario.latest_version_id,
      cpuNode.spec.script_path,
    );
    assert.ok(persistedFile);
    assert.equal(persistedFile.content, customOverride);
    assert.equal(persistedFile.sha256, cpuNode.spec.effective_script_sha256);

    store.registerWorker({
      worker_id: "w-cpu-parity",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    store.registerWorker({
      worker_id: "w-mumax-parity",
      worker_type: "runner-solver",
      capabilities: ["mumax3", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-mumax3-oracle"],
    });

    // 1. Claim & complete Fullmag CPU candidate BEFORE MuMax3 oracle finishes!
    const cpuAssign = store.claimNextAttempt({
      worker_id: "w-cpu-parity",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(cpuAssign);
    // Live SSE campaign.updated must fire immediately when an attempt is claimed -> running
    assert.ok(
      campaignEvents.some((e) => e.campaign_id === campaign.campaign_id && e.status === "running"),
    );

    store.uploadAttemptArtifact(cpuAssign.attempt_id, {
      worker_id: "w-cpu-parity",
      lease_token: cpuAssign.lease_token,
      lease_generation: cpuAssign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mz_final: 0.995 }), "utf8").toString("base64"),
    });
    const cpuDoneBeforeOracle = store.completeAttempt(cpuAssign.attempt_id, {
      worker_id: "w-cpu-parity",
      lease_token: cpuAssign.lease_token,
      lease_generation: cpuAssign.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      executed_commit_sha: commitA,
      target_execution_id: "fm-cpu-parity-1",
      solver_completed: true,
      solver_duration_ms: 500,
      telemetry: {
        target_execution_id: "fm-cpu-parity-1",
        requested_profile: "fullmag-fdm-cpu-fp64",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.5,
        cpu_avg_pct: 90,
        cpu_peak_pct: 100,
        ram_peak_bytes: 128 * 1024 * 1024,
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
      },
      fidelity_status: "verified",
    });

    // Must NOT be false-green while baseline is still pending!
    assert.equal(cpuDoneBeforeOracle.verdict, "incomplete");
    assert.equal(cpuDoneBeforeOracle.physics_verdict, "incomplete");
    const pendingParityEv = cpuDoneBeforeOracle.attempts[0]!.evidence.find(
      (e) => e.assertion_id === "mz_parity",
    );
    assert.ok(pendingParityEv);
    assert.equal(pendingParityEv.passed, false);
    assert.equal((pendingParityEv.deviation as { reason?: string } | null)?.reason, "BASELINE_PENDING");

    // 2. Now claim & complete the MuMax3 oracle baseline -> sibling CPU run MUST be re-evaluated to passed!
    const oracleAssign = store.claimNextAttempt({
      worker_id: "w-mumax-parity",
      worker_type: "runner-solver",
      capabilities: ["mumax3", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(oracleAssign);
    store.uploadAttemptArtifact(oracleAssign.attempt_id, {
      worker_id: "w-mumax-parity",
      lease_token: oracleAssign.lease_token,
      lease_generation: oracleAssign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mz_final: 0.998 }), "utf8").toString("base64"),
    });
    const oracleDone = store.completeAttempt(oracleAssign.attempt_id, {
      worker_id: "w-mumax-parity",
      lease_token: oracleAssign.lease_token,
      lease_generation: oracleAssign.lease_generation,
      status: "completed",
      resolved_profile: "mumax3-cuda-fp32",
      target_execution_id: "mumax3-parity-1",
      solver_completed: true,
      solver_duration_ms: 300,
      telemetry: {
        target_execution_id: "mumax3-parity-1",
        requested_profile: "mumax3-cuda-fp32",
        resolved_profile: "mumax3-cuda-fp32",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.3,
        cpu_avg_pct: 20,
        cpu_peak_pct: 40,
        ram_peak_bytes: 128 * 1024 * 1024,
        gpu_device_id: "GPU-0",
        gpu_driver_version: "560.0",
        gpu_avg_util_pct: 70,
        gpu_peak_util_pct: 90,
        vram_peak_bytes: 256 * 1024 * 1024,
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
    assert.equal(oracleDone.verdict, "passed");

    const reevaluatedCpu = store.getRun(cpuDoneBeforeOracle.lab_run_id);
    assert.ok(reevaluatedCpu);
    assert.equal(reevaluatedCpu.verdict, "passed");
    assert.equal(reevaluatedCpu.physics_verdict, "passed");
    const resolvedParityEv = reevaluatedCpu.attempts[0]!.evidence.find(
      (e) => e.assertion_id === "mz_parity",
    );
    assert.ok(resolvedParityEv);
    assert.equal(resolvedParityEv.passed, true);
    assert.equal((resolvedParityEv.expected as { value?: number } | null)?.value, 0.998);

    const updatedCampaign = store.getCampaignDetail(campaign.campaign_id);
    assert.ok(updatedCampaign);
    assert.equal(updatedCampaign.status, "completed");
    const aggNode = updatedCampaign.nodes.find((n) => n.kind === "aggregation");
    assert.equal(aggNode?.physics_verdict, "passed");

    // 3. Dry-run criteria evaluation resolves baseline metric for parity.close (not REFERENCE_VALUE_MISSING)
    const dryParity = store.evaluateDraftCriteria(scenario.scenario_id, {
      lab_run_id: reevaluatedCpu.lab_run_id,
      assertions: [
        {
          assertion_id: "mz_parity_tight",
          step_id: "s1",
          kind: "parity.close",
          actual: { artifact: "observables.json", field: "mz_final" },
          baseline: { source: "oracle_mumax3", variant_id: "mumax3-oracle", field: "mz_final" },
          atol: 1e-4, // tighter than |0.995 - 0.998| = 0.003
          rtol: 0,
          unit: "1",
        },
      ],
    });
    assert.equal(dryParity.would_pass, false);
    assert.equal(dryParity.results[0]!.expected, 0.998);
    assert.equal(dryParity.results[0]!.reason, "TOLERANCE_EXCEEDED");

    // 4. Second campaign on commit B reuses cached MuMax3 oracle from Campaign 1 via campaign.run_ids
    const campaign2 = store.createComparisonCampaign(scenario.scenario_id, {
      title: "Parity Cache-Hit Oracle Campaign",
      target_commit: commitB,
      include_mumax3_oracle: true,
      sweep_param_name: "cells",
      sweep_points: [{ label: "16", value: 16 }],
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
        },
      ],
    });
    assert.ok(campaign2.run_ids.includes(oracleDone.lab_run_id));
    const cpu2Assign = store.claimNextAttempt({
      worker_id: "w-cpu-parity",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(cpu2Assign);
    store.uploadAttemptArtifact(cpu2Assign.attempt_id, {
      worker_id: "w-cpu-parity",
      lease_token: cpu2Assign.lease_token,
      lease_generation: cpu2Assign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ mz_final: 0.997 }), "utf8").toString("base64"),
    });
    const cpu2Done = store.completeAttempt(cpu2Assign.attempt_id, {
      worker_id: "w-cpu-parity",
      lease_token: cpu2Assign.lease_token,
      lease_generation: cpu2Assign.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      executed_commit_sha: commitB,
      target_execution_id: "fm-cpu-parity-2",
      solver_completed: true,
      solver_duration_ms: 450,
      telemetry: {
        target_execution_id: "fm-cpu-parity-2",
        requested_profile: "fullmag-fdm-cpu-fp64",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.45,
        cpu_avg_pct: 88,
        cpu_peak_pct: 99,
        ram_peak_bytes: 128 * 1024 * 1024,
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
      },
      fidelity_status: "verified",
    });
    assert.equal(cpu2Done.verdict, "passed");
    assert.equal(cpu2Done.physics_verdict, "passed");
    unsubscribe();
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("Hardening regressions: target_dirty isolation, uncached diverged MuMax3, idempotent campaigns, capabilities:[], no silent fallback, symlink guard & convergence gating", () => {
  const { store, dir } = createTempStore();
  try {
    const scenario = store.createScenarioDraft({
      scenario_id: "hardening-reg-v3",
      title: "Hardening Regression Study",
      goal: "Verify security, cache isolation, capability gating, and no false-green invariants.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      source_kind: "mx3",
      study_family: "hardening",
      evidence_tier: "legacy_compat",
      entrypoint_source: "print('hardening study')\n",
      package_files: {
        "reference.mx3": "SetGridsize(8, 8, 1)\nRun(1e-10)\n",
      },
      steps: [{ step_id: "s1", action: "Run study" }],
      assertions: [
        { assertion_id: "solver_ok", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "err_metric",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "err" },
          reference: { field: "err" },
          expected_value: 0,
          atol: 1e-2,
          rtol: 0,
          unit: "1",
        },
      ],
    });

    // 1. Symlink inside package storage MUST be rejected by readVersionPackageFile & path drive prefix rejected
    const version = store.getVersion(scenario.latest_version_id)!;
    const secretFile = path.join(dir, "outside_secret.txt");
    writeFileSync(secretFile, "TOP_SECRET", "utf8");
    const pkgDir = path.join(dir, "artifacts", "packages", version.package_sha256);
    symlinkSync(secretFile, path.join(pkgDir, "escaped.txt"));
    assert.throws(() => store.readVersionPackageFile(version.version_id, "escaped.txt"));
    assert.throws(() => store.readVersionPackageFile(version.version_id, "C:windows.ini"));

    // 2. Worker with capabilities: [] MUST NOT claim MuMax3 jobs
    const oracleCamp = store.createComparisonCampaign(scenario.scenario_id, {
      title: "Oracle Capability & Cache Gate",
      include_mumax3_oracle: true,
      variants: [],
    });
    assert.equal(oracleCamp.run_ids.length, 1);

    const emptyCapClaim = store.claimNextAttempt({
      worker_id: "w-empty-caps",
      worker_type: "runner-solver",
      capabilities: [],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.equal(emptyCapClaim, null);

    // Worker with explicit mumax3_oracle capability CAN claim MuMax3 jobs
    const mumaxAssign = store.claimNextAttempt({
      worker_id: "w-mumax-cap",
      worker_type: "runner-solver",
      capabilities: ["mumax3_oracle", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(mumaxAssign);

    // 3. Diverged MuMax3 run MUST NOT be cached in oracle_result_cache
    store.uploadAttemptArtifact(mumaxAssign.attempt_id, {
      worker_id: "w-mumax-cap",
      lease_token: mumaxAssign.lease_token,
      lease_generation: mumaxAssign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ err: 1e-5 }), "utf8").toString("base64"),
    });
    const divergedOracle = store.completeAttempt(mumaxAssign.attempt_id, {
      worker_id: "w-mumax-cap",
      lease_token: mumaxAssign.lease_token,
      lease_generation: mumaxAssign.lease_generation,
      status: "completed",
      resolved_profile: "mumax3-cuda-fp32",
      target_execution_id: "mumax3-div-1",
      solver_completed: true,
      solver_duration_ms: 200,
      telemetry: {
        target_execution_id: "mumax3-div-1",
        requested_profile: "mumax3-cuda-fp32",
        resolved_profile: "mumax3-cuda-fp32",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.2,
        cpu_avg_pct: 30,
        cpu_peak_pct: 40,
        ram_peak_bytes: 128 * 1024 * 1024,
        gpu_device_id: "GPU-0",
        gpu_driver_version: "560.0",
        gpu_avg_util_pct: 50,
        gpu_peak_util_pct: 70,
        vram_peak_bytes: 256 * 1024 * 1024,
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
      fidelity_status: "diverged",
      fidelity_checks: [
        {
          check_id: "expect_failed",
          label: "MuMax3 expect check",
          expected: 0,
          observed: 1,
          passed: false,
          severity: "error",
        },
      ],
    });
    assert.equal(divergedOracle.verdict, "failed");
    assert.equal(divergedOracle.physics_verdict, "blocked_by_fidelity");
    const oracleCampAfter = store.getCampaignDetail(oracleCamp.campaign_id)!;
    assert.equal(
      oracleCampAfter.nodes.find((n) => n.kind === "aggregation")?.physics_verdict,
      "blocked_by_fidelity",
    );

    const oracleRetry = store.enqueueRun({
      scenario_id: scenario.scenario_id,
      requested_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        script_path: "reference.mx3",
      },
    });
    assert.equal(oracleRetry.reused, false);
    assert.equal(oracleRetry.dedup_status, "executed");
    store.cancelRun(oracleRetry.run.lab_run_id);

    // 4. target_dirty preserved into campaign & child runs and MUST NOT poison clean validation cache
    const commitDirty = "3333333333333333333333333333333333333333";
    const dirtyCamp = store.createComparisonCampaign(scenario.scenario_id, {
      title: "Dirty Worktree Campaign",
      target_commit: commitDirty,
      target_dirty: true,
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
        },
      ],
    });
    assert.equal(dirtyCamp.target_dirty, true);
    const dirtyChild = store.getRun(dirtyCamp.run_ids[0]!)!;
    assert.equal(dirtyChild.target_dirty, true);
    assert.equal(dirtyChild.validation_key, null);

    const dirtyAssign = store.claimNextAttempt({
      worker_id: "w-cpu-dirty",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(dirtyAssign);
    store.uploadAttemptArtifact(dirtyAssign.attempt_id, {
      worker_id: "w-cpu-dirty",
      lease_token: dirtyAssign.lease_token,
      lease_generation: dirtyAssign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ err: 1e-4 }), "utf8").toString("base64"),
    });
    const dirtyCompleted = store.completeAttempt(dirtyAssign.attempt_id, {
      worker_id: "w-cpu-dirty",
      lease_token: dirtyAssign.lease_token,
      lease_generation: dirtyAssign.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      executed_commit_sha: commitDirty,
      target_execution_id: "dirty-run-1",
      solver_completed: true,
      solver_duration_ms: 150,
      telemetry: {
        target_execution_id: "dirty-run-1",
        requested_profile: "fullmag-fdm-cpu-fp64",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.15,
        cpu_avg_pct: 80,
        cpu_peak_pct: 95,
        ram_peak_bytes: 128 * 1024 * 1024,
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
      },
      fidelity_status: "verified",
    });
    assert.equal(dirtyCompleted.verdict, "passed");
    assert.equal(dirtyCompleted.validation_key, null);

    // Clean campaign on the same commit must NOT cache-hit the dirty run
    const cleanCamp = store.createComparisonCampaign(scenario.scenario_id, {
      title: "Clean Campaign Same Commit",
      target_commit: commitDirty,
      target_dirty: false,
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
        },
      ],
    });
    assert.equal(cleanCamp.target_dirty, false);
    assert.notEqual(cleanCamp.run_ids[0], dirtyCompleted.lab_run_id);

    // Verify cancelRun triggers SSE campaign.updated and transitions campaign to cancelled
    const cancelSse: string[] = [];
    const unsubCancel = store.subscribe((msg) => {
      if (msg.type === "campaign.updated") {
        const c = (msg.payload as { campaign?: { campaign_id: string; status: string } }).campaign;
        if (c?.campaign_id === cleanCamp.campaign_id) cancelSse.push(c.status);
      }
    });
    store.cancelRun(cleanCamp.run_ids[0]!);
    unsubCancel();
    assert.ok(cancelSse.includes("cancelled"));
    assert.equal(store.getCampaignDetail(cleanCamp.campaign_id)?.status, "cancelled");

    // 5. Campaign idempotency_key returns existing campaign WITHOUT duplicate child runs
    const runsBeforeIdem = store.listRuns().length;
    const idemPayload = {
      title: "Idempotent Campaign",
      target_commit: "4444444444444444444444444444444444444444",
      idempotency_key: "idem-camp-key-001",
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: { engine: "fullmag" as const, discretization: "fdm" as const, device: "cpu" as const, precision: "double" as const },
        },
      ],
    };
    const firstIdem = store.createComparisonCampaign(scenario.scenario_id, idemPayload);
    const runsAfterFirst = store.listRuns().length;
    assert.equal(runsAfterFirst, runsBeforeIdem + 1);

    const secondIdem = store.createComparisonCampaign(scenario.scenario_id, idemPayload);
    assert.equal(secondIdem.campaign_id, firstIdem.campaign_id);
    assert.deepEqual(secondIdem.run_ids, firstIdem.run_ids);
    assert.equal(store.listRuns().length, runsAfterFirst);

    assert.throws(() =>
      store.createComparisonCampaign(scenario.scenario_id, {
        ...idemPayload,
        title: "Mutated Payload Same Key",
      }),
    );
    assert.equal(store.listRuns().length, runsAfterFirst);

    // 6. Missing resolved_solver_spec must NEVER pass even when resolved_profile === requested_profile
    const noSpecAssign = store.claimNextAttempt({
      worker_id: "w-cpu-dirty",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(noSpecAssign);
    store.uploadAttemptArtifact(noSpecAssign.attempt_id, {
      worker_id: "w-cpu-dirty",
      lease_token: noSpecAssign.lease_token,
      lease_generation: noSpecAssign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(JSON.stringify({ err: 1e-5 }), "utf8").toString("base64"),
    });
    const noSpecDone = store.completeAttempt(noSpecAssign.attempt_id, {
      worker_id: "w-cpu-dirty",
      lease_token: noSpecAssign.lease_token,
      lease_generation: noSpecAssign.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      executed_commit_sha: "4444444444444444444444444444444444444444",
      target_execution_id: "no-spec-1",
      solver_completed: true,
      solver_duration_ms: 100,
      telemetry: {
        target_execution_id: "no-spec-1",
        requested_profile: "fullmag-fdm-cpu-fp64",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.1,
        cpu_avg_pct: 50,
        cpu_peak_pct: 60,
        ram_peak_bytes: 64 * 1024 * 1024,
        gpu_device_id: null,
        gpu_driver_version: null,
        gpu_avg_util_pct: null,
        gpu_peak_util_pct: null,
        vram_peak_bytes: null,
        gpu_devices: [],
        telemetry_jsonl_path: null,
        telemetry_jsonl_sha256: null,
      },
      resolved_solver_spec: null,
      fidelity_status: "verified",
    });
    assert.notEqual(noSpecDone.verdict, "passed");
    assert.equal(noSpecDone.physics_verdict, "incomplete");
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

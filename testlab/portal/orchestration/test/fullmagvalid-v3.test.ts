import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { DatabaseSync } from "node:sqlite";
import { energyEvidence } from "./energy-ratio-evidence.ts";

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
  assert.ok(translated.diagnostics.some(d => d.construct === "unsupported_expectation" && d.symbol === "dE0/dE1"));
  assert.ok(translated.extracted_expects[0]?.comparison_issue, "undefined differences cannot be compared");
  assert.equal(translated.extracted_expects.length, 1);
  assert.equal(translated.extracted_expects[0]!.tolerance, 1e-6);

  const femScript = generateVariantScript(translated.study_py, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: {
      mode: "manual",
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
  assert.match(femScript, /film\.mesh(?:\.thin_film)?\(/);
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
  assert.match(fkScript, /film\.mesh\(/);
  assert.doesNotMatch(fkScript, /film\.mesh\.thin_film\(/);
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
    fem_airbox: { mode: "manual", padding_factor: 4, boundary: "poisson_robin", hmax_nm: 6, hmin_nm: 2, growth_rate: 1.3 },
  });
  assert.match(symFem, /size=\(4(?:\.0+)?e-7, 2(?:\.0+)?e-7, 2(?:\.0+)?e-7\)/);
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
      x_unit: "s",
      x: [0, 1e-9, 2e-9],
      channels: { mz: { unit: "1", values: [0.125, 0.625, 0.875] } },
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
      const proof = energyEvidence("fullmag-cpu-" + i, sweepErrors[i]!, [40, 20, 10][i]!);
      uploadJson(assign.attempt_id, "w-cpu", assign.lease_token, assign.lease_generation, "observables.json", {
        ...proof.observables,
        mz_final: 0.998 - sweepErrors[i]!,
      });
      const trace = proof.series;
      const mz = [0.125, 0.625, 0.875];
      if (i < 2) {
        trace.x.splice(i + 1, 0, i === 0 ? 0.5e-9 : 1.5e-9);
        trace.channels.e_total.values.splice(i + 1, 0, i === 0 ? -0.5e-18 : 0);
        mz.splice(i + 1, 0, i === 0 ? 0.375 : 0.75);
        const samples = proof.checks.find(c => c.check_id === "stage_" + (i + 1) + "_samples")!.observed as { count: number };
        samples.count++;
      }
      uploadJson(assign.attempt_id, "w-cpu", assign.lease_token, assign.lease_generation, "series.json", {
        ...trace, channels: { ...trace.channels, mz: { unit: "1", values: mz } },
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
          integrator: "rk4",
          fdm_precision_policy: "full_double.v1",
        },
        fidelity_status: "verified",
        fidelity_checks: proof.checks,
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
    assert.deepEqual(comparison.x_values, [0, 1e-9, 2e-9]);
    for (const [i, expectedX, expectedY] of [
      [0, [0, 0.5e-9, 1e-9, 2e-9], [0.125, 0.375, 0.625, 0.875]],
      [1, [0, 1e-9, 1.5e-9, 2e-9], [0.125, 0.625, 0.75, 0.875]],
      [2, [0, 1e-9, 2e-9], [0.125, 0.625, 0.875]],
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
    const cpuSeries = trends.series.filter((s) => s.device === "cpu");
    assert.equal(cpuSeries.length, 3);
    assert.deepEqual(cpuSeries.map((s) => s.sweep_param_numeric).sort((a, b) => a! - b!), [10, 20, 40]);
    assert.ok(cpuSeries.every((s) => s.points.length === 1 && s.points[0]!.run_count === 1));
    assert.ok(cpuSeries.every((s) => s.points[0]!.commit_sha === commitA));
    assert.equal(trends.excluded_attempt_count, 1, "diverged experiment on B must not enter the trend");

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

test("checkout trends and convergence isolate revisions, solver protocols, sweep coordinates and unfaithful attempts", () => {
  const { store, dir } = createTempStore();
  try {
    const criterion = {
      assertion_id: "field", step_id: "s1", kind: "numeric.close",
      actual: { artifact: "observables.json", field: "field" },
      reference: { field: "field" }, expected_value: 2, unit: "mT", atol: 0.01, rtol: 0.02,
    } as const;
    const draft = {
      scenario_id: "study-coordinate-test", title: "Fixed model, varying timestep",
      goal: "Compare the measured field at a fixed time.",
      mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-cpu",
      evidence_tier: "legacy_compat", entrypoint_source: "DT = 1e-14\nprint(DT)\n",
      steps: [{ step_id: "s1", action: "Run solver" }],
      assertions: [{ assertion_id: "done", step_id: "s1", kind: "solver.completed" }, criterion],
    } as const;
    const scenario = store.createScenarioDraft(draft);
    const scenarioId = scenario.scenario_id;
    const commitA = "a".repeat(40);
    const commitB = "b".repeat(40);
    const spec = { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" } as const;
    const campaign = (
      sha: string,
      points: readonly number[],
      options: { version?: string; unit?: string; variant?: string; override?: string; name?: string } = {},
    ) => store.createComparisonCampaign(scenarioId, {
      title: "Field sweep", force_rerun: true, target_commit: sha,
      version_id: options.version ?? scenario.latest_version_id,
      sweep_param_name: options.name ?? "dt", sweep_param_unit: options.unit ?? "fs",
      sweep_points: points.map((value) => ({ value, label: String(value) })),
      variants: [{ variant_id: options.variant ?? "rk", label: "RK", enabled: true, spec,
        override_script: options.override }],
    });
    const finish = (sha: string, value: number, options: { diverged?: boolean; omitTelemetry?: boolean } = {}) => {
      const job = store.claimNextAttempt({
        worker_id: "w-field", worker_type: "runner-solver", capabilities: ["python3", "cpu"],
        environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(job);
      const lease = { worker_id: "w-field", lease_token: job.lease_token, lease_generation: job.lease_generation };
      store.uploadAttemptArtifact(job.attempt_id, {
        ...lease, relative_path: "observables.json", content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ field: { value, unit: "mT" }, raw_mx: 0.12 })).toString("base64"),
      });
      const id = "target-" + job.attempt_id;
      return store.completeAttempt(job.attempt_id, {
        ...lease, status: "completed", resolved_profile: job.requested_profile, target_execution_id: id,
        solver_completed: true, executed_commit_sha: sha, resolved_solver_spec: spec,
        fidelity_status: options.diverged ? "diverged" : "verified", solver_duration_ms: 100,
        telemetry: options.omitTelemetry ? null : {
          requested_profile: job.requested_profile, resolved_profile: job.requested_profile, target_execution_id: id,
          telemetry_profile_version: "telemetry/v1", telemetry_complete: true, missing_required_metrics: [],
          cpu_time_s: 0.1, cpu_avg_pct: 50, cpu_peak_pct: 80, ram_peak_bytes: 4096,
          gpu_device_id: null, gpu_driver_version: null, gpu_avg_util_pct: null, gpu_peak_util_pct: null,
          vram_peak_bytes: null, gpu_devices: [], telemetry_jsonl_path: null, telemetry_jsonl_sha256: null,
        },
      });
    };
    const first = campaign(commitA, [40, 30, 20, 10, 5]);
    assert.equal(finish(commitA, 2.4).verdict, "failed");
    assert.equal(finish(commitA, 99, { diverged: true }).physics_verdict, "blocked_by_fidelity");
    assert.equal(finish(commitA, 2.1).verdict, "failed");
    assert.equal(finish(commitA, 2.025).verdict, "passed");
    const incomplete = finish(commitA, 8, { omitTelemetry: true });
    assert.equal(incomplete.verdict, "failed");
    assert.ok(incomplete.attempts[0]?.result?.verification_reasons.includes("INCOMPLETE_TELEMETRY"));
    const params = { scenarioId, campaignId: first.campaign_id, metricKey: "field" };
    const convergence = store.getStudyConvergence(params);
    assert.equal(convergence.threshold, 0.05);
    assert.equal(convergence.target_order_p, null);
    assert.equal(convergence.unit, "mT");
    assert.equal(convergence.series.length, 1);
    assert.equal(convergence.excluded_attempt_count, 2);
    assert.equal(convergence.series[0]!.finest_passed, null, "the planned finest step lacks telemetry");
    assert.deepEqual(convergence.series[0]!.points.map((p) => p.param_value), [40, 20, 10]);
    assert.deepEqual(convergence.series[0]!.points.map((p) => p.passed), [false, false, true]);
    assert.equal(convergence.series[0]!.observed_order_p, 2);
    assert.deepEqual(store.getStudyConvergence({ ...params, metricKey: "raw_mx" }).series, [],
      "an unreferenced magnetization is not an error measurement");

    for (const [sha, options] of [
      [commitA, {}], [commitB, {}], [commitB, { unit: "ps" }], [commitB, { variant: "other" }],
      [commitB, { override: "print('different definition')\n" }], [commitB, { name: "dt_initial" }],
    ] as const) {
      campaign(sha, [10], options);
      finish(sha, 2.025);
    }
    const { version: revised } = store.createScenarioVersion(scenarioId, {
      ...draft, assertions: [draft.assertions[0], { ...criterion, atol: 0.1 }],
    });
    assert.notEqual(revised.version_id, scenario.latest_version_id);
    const second = campaign(commitB, [10], { version: revised.version_id });
    assert.equal(second.version_id, revised.version_id);
    const previous = store.listScenarioCampaigns(scenarioId, 1, scenario.latest_version_id);
    assert.equal(previous.length, 1);
    assert.equal(previous[0]?.version_id, scenario.latest_version_id);
    finish(commitB, 2.025);
    const history = store.getStudyCheckoutTrends({ scenarioId, metricKey: "field" });
    assert.equal(history.excluded_attempt_count, 2);
    assert.equal(history.series.length, 8);
    assert.equal(new Set(history.series.map((s) => s.series_key)).size, 8);
    const matched = history.series.filter((s) => s.points.length === 2);
    assert.equal(matched.length, 1);
    const repeated = matched[0]!;
    assert.equal(repeated.version_id, scenario.latest_version_id);
    assert.equal(repeated.variant_id, "rk");
    assert.equal(repeated.sweep_param_name, "dt");
    assert.equal(repeated.sweep_param_numeric, 10);
    assert.equal(repeated.sweep_param_unit, "fs");
    assert.equal(repeated.threshold, 0.05);
    assert.deepEqual(repeated.points.map((p) => p.run_count), [2, 1]);
    assert.deepEqual(repeated.points.map((p) => p.median_value), [2.025, 2.025]);
    assert.equal(history.threshold, null);
    assert.equal(history.series.find((s) => s.version_id === revised.version_id)?.threshold, 0.14);
    assert.equal(store.getStudyConvergence(params).threshold, 0.05);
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

test("PR #713 regressions: NX geometry parity (MuMax3 vs Fullmag), FEM mesh geometry/refinement, demag(enabled=False), multiline solver(), and per-stage B_ext", () => {
  // 1. NX sweep MUST preserve identical physical magnet length across MuMax3, Fullmag FDM, and Fullmag FEM
  const mx3Rod = [
    "SetGridsize(32, 1, 1)",
    "SetCellsize(1e-9, 4e-9, 4e-9)",
    "Msat = 800e3",
    "Aex = 13e-12",
    "EnableDemag = false",
    "m = uniform(1, 0, 0.1)",
    "alpha = 0.5",
    "Run(1e-12)",
  ].join("\n");
  const translatedRod = analyzeMx3Source(mx3Rod);
  const sweepSpecBase = {
    sweep_param_name: "nx",
    sweep_param_value: "16",
    sweep_param_numeric: 16,
    sweep_param_unit: "cells",
  };
  const mx3At16 = generateVariantScript(
    translatedRod.study_py,
    {
      engine: "mumax3",
      discretization: "fdm",
      device: "gpu",
      precision: "single",
      ...sweepSpecBase,
    },
    mx3Rod,
  );
  // Original Lx = 32 * 1 nm = 32 nm. At nx = 16, MuMax3 MUST scale cell_x to 2 nm (16 * 2 nm = 32 nm)!
  assert.match(mx3At16, /SetGridsize\(16,\s*1,\s*1\)/);
  assert.match(mx3At16, /SetCellsize\(2e-9,\s*4e-9,\s*4e-9\)/);

  const fdmAt16 = generateVariantScript(translatedRod.study_py, {
    engine: "fullmag",
    discretization: "fdm",
    device: "cpu",
    precision: "double",
    ...sweepSpecBase,
  });
  // Fullmag keeps fm.Box(3.2e-8, 4e-9, 4e-9) and sets cell_x = 2e-9 (same 32 nm magnet!)
  assert.match(fdmAt16, /fm\.Box\(3\.2e-8,\s*4e-9,\s*4e-9\)/);
  assert.match(fdmAt16, /study\.cell\(2e-9,\s*4e-9,\s*4e-9\)/);

  // 2. FEM on non-thin-film rod (64 x 4 x 4 nm) MUST emit rod.mesh(...) (NOT thin_film!) and refine with NX
  const regionalPy = [
    "import fullmag as fm",
    "L = 64.0e-9",
    "W = 4.0e-9",
    "NX = 16",
    "DX = L / NX",
    'study = fm.study("regional_exchange_spatial_convergence")',
    'study.engine("fdm")',
    'study.device("auto", precision="double")',
    'study.mode("strict")',
    "study.cell(DX, W, W)",
    'rod = study.geometry(fm.Box(L, W, W), name="rod")',
    "rod.Ms = 800.0e3",
    "rod.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))",
    'right_half = rod.add_region("right_half", fm.Box(L / 2.0, W, W).translate((L / 4.0, 0.0, 0.0)))',
    "right_half.material.Ms = 1_600.0e3",
    "study.exchange()",
    "study.disable_demag()",
    'study.solver(gamma=2.211e5, integrator="rk4", fix_dt=10.0e-15)',
    'study.stages.add_run(1.0e-12, stage_id="exchange_decay")',
  ].join("\n");

  const femRod8 = generateVariantScript(regionalPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: { padding_factor: 3, boundary: "poisson_robin", hmax_nm: 4, hmin_nm: 1.5, growth_rate: 1.3 },
    sweep_param_name: "nx",
    sweep_param_value: "8",
    sweep_param_numeric: 8,
  });
  const femRod32 = generateVariantScript(regionalPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: { padding_factor: 3, boundary: "poisson_robin", hmax_nm: 4, hmin_nm: 1.5, growth_rate: 1.3 },
    sweep_param_name: "nx",
    sweep_param_value: "32",
    sweep_param_numeric: 32,
  });
  assert.doesNotMatch(femRod8, /rod\.mesh\.thin_film\(/);
  assert.match(femRod8, /rod\.mesh\(/);
  assert.match(femRod8, /maximum_element_size=8e-9/);
  assert.doesNotMatch(femRod32, /rod\.mesh\.thin_film\(/);
  assert.match(femRod32, /rod\.mesh\(/);
  assert.match(femRod32, /maximum_element_size=2e-9/);
  assert.match(femRod32, /minimum_element_size=1e-9/);
  assert.doesNotMatch(femRod32, /3\.0 \* L/);
  assert.doesNotMatch(femRod32, /study\.fem_demag_solver\(/);

  // 3. Explicit study.demag(enabled=False) MUST be preserved (never overwritten to enabled!)
  //    AND multiline study.solver(...) MUST preserve gamma, dt_max, max_err when updating integrator
  const customEditedPy = [
    "import fullmag as fm",
    "GAMMA_FULLMAG = 2.211e5",
    'study = fm.study("edited_custom")',
    'study.engine("fdm")',
    'study.device("auto", precision="double")',
    'study.mode("strict")',
    'film = study.geometry(fm.Box(128.0e-9, 128.0e-9, 4.0e-9), name="film")',
    "film.Ms = 800.0e3",
    "film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))",
    "study.exchange()",
    "study.demag(enabled=False)",
    "study.solver(",
    "    gamma=GAMMA_FULLMAG,",
    "    dt_max=1.0e-12,",
    "    max_err=1.0e-6,",
    ")",
    'study.stages.add_run(1.0e-9, stage_id="run_1")',
  ].join("\n");

  const editedFem = generateVariantScript(customEditedPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    integrator: "rk4",
    fem_demag: "poisson_robin",
    fem_airbox: { padding_factor: 3, boundary: "poisson_robin", hmax_nm: 6, hmin_nm: 2, growth_rate: 1.3 },
  });
  assert.match(editedFem, /study\.demag\(enabled=False\)/);
  assert.doesNotMatch(editedFem, /study\.demag\(realization=/);
  assert.doesNotMatch(editedFem, /study\.fem_demag_solver\(/);
  assert.match(editedFem, /gamma=GAMMA_FULLMAG/);
  assert.match(editedFem, /dt_max=1\.0e-12/);
  assert.match(editedFem, /max_err=1\.0e-6/);
  assert.match(editedFem, /integrator="rk4"/);

  const editedFdm = generateVariantScript(customEditedPy, {
    engine: "fullmag",
    discretization: "fdm",
    device: "cpu",
    precision: "double",
    integrator: "rk4",
  });
  assert.match(editedFdm, /study\.demag\(enabled=False\)/);
  assert.match(editedFdm, /gamma=GAMMA_FULLMAG/);
  assert.match(editedFdm, /dt_max=1\.0e-12/);

  // 4. Multi-stage .mx3 B_ext timing MUST be preserved per stage (not hoisted before Stage 1!)
  const sp4Mx3 = [
    "SetGridsize(128, 32, 1)",
    "SetCellsize(3.90625e-9, 3.90625e-9, 3e-9)",
    "Msat = 800e3",
    "Aex = 13e-12",
    "alpha = 0.02",
    "m = uniform(1, 0.1, 0)",
    "B_ext = vector(0, 0, 0)",
    "Relax()",
    "B_ext = vector(-24.6e-3, 4.3e-3, 0)",
    "Run(1e-9)",
  ].join("\n");
  const translatedSp4 = analyzeMx3Source(sp4Mx3);
  assert.equal(translatedSp4.stages_detected, 2);
  assert.ok(translatedSp4.diagnostics.some((d) => d.symbol === "B_ext"));
  const relaxIdx = translatedSp4.study_py.indexOf("study.stages.add_relax(");
  const bExtIdx = translatedSp4.study_py.indexOf("study.b_ext(-0.0246, 0.0043, 0)");
  const runIdx = translatedSp4.study_py.indexOf("study.stages.add_run(");
  assert.ok(relaxIdx > 0 && bExtIdx > relaxIdx && runIdx > bExtIdx, translatedSp4.study_py);
});

test("GPU leases follow physical UUIDs across worker names and serialize unpinned workers", () => {
  const { dir, store } = createTempStore();
  try {
    const scenario = store.createScenarioDraft({
      scenario_id: "physical-card-lease",
      title: "Physical GPU leases",
      goal: "Keep one owner for each physical GPU",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-gpu",
      evidence_tier: "legacy_compat",
      entrypoint_source: "# study\\n",
      steps: [{ step_id: "s1", action: "Run" }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        { assertion_id: "a2", step_id: "s1", kind: "numeric.close",
          actual: { artifact: "observables.json", field: "mz" }, reference: { field: "mz" },
          expected_value: 1, atol: 0.01, rtol: 0, unit: "1" },
      ],
    });
    const descriptor = (uuid: string) => ({ uuid, model: "NVIDIA GPU", index: 0 });
    const card = "GPU-aaaa-1111";
    store.upsertRunnerNode({
      node_id: "container-1", hostname: "container-1",
      gpu_available: true, gpu_devices: [descriptor(card)],
    });
    for (let i = 0; i < 4; i++) {
      store.enqueueRun({
        scenario_id: scenario.scenario_id,
        environment_id: "env-fullmag-solver-gpu",
        requested_profile: "fullmag-solver-gpu",
        requested_solver_spec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
        force_rerun: true,
      });
    }
    const claim = (worker: string, node: string, uuid?: string) =>
      store.claimNextAttempt({
        worker_id: worker, node_id: node, worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver-gpu"], supported_modes: ["solver_headless"],
        capabilities: ["gpu"], ...(uuid ? { gpu_devices: [descriptor(uuid)] } : {}),
      });
    const legacy = claim("old", "container-1");
    assert.ok(legacy);
    assert.match(legacy.allocated_gpu!.uuid, /^node:/);
    assert.equal(claim("modern", "container-2", card), null);
    store.completeAttempt(legacy.attempt_id, {
      worker_id: "old", lease_token: legacy.lease_token, lease_generation: legacy.lease_generation,
      status: "completed", solver_exit_code: 0, solver_completed: true, target_confirmed_stopped: true,
    });
    assert.equal(claim("modern", "container-2", card)?.allocated_gpu?.uuid, card);
    assert.equal(claim("alias", "container-3", card.toUpperCase()), null);
    assert.equal(claim("old", "container-1"), null);
    assert.equal(claim("other", "container-1", "GPU-bbbb-2222")?.allocated_gpu?.uuid, "GPU-bbbb-2222");
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("PR #713 multi-GPU per-UUID scheduling acceptance: 2-GPU concurrency across FDM/FEM/MuMax3, 1-GPU cross-env serialization, hidden-GPU exclusion, mismatch fail-closed, and GPU-filtered checkout trends", () => {
  const { dir, store } = createTempStore();
  try {
    const commitShaA = "1111111111111111111111111111111111111111";
    const commitShaB = "2222222222222222222222222222222222222222";

    const scenario = store.createScenarioDraft({
      scenario_id: "multi-gpu-acceptance-study",
      title: "Multi-GPU Acceptance Study",
      goal: "Verify per-GPU UUID scheduling across FDM GPU, FEM GPU, and MuMax3.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-gpu",
      evidence_tier: "legacy_compat",
      entrypoint_source: "# study\n",
      package_files: { "reference.mx3": "SetGridsize(16,16,1)\nRun(1e-9)\n" },
      steps: [{ step_id: "s1", action: "Run" }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "mz_final" },
          reference: { field: "mz_final" },
          expected_value: 0.99,
          atol: 0.05,
          rtol: 0,
          unit: "1",
        },
      ],
    });

    // 1. Register a 2-GPU host with TWO identical RTX 4090 models distinguished by UUID.
    const gpu0 = { uuid: "GPU-aaaa-1111", model: "NVIDIA GeForce RTX 4090", index: 0, vram_total_mb: 24564 };
    const gpu1 = { uuid: "GPU-bbbb-2222", model: "NVIDIA GeForce RTX 4090", index: 1, vram_total_mb: 24564 };
    const dualNode = store.upsertRunnerNode({
      node_id: "node-dual-4090",
      hostname: "ws-dual-4090",
      display_name: "Dual RTX 4090 Workstation",
      gpu_available: true,
      gpu_devices: [gpu0, gpu1],
      capabilities: ["gpu", "nvidia-telemetry", "mumax3"],
    });
    assert.equal(dualNode.gpu_devices?.length, 2);
    assert.equal(dualNode.gpu_label, "2× NVIDIA GeForce RTX 4090");

    store.registerWorker({
      worker_id: "w-dual-gpu",
      worker_type: "runner-solver",
      node_id: "node-dual-4090",
      capabilities: ["python3", "cpu", "gpu", "mumax3", "nvidia-telemetry", "docker-isolated"],
      environment_ids: ["env-fullmag-solver-gpu", "env-mumax3-oracle"],
      gpu_devices: [gpu0, gpu1],
    });

    // Enqueue 3 independent GPU runs: FDM GPU, FEM GPU, MuMax3.
    const { run: runFdm } = store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      requested_node_id: "node-dual-4090",
      requested_commit_sha: commitShaA,
      target_commit: commitShaA,
      requested_ref: "master",
      force_rerun: true,
      requested_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "gpu",
        precision: "double",
      },
    });
    const { run: runFem } = store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      requested_node_id: "node-dual-4090",
      requested_commit_sha: commitShaA,
      target_commit: commitShaA,
      requested_ref: "master",
      force_rerun: true,
      requested_solver_spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
      },
    });
    const { run: runMumax } = store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-mumax3-oracle",
      requested_profile: "mumax3-cuda-fp32",
      requested_node_id: "node-dual-4090",
      requested_commit_sha: commitShaA,
      target_commit: commitShaA,
      requested_ref: "master",
      force_rerun: true,
      requested_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        oracle_cache_policy: "force_rerun",
      },
    });

    const claimDual = () =>
      store.claimNextAttempt({
        worker_id: "w-dual-gpu",
        worker_type: "runner-solver",
        node_id: "node-dual-4090",
        supported_modes: ["solver_headless"],
        capabilities: ["python3", "cpu", "gpu", "mumax3", "nvidia-telemetry", "docker-isolated"],
        environment_ids: ["env-fullmag-solver-gpu", "env-mumax3-oracle"],
        gpu_devices: [gpu0, gpu1],
      });

    // Two start concurrently on distinct GPU UUIDs!
    const a1 = claimDual();
    const a2 = claimDual();
    assert.ok(a1 && a2, "2-GPU host must allow 2 concurrent GPU claims");
    assert.equal(a1.allocated_node_id, "node-dual-4090");
    assert.equal(a2.allocated_node_id, "node-dual-4090");
    assert.equal(a1.allocated_gpu?.uuid, "GPU-aaaa-1111");
    assert.equal(a2.allocated_gpu?.uuid, "GPU-bbbb-2222");
    assert.notEqual(a1.allocated_gpu?.uuid, a2.allocated_gpu?.uuid);

    // Third MUST wait while both GPUs are held!
    const a3WhileBusy = claimDual();
    assert.equal(a3WhileBusy, null);
    const queuedThird = store.getRun(runMumax.lab_run_id);
    assert.match(queuedThird?.attempts[0]?.wait_reason ?? "", /node-dual-4090/);

    const completeRun = (
      assignment: NonNullable<typeof a1>,
      opts: {
        gpuUuid: string;
        vramBytes: number;
        mzVal: number;
        commitSha: string;
        spec: { engine: "fullmag" | "mumax3"; discretization: "fdm" | "fem"; precision: "single" | "double" };
      },
    ) => {
      store.uploadAttemptArtifact(assignment.attempt_id, {
        worker_id: "w-dual-gpu",
        lease_token: assignment.lease_token,
        lease_generation: assignment.lease_generation,
        relative_path: "observables.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ mz_final: opts.mzVal })).toString("base64"),
      });
      return store.completeAttempt(assignment.attempt_id, {
        worker_id: "w-dual-gpu",
        lease_token: assignment.lease_token,
        lease_generation: assignment.lease_generation,
        status: "completed",
        resolved_profile: assignment.requested_profile,
        solver_completed: true,
        solver_exit_code: 0,
        target_confirmed_stopped: true,
        target_execution_id: `native_${assignment.attempt_id}`,
        executed_commit_sha: opts.commitSha,
        execution_node_id: "node-dual-4090",
        confirmed_gpu_uuid: opts.gpuUuid,
        confirmed_gpu_model: "NVIDIA GeForce RTX 4090",
        fidelity_checks: opts.spec.engine === "mumax3" ? [{
          check_id: "mumax3_compute_gpu", label: "MuMax3 CUDA process GPU UUID",
          expected: assignment.allocated_gpu?.uuid, observed: opts.gpuUuid, passed: true, severity: "warning",
        }] : [],
        resolved_lane: opts.spec.discretization === "fem" ? "fem_gpu" : "fdm_gpu",
        resolved_solver_spec: {
          engine: opts.spec.engine,
          discretization: opts.spec.discretization,
          device: "gpu",
          precision: opts.spec.precision,
          host_node_id: "node-dual-4090",
          gpu_uuid: opts.gpuUuid,
          gpu_model: "NVIDIA GeForce RTX 4090",
          gpu_name: "NVIDIA GeForce RTX 4090",
        },
        solver_duration_ms: 150,
        telemetry: {
          target_execution_id: `native_${assignment.attempt_id}`,
          requested_profile: assignment.requested_profile,
          resolved_profile: assignment.requested_profile,
          telemetry_profile_version: "telemetry/v1-gpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.2,
          cpu_avg_pct: 40,
          cpu_peak_pct: 60,
          ram_peak_bytes: 256 * 1024 * 1024,
          gpu_device_id: opts.gpuUuid,
          gpu_driver_version: "560.35",
          gpu_avg_util_pct: 75,
          gpu_peak_util_pct: 90,
          vram_peak_bytes: opts.vramBytes,
          gpu_devices: [
            {
              device_id: opts.gpuUuid,
              model: "NVIDIA GeForce RTX 4090",
              driver_version: "560.35",
              gpu_avg_util_pct: 75,
              gpu_peak_util_pct: 90,
              vram_peak_bytes: opts.vramBytes,
            },
          ],
          telemetry_jsonl_path: "telemetry.jsonl",
          telemetry_jsonl_sha256: "a".repeat(64),
        },
      });
    };

    // Release GPU 0 (#1 completes) while GPU 1 (#2) is still running.
    completeRun(a1, {
      gpuUuid: "GPU-aaaa-1111",
      vramBytes: 1_000_000_000,
      mzVal: 0.991,
      commitSha: commitShaA,
      spec: { engine: "fullmag", discretization: "fdm", precision: "double" },
    });
    assert.equal(
      store.listWorkers().find((w) => w.worker_id === "w-dual-gpu")?.status,
      "busy",
      "Worker must stay busy while second GPU reservation is still active",
    );

    // Third run (MuMax3) now immediately claims the freed GPU-aaaa-1111!
    const a3 = claimDual();
    assert.ok(a3, "3rd GPU test must start after confirmed release of GPU-aaaa-1111");
    assert.equal(a3.lab_run_id, runMumax.lab_run_id);
    assert.equal(a3.allocated_gpu?.uuid, "GPU-aaaa-1111");

    completeRun(a2, {
      gpuUuid: "GPU-bbbb-2222",
      vramBytes: 2_500_000_000,
      mzVal: 0.992,
      commitSha: commitShaA,
      spec: { engine: "fullmag", discretization: "fem", precision: "double" },
    });
    completeRun(a3, {
      gpuUuid: "GPU-aaaa-1111",
      vramBytes: 700_000_000,
      mzVal: 0.99,
      commitSha: commitShaA,
      spec: { engine: "mumax3", discretization: "fdm", precision: "single" },
    });
    assert.equal(store.listWorkers().find((w) => w.worker_id === "w-dual-gpu")?.status, "online");

    // Verify Results & Trends provenance (host, GPU model, GPU UUID, checkout SHA) + GPU UUID filter.
    const comparison = store.compareStudyResults({
      scenarioId: scenario.scenario_id,
      runIds: [runFdm.lab_run_id, runFem.lab_run_id, runMumax.lab_run_id],
      metricKey: "mz_final",
    });
    assert.equal(comparison.channels.length, 3);
    for (const ch of comparison.channels) {
      assert.equal(ch.host_node_id, "node-dual-4090");
      assert.equal(ch.gpu_model, "NVIDIA GeForce RTX 4090");
      assert.ok(ch.gpu_uuid === "GPU-aaaa-1111" || ch.gpu_uuid === "GPU-bbbb-2222");
      assert.equal(ch.commit_sha, commitShaA);
    }

    const allTrends = store.getStudyCheckoutTrends({
      scenarioId: scenario.scenario_id,
      metricKey: "mz_final",
    });
    assert.equal(allTrends.available_gpus?.length, 2);
    const gpu1OnlyTrends = store.getStudyCheckoutTrends({
      scenarioId: scenario.scenario_id,
      metricKey: "mz_final",
      gpuUuid: "GPU-bbbb-2222",
    });
    assert.equal(gpu1OnlyTrends.selected_gpu_uuid, "GPU-bbbb-2222");
    assert.equal(gpu1OnlyTrends.series.length, 1);
    assert.equal(gpu1OnlyTrends.series[0]!.points[0]!.median_vram_bytes, 2_500_000_000);
    assert.deepEqual(gpu1OnlyTrends.series[0]!.points[0]!.gpu_uuids, ["GPU-bbbb-2222"]);
    assert.equal(gpu1OnlyTrends.series[0]!.points[0]!.runs[0]!.host_node_id, "node-dual-4090");

    // 2. 1-GPU Host Acceptance: FDM GPU, FEM GPU, and MuMax3 MUST execute strictly serially even across distinct environments & workers!
    const soloGpu = { uuid: "GPU-solo-0001", model: "NVIDIA GeForce RTX 4090", index: 0, vram_total_mb: 24564 };
    store.upsertRunnerNode({
      node_id: "node-solo-4090",
      hostname: "ws-solo-4090",
      gpu_available: true,
      gpu_devices: [soloGpu],
    });
    store.registerWorker({
      worker_id: "w-solo-fullmag",
      worker_type: "runner-solver",
      node_id: "node-solo-4090",
      capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-fullmag-solver-gpu"],
      gpu_devices: [soloGpu],
    });
    store.registerWorker({
      worker_id: "w-solo-mumax",
      worker_type: "runner-solver",
      node_id: "node-solo-4090",
      capabilities: ["mumax3", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-mumax3-oracle"],
      gpu_devices: [soloGpu],
    });

    store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      requested_node_id: "node-solo-4090",
      target_commit: commitShaB,
      force_rerun: true,
      requested_solver_spec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
    });
    store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      requested_node_id: "node-solo-4090",
      target_commit: commitShaB,
      force_rerun: true,
      requested_solver_spec: { engine: "fullmag", discretization: "fem", device: "gpu", precision: "double" },
    });
    store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-mumax3-oracle",
      requested_profile: "mumax3-cuda-fp32",
      requested_node_id: "node-solo-4090",
      target_commit: commitShaB,
      force_rerun: true,
      requested_solver_spec: { engine: "mumax3", discretization: "fdm", device: "gpu", precision: "single", oracle_cache_policy: "force_rerun" },
    });

    const soloClaimFm = () =>
      store.claimNextAttempt({
        worker_id: "w-solo-fullmag",
        worker_type: "runner-solver",
        node_id: "node-solo-4090",
        supported_modes: ["solver_headless"],
        capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry"],
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [soloGpu],
      });
    const soloClaimMx = () =>
      store.claimNextAttempt({
        worker_id: "w-solo-mumax",
        worker_type: "runner-solver",
        node_id: "node-solo-4090",
        supported_modes: ["solver_headless"],
        capabilities: ["mumax3", "gpu", "nvidia-telemetry"],
        environment_ids: ["env-mumax3-oracle"],
        gpu_devices: [soloGpu],
      });

    const s1 = soloClaimFm();
    assert.ok(s1);
    assert.equal(s1.allocated_gpu?.uuid, "GPU-solo-0001");
    // Both second Fullmag worker claim AND MuMax3 worker claim on the SAME 1-GPU host must be blocked!
    assert.equal(soloClaimFm(), null);
    assert.equal(soloClaimMx(), null);

    // Migration 011 adds these nullable columns without backfilling pre-existing rows.
    const legacy = new DatabaseSync(path.join(dir, "testlab.sqlite"));
    try {
      legacy.prepare(
        "UPDATE resource_reservations SET node_id = NULL, gpu_uuid = NULL, gpu_model = NULL WHERE attempt_id = ?",
      ).run(s1.attempt_id);
      assert.equal(soloClaimMx(), null, "an active legacy reservation must block a GPU claim across environments");
      const setStatus = legacy.prepare("UPDATE resource_reservations SET status = ? WHERE attempt_id = ?");
      setStatus.run("held_reconciling", s1.attempt_id);
      assert.equal(soloClaimMx(), null, "an unreconciled legacy reservation must still block the claim");
      setStatus.run("active", s1.attempt_id);
    } finally {
      legacy.close();
    }

    // Release s1 -> MuMax3 can now run on GPU-solo-0001, blocking Fullmag FEM until MuMax3 completes.
    store.completeAttempt(s1.attempt_id, {
      worker_id: "w-solo-fullmag",
      lease_token: s1.lease_token,
      lease_generation: s1.lease_generation,
      status: "completed",
      solver_completed: true,
      solver_exit_code: 0,
      target_confirmed_stopped: true,
      confirmed_gpu_uuid: "GPU-solo-0001",
      confirmed_gpu_model: "NVIDIA GeForce RTX 4090",
    });
    const s2 = soloClaimMx();
    assert.ok(s2);
    assert.equal(s2.allocated_gpu?.uuid, "GPU-solo-0001");
    assert.equal(soloClaimFm(), null);
    store.completeAttempt(s2.attempt_id, {
      worker_id: "w-solo-mumax",
      lease_token: s2.lease_token,
      lease_generation: s2.lease_generation,
      status: "completed",
      solver_completed: true,
      solver_exit_code: 0,
      target_confirmed_stopped: true,
      confirmed_gpu_uuid: "GPU-solo-0001",
      confirmed_gpu_model: "NVIDIA GeForce RTX 4090",
    });
    const s3 = soloClaimFm();
    assert.ok(s3);
    assert.equal(s3.allocated_gpu?.uuid, "GPU-solo-0001");

    // 3. Container-hidden GPU exclusion & fail-closed GPU UUID mismatch check.
    store.registerWorker({
      worker_id: "w-container-hidden-all",
      worker_type: "runner-solver",
      node_id: "node-dual-4090",
      capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-fullmag-solver-gpu"],
      gpu_devices: [],
    });
    store.registerWorker({
      worker_id: "w-container-gpu1-only",
      worker_type: "runner-solver",
      node_id: "node-dual-4090",
      capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-fullmag-solver-gpu"],
      gpu_devices: [gpu1],
    });
    store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      requested_node_id: "node-dual-4090",
      force_rerun: true,
      requested_solver_spec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
    });
    store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-fullmag-solver-gpu",
      requested_profile: "fullmag-solver-gpu",
      requested_node_id: "node-dual-4090",
      force_rerun: true,
      requested_solver_spec: { engine: "fullmag", discretization: "fem", device: "gpu", precision: "double" },
    });

    // Container with 0 visible GPUs must NEVER claim GPU runs even though host has 2 idle GPUs.
    assert.equal(
      store.claimNextAttempt({
        worker_id: "w-container-hidden-all",
        worker_type: "runner-solver",
        node_id: "node-dual-4090",
        supported_modes: ["solver_headless"],
        capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry"],
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [],
      }),
      null,
    );

    // Container seeing only GPU-bbbb-2222 gets GPU-bbbb-2222 and CANNOT touch hidden GPU-aaaa-1111.
    const c1 = store.claimNextAttempt({
      worker_id: "w-container-gpu1-only",
      worker_type: "runner-solver",
      node_id: "node-dual-4090",
      supported_modes: ["solver_headless"],
      capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry"],
      environment_ids: ["env-fullmag-solver-gpu"],
      gpu_devices: [gpu1],
    });
    assert.ok(c1);
    assert.equal(c1.allocated_gpu?.uuid, "GPU-bbbb-2222");
    assert.equal(
      store.claimNextAttempt({
        worker_id: "w-container-gpu1-only",
        worker_type: "runner-solver",
        node_id: "node-dual-4090",
        supported_modes: ["solver_headless"],
        capabilities: ["python3", "cpu", "gpu", "nvidia-telemetry"],
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [gpu1],
      }),
      null,
    );

    // Completing c1 with a DIFFERENT confirmed_gpu_uuid must fail closed with GPU_UUID_MISMATCH!
    const mismatchedRun = store.completeAttempt(c1.attempt_id, {
      worker_id: "w-container-gpu1-only",
      lease_token: c1.lease_token,
      lease_generation: c1.lease_generation,
      status: "completed",
      solver_completed: true,
      solver_exit_code: 0,
      target_confirmed_stopped: true,
      confirmed_gpu_uuid: "GPU-aaaa-1111",
      confirmed_gpu_model: "NVIDIA GeForce RTX 4090",
    });
    assert.equal(mismatchedRun.verdict, "infra_error");
    assert.ok(
      mismatchedRun.attempts[0]?.result?.verification_reasons.some((r) =>
        r.includes("GPU_UUID_MISMATCH"),
      ),
    );

    const next = store.claimNextAttempt({
      worker_id: "w-container-gpu1-only", worker_type: "runner-solver",
      node_id: "node-dual-4090", gpu_devices: [gpu1],
    });
    assert.ok(next);
    const contradictory = store.completeAttempt(next.attempt_id, {
      worker_id: "w-container-gpu1-only", lease_token: next.lease_token,
      lease_generation: next.lease_generation, status: "completed", solver_completed: true,
      solver_exit_code: 0, target_confirmed_stopped: true, confirmed_gpu_uuid: gpu1.uuid,
      resolved_solver_spec: { engine: "fullmag", discretization: "fem", device: "gpu",
        precision: "double", gpu_uuid: gpu0.uuid },
    });
    assert.equal(contradictory.verdict, "infra_error");
    assert.equal(contradictory.confirmed_gpu_uuid, null);
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("analyzeMx3Source extracts scalar expect(), vector expectv(), resolves scalar/vector variables, and maps canonical Fullmag observables", () => {
  // 1. Multi-stage rk4.mx3 style with expectv(), block comments, and FixDt=0 adaptive reset
  const rk4Mx3 = `/*
  Test rk4 solver with fixed and adaptive timestep
  expect("commented_out", m.average()[0], 999, 1e-9)
*/
setgridsize(128, 32, 1)
setcellsize(500e-9/128, 125e-9/32, 3e-9)
Msat = 800e3
Aex = 13e-12
m = uniform(1, .1, 0)
alpha = 3
run(1e-9)
FixDt = 1e-14
alpha = 0.02
B_ext = vector(-24.6E-3, 4.3E-3, 0)
run(0.1e-9)
expectv("m", m.average(), vector(0.59293, 0.63278, -0.08152), 1e-3)
FixDt = 0
run(0.4e-9)
expectv("m", m.average(), vector(-0.8740, -0.2713, 0.01795), 1e-3)
`;
  const rk4Res = analyzeMx3Source(rk4Mx3);
  assert.deepEqual(rk4Res.detected_grid, [128, 32, 1]);
  assert.equal(rk4Res.stages_detected, 3);
  // Commented-out expect inside /* ... */ MUST NOT be extracted!
  assert.equal(rk4Res.extracted_expects.length, 6);
  assert.deepEqual(
    rk4Res.extracted_expects.map((e) => ({
      label: e.label,
      kind: e.kind,
      component: e.component,
      observable_key: e.observable_key,
      expected_value: e.expected_value,
      tolerance: e.tolerance,
      unit: e.unit,
    })),
    [
      { label: "m[0]", kind: "vector_component", component: "x", observable_key: "mx_final", expected_value: 0.59293, tolerance: 1e-3, unit: "1" },
      { label: "m[1]", kind: "vector_component", component: "y", observable_key: "my_final", expected_value: 0.63278, tolerance: 1e-3, unit: "1" },
      { label: "m[2]", kind: "vector_component", component: "z", observable_key: "mz_final", expected_value: -0.08152, tolerance: 1e-3, unit: "1" },
      { label: "m[0]", kind: "vector_component", component: "x", observable_key: "mx_final", expected_value: -0.874, tolerance: 1e-3, unit: "1" },
      { label: "m[1]", kind: "vector_component", component: "y", observable_key: "my_final", expected_value: -0.2713, tolerance: 1e-3, unit: "1" },
      { label: "m[2]", kind: "vector_component", component: "z", observable_key: "mz_final", expected_value: 0.01795, tolerance: 1e-3, unit: "1" },
    ],
  );
  // FixDt=0 must NOT emit an unsupported_numeric_expression diagnostic
  assert.ok(!rk4Res.diagnostics.some((d) => d.symbol === "FixDt"));

  // 2. Variable/constant resolution (TOL, N, c, d, mu0, m1 alias, case-insensitive MuMax3 keywords)
  const varsMx3 = `
N := 64
c := 1.15e-9 * 2
d := 1.15e-9
setgridsize(2 * N, N, 1)
setcellsize(c, c, d)
enabledemag = false
AnisU = vector(1, 1, 0)
Ku1 = 1e5
M = uniform(0.3, 0.7, 0.1)
TOL := 1e-5
wantM := vector(-0.081425920, -0.003434650, -0.015030215)
run(10e-12)
m1 := m.average()
expect("mx", m1[0], -0.081425920, TOL)
expect("my", m.Comp(1).Average(), -0.003434650, TOL)
expect("mz", m.average()[2], -0.015030215, 2 * TOL)
expect("E_total", E_total.Get(), -1.25e-18, 1e-22)
expect("E_demag_direct", E_demag.Get(), 0, 1e-22)
expect("edens_ratio", volume*avg_demag / E_demag.Get(), 1, 1e-3)
expectv("m", m.average(), wantM, TOL)
`;
  const varsRes = analyzeMx3Source(varsMx3);
  assert.deepEqual(varsRes.detected_grid, [128, 64, 1]);
  assert.ok(varsRes.detected_cell_m);
  assert.ok(Math.abs(varsRes.detected_cell_m![0] - 2.3e-9) < 1e-20);
  assert.ok(Math.abs(varsRes.detected_cell_m![2] - 1.15e-9) < 1e-20);
  assert.match(varsRes.study_py, /study\.disable_demag\(\)/);
  assert.match(varsRes.study_py, /film\.anisU = \(1\.0, 1\.0, 0\.0\)/);
  assert.match(varsRes.study_py, /fm\.texture\.uniform\(0\.3, 0\.7, 0\.1\)/);
  assert.equal(varsRes.extracted_expects.length, 9);

  const byLabel = (lbl: string) => varsRes.extracted_expects.find((e) => e.label === lbl)!;
  assert.equal(byLabel("mx").observable_key, "mx_final");
  assert.equal(byLabel("mx").tolerance, 1e-5);
  assert.equal(byLabel("my").observable_key, "my_final");
  assert.equal(byLabel("my").tolerance, 1e-5);
  assert.equal(byLabel("mz").observable_key, "mz_final");
  assert.equal(byLabel("mz").tolerance, 2e-5);
  assert.equal(byLabel("E_total").observable_key, "e_total_final");
  assert.equal(byLabel("E_total").unit, "J");
  assert.equal(byLabel("E_demag_direct").observable_key, "e_demag_final");
  assert.equal(byLabel("E_demag_direct").unit, "J");
  // Ratio expression MUST NOT be mis-mapped to e_demag_final or unit "J"!
  assert.equal(byLabel("edens_ratio").observable_key, "edens_ratio");
  assert.equal(byLabel("edens_ratio").unit, "1");
  assert.equal(byLabel("edens_ratio").expected_value, 1);
  // Vector variable `wantM` resolved cleanly in expectv()
  assert.equal(byLabel("m[0]").expected_value, -0.08142592);
  assert.equal(byLabel("m[1]").expected_value, -0.00343465);
  assert.equal(byLabel("m[2]").expected_value, -0.015030215);
  assert.equal(byLabel("m[2]").tolerance, 1e-5);
});

const automaticMeshFixture = () => analyzeMx3Source([
  "SetGridsize(32, 32, 1)",
  "SetCellsize(4e-9, 4e-9, 4e-9)",
  "Msat = 800e3",
  "Aex = 13e-12",
  "m = uniform(1, 0, 0)",
  "Run(1e-9)",
].join("\n")).study_py;

const automaticMeshFemSpec = {
  engine: "fullmag", discretization: "fem", device: "cpu", precision: "double",
} as const;

test("FEM automesh keeps legacy saved airboxes manual", () => {
  const fem_airbox = {
    boundary: "poisson_robin", padding_factor: 5, hmax_nm: 7, hmin_nm: 2, growth_rate: 1.6,
  } as const;
  const legacy = { ...automaticMeshFemSpec, fem_airbox };
  const explicitManual = { ...legacy, fem_airbox: { ...fem_airbox, mode: "manual" } as const };
  const explicitAuto = { ...legacy, fem_airbox: { ...fem_airbox, mode: "auto" } as const };
  const base = automaticMeshFixture();
  const rendered = generateVariantScript(base, legacy);
  assert.match(rendered, /study\.universe\.mesh\(/);
  assert.match(rendered, /growth_rate=1\.6/);
  assert.doesNotMatch(rendered, /airbox\.auto|mesh\.auto/);
  assert.equal(rendered, generateVariantScript(base, explicitManual));
  assert.equal(canonicalSolverSpecHash(legacy), canonicalSolverSpecHash(explicitManual));
  assert.notEqual(canonicalSolverSpecHash(legacy), canonicalSolverSpecHash(explicitAuto));
});

test("FEM automesh defaults resolve automatic demag to Robin and preserve explicit Dirichlet", () => {
  const base = automaticMeshFixture();
  const automatic = generateVariantScript(base, { ...automaticMeshFemSpec, fem_demag: "auto" });
  const dirichlet = generateVariantScript(base, { ...automaticMeshFemSpec, fem_demag: "poisson_dirichlet" });
  assert.match(automatic, /study\.airbox\.auto\(True\)/);
  assert.match(automatic, /study\.demag\(realization="poisson_robin"\)/);
  assert.match(dirichlet, /study\.airbox\.auto\(True\)/);
  assert.match(dirichlet, /study\.demag\(realization="poisson_dirichlet"\)/);
});

test("FEM automesh does not assume a dynamic periodic axis is open", () => {
  const base = automaticMeshFixture();
  const periodic = base.replace("study.demag()", "periodic = True\nstudy.pbc(x=periodic)\nstudy.demag()");
  const open = base.replace("study.demag()", "study.pbc(x=False, y=False, z=False)\nstudy.demag()");
  assert.doesNotMatch(generateVariantScript(periodic, automaticMeshFemSpec), /airbox\.auto|mesh\.auto/);
  assert.match(generateVariantScript(open, automaticMeshFemSpec), /study\.airbox\.auto\(True\)/);
});

test("FEM automesh does not get emitted for imported STL geometry", () => {
  const source = automaticMeshFixture().replace(/fm\.Box\([^\n]*?\)/, 'fm.ImportedGeometry("case.stl")');
  const generated = generateVariantScript(source, automaticMeshFemSpec);
  assert.match(generated, /fm\.ImportedGeometry\("case\.stl"\)/);
  assert.doesNotMatch(generated, /airbox\.auto|mesh\.auto/);
});

test("analyzeMx3Source and generateVariantScript emit default FEM automesh (study.airbox.auto + body.mesh.auto) and strip it cleanly for FDM/manual/PBC/no-demag", () => {
  const mx3WithDemag = [
    "SetGridsize(32, 32, 1)",
    "SetCellsize(4e-9, 4e-9, 4e-9)",
    "Msat = 800e3",
    "Aex = 13e-12",
    "alpha = 0.02",
    "m = uniform(1, 0, 0.1)",
    "Run(1e-9)",
  ].join("\n");

  // 1. analyzeMx3Source emits both FDM study_py and default FEM automesh fem_study_py
  const translated = analyzeMx3Source(mx3WithDemag);
  assert.match(translated.study_py, /study\.engine\("fdm"\)/);
  assert.doesNotMatch(translated.study_py, /airbox\.auto|mesh\.auto/);
  assert.ok(translated.fem_study_py, "expected fem_study_py alongside FDM study_py");
  assert.match(translated.fem_study_py!, /study\.engine\("fem"\)/);
  assert.match(translated.fem_study_py!, /study\.universe\(mode="auto"\)/);
  assert.match(translated.fem_study_py!, /algorithm_3d=1,/);
  assert.match(translated.fem_study_py!, /optimize="Netgen"/);
  assert.match(translated.fem_study_py!, /film\.mesh\.auto\(True\)/);
  assert.match(translated.fem_study_py!, /study\.demag\(realization="poisson_robin"\)/);
  assert.match(translated.fem_study_py!, /study\.fem_demag_solver\(/);
  assert.match(translated.fem_study_py!, /study\.airbox\.auto\(True\)/);
  // Automatic FEM meshing must NOT call study.build_domain_mesh(), which requires manual study.universe.mesh(maximum_element_size=...).
  assert.doesNotMatch(translated.fem_study_py!, /study\.build_domain_mesh\(/);
  assert.doesNotMatch(translated.fem_study_py!, /study\.universe\.mesh\(/);
  assert.doesNotMatch(translated.fem_study_py!, /study\.cell\(/);

  // 2. Explicit automesh tolerances propagate cleanly to study.airbox.auto(...)
  const tunedFem = generateVariantScript(translated.study_py, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_dirichlet",
    fem_airbox: {
      mode: "auto",
      padding_factor: 3,
      boundary: "poisson_dirichlet",
      hmax_nm: 6,
      hmin_nm: 2,
      growth_rate: 1.35,
      field_atol: 3000,
      field_rtol: 0.04,
      max_dofs: 480000,
    },
  });
  assert.match(tunedFem, /study\.demag\(realization="poisson_dirichlet"\)/);
  assert.match(tunedFem, /study\.airbox\.auto\(True, field_atol=3000, field_rtol=0\.04, max_dofs=480000\)/);
  assert.match(tunedFem, /film\.mesh\.auto\(True\)/);

  // 3. Switching back from FEM automesh script to FDM or Fredkin-Koehler or Manual strips auto calls cleanly
  const backToFdm = generateVariantScript(tunedFem, {
    engine: "fullmag",
    discretization: "fdm",
    device: "cpu",
    precision: "double",
  });
  assert.match(backToFdm, /study\.engine\("fdm"\)/);
  assert.doesNotMatch(backToFdm, /airbox\.auto|mesh\.auto|build_domain_mesh|fem_demag_solver/);

  const toFk = generateVariantScript(tunedFem, {
    engine: "fullmag",
    discretization: "fem",
    device: "cpu",
    precision: "double",
    fem_demag: "fredkin_koehler",
    fem_airbox: null,
  });
  assert.match(toFk, /study\.demag\(realization="fredkin_koehler"\)/);
  assert.doesNotMatch(toFk, /airbox\.auto|mesh\.auto|study\.universe\(/);

  // 4. Disabled demag (.mx3 EnableDemag = false) MUST NOT emit study.airbox.auto(True)
  const noDemagRes = analyzeMx3Source(`EnableDemag = false\n${mx3WithDemag}`);
  assert.ok(noDemagRes.fem_study_py);
  assert.match(noDemagRes.fem_study_py!, /study\.disable_demag\(\)/);
  assert.doesNotMatch(noDemagRes.fem_study_py!, /study\.airbox\.auto\(|study\.fem_demag_solver\(/);

  // 5. Periodic PBC study MUST NOT emit study.airbox.auto(True) (qualified for isolated open geometries only)
  const pbcPy = translated.study_py.replace(
    'study.cell(4e-9, 4e-9, 4e-9)',
    'study.cell(4e-9, 4e-9, 4e-9)\nstudy.pbc(x=True, y=True, z=False, demag="open")',
  );
  const pbcFem = generateVariantScript(pbcPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
  });
  assert.doesNotMatch(pbcFem, /study\.airbox\.auto\(|film\.mesh\.auto\(/);

  // 6. Legality checks validate automesh tolerances fail-closed
  assert.equal(
    checkSolverSpecLegality({
      engine: "fullmag",
      discretization: "fem",
      device: "gpu",
      precision: "double",
      fem_demag: "poisson_robin",
      fem_airbox: {
        mode: "auto",
        padding_factor: 3,
        boundary: "poisson_robin",
        hmax_nm: 8,
        growth_rate: 1.35,
        field_atol: 0,
      },
    }).supported,
    false,
  );
  assert.equal(
    checkSolverSpecLegality({
      engine: "fullmag",
      discretization: "fem",
      device: "gpu",
      precision: "double",
      fem_demag: "poisson_robin",
      fem_airbox: {
        mode: "auto",
        padding_factor: 3,
        boundary: "poisson_robin",
        hmax_nm: 8,
        growth_rate: 1.35,
        max_dofs: -10,
      },
    }).supported,
    false,
  );
});

test("MuMax3 oracle reference supports recalibration with stale numeric.close, baseline.field lookup, standalone cache parity, and fail-closed campaign guard", () => {
  const { store, dir } = createTempStore();
  try {
    const mx3Body = "SetGridsize(8, 8, 1)\nSetCellsize(4e-9, 4e-9, 4e-9)\nRelax()\n";
    const scenario = store.createScenarioDraft({
      scenario_id: "mx3-oracle-recal-parity",
      title: "MuMax3 Oracle Recalibration & Standalone Parity",
      goal: "Verify MuMax3 oracle caching on stale numeric.close, baseline.field lookup, standalone parity, and campaign guard.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      source_kind: "mx3",
      study_family: "relaxation",
      evidence_tier: "legacy_compat",
      entrypoint_source: "print('fullmag relax')\n",
      package_files: {
        "reference.mx3": mx3Body,
        "variants/alternative.mx3": "Relax()\n",
      },
      steps: [{ step_id: "s1", action: "Run relaxation" }],
      assertions: [
        { assertion_id: "solver_ok", step_id: "s1", kind: "solver.completed" },
        // Stale frozen numeric.close from an earlier .mx3 revision that MuMax3 no longer matches:
        {
          assertion_id: "stale_frozen",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "stale_metric" },
          reference: { field: "stale_metric", source: "mumax3_oracle" },
          expected_value: 0.0,
          atol: 1e-4,
          rtol: 0,
          unit: "1",
        },
        // Dynamic parity against MuMax3 OVF average with distinct baseline.field:
        {
          assertion_id: "mx_parity",
          step_id: "s1",
          kind: "parity.close",
          actual: { artifact: "observables.json", field: "mx_final" },
          baseline: { source: "oracle_mumax3", field: "ovf_mx_final" },
          atol: 1e-3,
          rtol: 0,
          unit: "1",
        },
      ],
    });

    // 1. Fail-closed: disabling MuMax3 Oracle when parity.close (oracle_mumax3) exists MUST throw
    assert.throws(
      () =>
        store.createComparisonCampaign(scenario.scenario_id, {
          title: "Illegal No-Oracle Campaign",
          include_mumax3_oracle: false,
          variants: [
            {
              variant_id: "fdm-cpu-fp64",
              label: "FDM CPU FP64",
              enabled: true,
              spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
            },
          ],
        }),
      /MuMax3 Oracle|parity\.close/i,
    );

    // 2. Omitting include_mumax3_oracle auto-enables MuMax3 Oracle
    const refBefore = store.getScenarioOracleReference(scenario.scenario_id);
    assert.equal(refBefore.found, false);
    assert.ok(refBefore.script_sha256 && refBefore.script_sha256.length === 64);

    const alternateSource = "Relax()\n";
    const otherScript = store.enqueueRun({
      scenario_id: scenario.scenario_id, environment_id: "env-mumax3-oracle", requested_profile: "mumax3-cuda-fp32",
      requested_solver_spec: {
        engine: "mumax3", discretization: "fdm", device: "gpu", precision: "single",
        script_path: "variants/alternative.mx3", effective_script_sha256: createHash("sha256").update(alternateSource).digest("hex"),
      },
    });
    assert.equal(store.getScenarioOracleReference(scenario.scenario_id).inflight_run, null);
    store.cancelRun(otherScript.run.lab_run_id);

    const camp = store.createComparisonCampaign(scenario.scenario_id, {
      title: "Auto-Oracle Recalibration Campaign",
      target_commit: "a".repeat(40),
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
        },
      ],
    });
    assert.equal(camp.run_ids.length, 2);

    // 3. Complete Fullmag FIRST -> waits on BASELINE_PENDING for mx_parity
    const fmAssign = store.claimNextAttempt({
      worker_id: "w-fm-recal",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(fmAssign);
    store.uploadAttemptArtifact(fmAssign.attempt_id, {
      worker_id: "w-fm-recal",
      lease_token: fmAssign.lease_token,
      lease_generation: fmAssign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({ stale_metric: 0.0, mx_final: 0.7498 }),
        "utf8",
      ).toString("base64"),
    });
    const fmPending = store.completeAttempt(fmAssign.attempt_id, {
      worker_id: "w-fm-recal",
      lease_token: fmAssign.lease_token,
      lease_generation: fmAssign.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      executed_commit_sha: "a".repeat(40),
      target_execution_id: "fm-recal-1",
      solver_completed: true,
      solver_duration_ms: 200,
      telemetry: {
        target_execution_id: "fm-recal-1",
        requested_profile: "fullmag-fdm-cpu-fp64",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.2,
        cpu_avg_pct: 50,
        cpu_peak_pct: 80,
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
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
      fidelity_status: "verified",
    });
    assert.equal(fmPending.verdict, "incomplete");

    // 4. Complete MuMax3 Oracle: lacks stale_metric (so its overall verdict isn't passed),
    //    AND provides ovf_mx_final (distinct from actual.field 'mx_final') + ovf_summary.json.
    //    Must STILL record oracle_result_cache, appear in getScenarioOracleReference, and unblock sibling Fullmag run!
    const mxAssign = store.claimNextAttempt({
      worker_id: "w-mx-recal",
      worker_type: "runner-solver",
      capabilities: ["python3", "gpu", "mumax3"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(mxAssign);
    store.uploadAttemptArtifact(mxAssign.attempt_id, {
      worker_id: "w-mx-recal",
      lease_token: mxAssign.lease_token,
      lease_generation: mxAssign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({ ovf_mx_final: 0.75, mx_final: 0.75, m_norm_final: 0.75 }),
        "utf8",
      ).toString("base64"),
    });
    store.uploadAttemptArtifact(mxAssign.attempt_id, {
      worker_id: "w-mx-recal",
      lease_token: mxAssign.lease_token,
      lease_generation: mxAssign.lease_generation,
      relative_path: "ovf_summary.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({
          file: "final_m.ovf",
          sha256: "f".repeat(64),
          format: "Binary 4",
          valuedim: 3,
          grid_nodes: [8, 8, 1],
          cell_size_m: [4e-9, 4e-9, 4e-9],
          total_cells: 64,
          active_cells: 64,
          active_fraction: 1,
          ovf_masked_geometry: false,
          ovf_mx_final: 0.75,
          ovf_my_final: 0,
          ovf_mz_final: 0,
          ovf_m_norm_final: 0.75,
          ovf_grid_mx_final: 0.75,
          ovf_grid_my_final: 0,
          ovf_grid_mz_final: 0,
          ovf_m_rms_x: 0.75,
          ovf_m_rms_y: 0,
          ovf_m_rms_z: 0,
          ovf_m_norm_max_err: 0,
        }),
        "utf8",
      ).toString("base64"),
    });
    store.completeAttempt(mxAssign.attempt_id, {
      worker_id: "w-mx-recal",
      lease_token: mxAssign.lease_token,
      lease_generation: mxAssign.lease_generation,
      status: "completed",
      resolved_profile: "mumax3-cuda-fp32",
      target_execution_id: "mx-recal-1",
      solver_completed: true,
      solver_duration_ms: 150,
      telemetry: {
        target_execution_id: "mx-recal-1",
        requested_profile: "mumax3-cuda-fp32",
        resolved_profile: "mumax3-cuda-fp32",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.15,
        cpu_avg_pct: 40,
        cpu_peak_pct: 70,
        ram_peak_bytes: 64 * 1024 * 1024,
        gpu_device_id: "GPU-1",
        gpu_driver_version: "560.35",
        gpu_avg_util_pct: 60,
        gpu_peak_util_pct: 80,
        vram_peak_bytes: 128 * 1024 * 1024,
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
        script_sha256: refBefore.script_sha256!,
      },
      fidelity_status: "verified",
    });

    // Sibling Fullmag run MUST now be retroactively promoted to passed!
    const fmAfter = store.getRun(fmPending.lab_run_id);
    assert.equal(fmAfter?.verdict, "passed");

    // getScenarioOracleReference MUST expose the observables and ovf_summary
    const refAfter = store.getScenarioOracleReference(scenario.scenario_id);
    assert.equal(refAfter.found, true);
    assert.equal(refAfter.observables.ovf_mx_final, 0.75);
    const artifact = store.readAttemptArtifactFile(mxAssign.attempt_id, "observables.json");
    assert.ok(artifact);
    assert.deepEqual(refAfter.observable_artifact, { path: "observables.json", sha256: artifact.record.sha256 });
    assert.equal(refAfter.attempt_id, mxAssign.attempt_id);
    assert.deepEqual(refAfter.observables, JSON.parse(artifact.content.toString("utf8")));
    assert.equal(refAfter.ovf_summary?.file, "final_m.ovf");
    assert.equal(refAfter.ovf_summary?.sha256, "f".repeat(64));

    // 5. Standalone enqueueRun (campaignId === null) MUST evaluate parity.close against cached MuMax3 Oracle!
    const standalone = store.enqueueRun({
      scenario_id: scenario.scenario_id,
      environment_id: "env-fullmag-solver",
      requested_profile: "fullmag-fdm-cpu-fp64",
      target_commit: "b".repeat(40),
      requested_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
    });
    const standaloneAssign = store.claimNextAttempt({
      worker_id: "w-fm-standalone",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(standaloneAssign);
    store.uploadAttemptArtifact(standaloneAssign.attempt_id, {
      worker_id: "w-fm-standalone",
      lease_token: standaloneAssign.lease_token,
      lease_generation: standaloneAssign.lease_generation,
      relative_path: "observables.json",
      content_type: "application/json",
      content_base64: Buffer.from(
        JSON.stringify({ stale_metric: 0.0, mx_final: 0.7502 }),
        "utf8",
      ).toString("base64"),
    });
    const standaloneDone = store.completeAttempt(standaloneAssign.attempt_id, {
      worker_id: "w-fm-standalone",
      lease_token: standaloneAssign.lease_token,
      lease_generation: standaloneAssign.lease_generation,
      status: "completed",
      resolved_profile: "fullmag-fdm-cpu-fp64",
      executed_commit_sha: "b".repeat(40),
      target_execution_id: "fm-standalone-1",
      solver_completed: true,
      solver_duration_ms: 120,
      telemetry: {
        target_execution_id: "fm-standalone-1",
        requested_profile: "fullmag-fdm-cpu-fp64",
        resolved_profile: "fullmag-fdm-cpu-fp64",
        telemetry_profile_version: "telemetry/v1",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.12,
        cpu_avg_pct: 40,
        cpu_peak_pct: 70,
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
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
      fidelity_status: "verified",
    });
    assert.equal(standaloneDone.lab_run_id, standalone.run.lab_run_id);
    assert.equal(standaloneDone.verdict, "passed");

    // A replacement row with stale bytes must not outrank a usable older attempt.
    const cacheDb = new DatabaseSync(path.join(dir, "testlab.sqlite"));
    try {
      cacheDb.prepare(
        `INSERT INTO oracle_result_cache (oracle_cache_key, script_sha256, oracle_version, gpu_arch, lab_run_id,
           attempt_id, observables_json, series_json, created_at)
         SELECT 'stale-import', script_sha256, oracle_version, gpu_arch, lab_run_id, attempt_id,
           '{"ovf_mx_final":9}', NULL, '2099-01-01T00:00:00Z' FROM oracle_result_cache WHERE attempt_id = ?`,
      ).run(mxAssign.attempt_id);
      const older = store.getScenarioOracleReference(scenario.scenario_id);
      assert.equal(older.observables.ovf_mx_final, 0.75);
      assert.deepEqual(older.observable_artifact, refAfter.observable_artifact);
    } finally {
      cacheDb.close();
    }

    const oracleRule = store.getVersion(scenario.latest_version_id)?.manifest.assertions.find(rule => rule.kind === "parity.close");
    assert.ok(oracleRule);
    const preview = () => store.evaluateDraftCriteria(scenario.scenario_id, {
      lab_run_id: standaloneDone.lab_run_id, assertions: [oracleRule],
    });
    assert.equal(preview().would_pass, true);

    // Only the durable bytes of this attempt certify the materialized values.
    const observationPath = path.join(dir, "artifacts", "attempts", mxAssign.attempt_id, "observables.json");
    writeFileSync(observationPath, Buffer.from('{"ovf_mx_final":0.74}'));
    assert.equal(store.getScenarioOracleReference(scenario.scenario_id).found, false);
    assert.equal(preview().would_pass, false);
    const freshCalibration = store.createComparisonCampaign(scenario.scenario_id, {
      title: "Rerun after storage mismatch", include_mumax3_oracle: true, variants: [],
    });
    assert.ok(!freshCalibration.run_ids.includes(mxAssign.lab_run_id));
    rmSync(observationPath);
    assert.equal(store.getScenarioOracleReference(scenario.scenario_id).found, false);
  } finally {
    store.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("oracle parity requires the terminal proof and the actual baseline observable", () => {
  for (const kind of ["missing-proof", "failed-proof", "missing-field", "energy"] as const) {
    const { store, dir } = createTempStore();
    try {
      const draft = {
        scenario_id: `oracle-${kind}`, title: "Terminal oracle ownership",
        goal: "Use the same qualified observation in live and deferred comparisons.",
        mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver-cpu",
        source_kind: "mx3", study_family: "relaxation", evidence_tier: "legacy_compat",
        entrypoint_source: "print('fullmag')\n", package_files: { "reference.mx3": "Relax()\n" },
        steps: [{ step_id: "s1", action: "Run relaxation" }],
        assertions: [
          { assertion_id: "done", step_id: "s1", kind: "solver.completed" },
          { assertion_id: "mx", step_id: "s1", kind: "parity.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            baseline: { source: "oracle_mumax3", field: "ovf_mx_final" },
            atol: 1e-3, rtol: 0, unit: "1" },
        ],
      } as const;
      const scenario = store.createScenarioDraft(draft);
      const campaignInput = {
        title: "Terminal oracle ownership", target_commit: "a".repeat(40),
        variants: [{ variant_id: "fdm", label: "FDM", enabled: true,
          spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" } }],
      } as const;
      const campaign = store.createComparisonCampaign(scenario.scenario_id, campaignInput);
      const finish = (oracle: boolean, omitEnergy = false) => {
        const profile = oracle ? "mumax3-cuda-fp32" : "fullmag-fdm-cpu-fp64";
        const id = oracle ? "mx-execution" : "fm-execution";
        const assignment = store.claimNextAttempt({
          worker_id: id, worker_type: "runner-solver",
          capabilities: oracle ? ["python3", "gpu", "mumax3"] : ["python3", "cpu"],
          environment_ids: [oracle ? "env-mumax3-oracle" : "env-fullmag-solver"],
        });
        assert.ok(assignment);
        const lease = { worker_id: id, lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation };
        const observation = oracle && kind !== "missing-field"
          ? { mx_final: 0.75, ovf_mx_final: 0.75 } : { mx_final: 0.75 };
        const measurements = omitEnergy ? observation : { ...observation, e_total_final: -3e-18 };
        const historical = oracle && kind === "energy" && !omitEnergy;
        store.uploadAttemptArtifact(assignment.attempt_id, {
          ...lease, relative_path: historical ? "output/observables.json" : "observables.json",
          content_type: "application/json",
          content_base64: Buffer.from(JSON.stringify(historical ? { observables: measurements } : measurements)).toString("base64"),
        });
        return store.completeAttempt(assignment.attempt_id, {
          ...lease, status: "completed", resolved_profile: profile, target_execution_id: id,
          ...(!oracle || kind !== "missing-proof" ? { solver_completed: !oracle || kind !== "failed-proof" } : {}),
          ...(oracle ? {} : { executed_commit_sha: "a".repeat(40) }),
          resolved_solver_spec: oracle
            ? { engine: "mumax3", discretization: "fdm", device: "gpu", precision: "single", oracle_version: omitEnergy ? "3.11" : "3.10" }
            : { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
          fidelity_status: "verified", solver_duration_ms: 100,
          telemetry: {
            requested_profile: profile, resolved_profile: profile, target_execution_id: id,
            telemetry_profile_version: "telemetry/v1", telemetry_complete: true, missing_required_metrics: [],
            cpu_time_s: 0.1, cpu_avg_pct: 50, cpu_peak_pct: 80, ram_peak_bytes: 4096,
            gpu_device_id: oracle ? "GPU-1" : null, gpu_driver_version: oracle ? "560" : null,
            gpu_avg_util_pct: oracle ? 60 : null, gpu_peak_util_pct: oracle ? 80 : null,
            vram_peak_bytes: oracle ? 4096 : null, gpu_devices: [],
            telemetry_jsonl_path: null, telemetry_jsonl_sha256: null,
          },
        });
      };
      // Exercise both the direct lookup and late-oracle re-evaluation.
      if (kind === "failed-proof") finish(true);
      const fullmag = finish(false);
      if (kind !== "failed-proof") finish(true);
      assert.ok(campaign.run_ids.includes(fullmag.lab_run_id));
      if (kind === "energy") {
        const originalOracle = store.getScenarioOracleReference(scenario.scenario_id).lab_run_id;
        assert.ok(originalOracle);
        store.createComparisonCampaign(scenario.scenario_id, {
          ...campaignInput, title: "Different capture", variants: [], include_mumax3_oracle: true, mumax3_force_rerun: true,
        });
        const partial = finish(true, true);
        assert.equal(store.getScenarioOracleReference(scenario.scenario_id).lab_run_id, partial.lab_run_id);
        const version = store.createScenarioVersion(scenario.scenario_id, {
          ...draft, assertions: [draft.assertions[0], {
            ...draft.assertions[1], assertion_id: "energy", actual: { artifact: "observables.json", field: "e_total_final" },
            baseline: { source: "oracle_mumax3", field: "e_total_final" }, unit: "J", atol: 1e-24,
          }],
        });
        const usingOlder = store.createComparisonCampaign(scenario.scenario_id, { ...campaignInput, version_id: version.version_id });
        assert.ok(usingOlder.run_ids.includes(originalOracle));
        assert.ok(!usingOlder.run_ids.includes(partial.lab_run_id));
        const energy = finish(false);
        assert.equal(energy.verdict, "passed");
        const comparison = energy.attempts.at(-1)?.evidence.find(item => item.assertion_id === "energy");
        assert.equal((comparison?.expected as { unit?: string } | null)?.unit, "J");
        continue;
      }
      assert.equal(store.getRun(fullmag.lab_run_id)?.verdict, "incomplete", kind);
      const ref = store.getScenarioOracleReference(scenario.scenario_id);
      assert.equal(ref.found, kind === "missing-field", kind);
      if (kind === "missing-field") {
        assert.equal(ref.observables.ovf_mx_final, undefined);
        const replacement = store.createComparisonCampaign(scenario.scenario_id, {
          ...campaignInput, title: "Recalibrate missing observable", variants: [], include_mumax3_oracle: true,
        });
        assert.ok(ref.lab_run_id);
        assert.ok(!replacement.run_ids.includes(ref.lab_run_id));
        assert.equal(store.getScenarioOracleReference(scenario.scenario_id).inflight_run?.lab_run_id, replacement.run_ids[0]);
      }
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  }
});

test("FEM automesh v10 supports force=True, optimizer selection across all FEM modes, thin_film automesh preservation, and byte-exact non-sweep MuMax3 scripts", () => {
  const base = automaticMeshFixture();

  // 1. force=True + Gmsh optimizer with iterations propagates to both body.mesh.auto and study.airbox.auto
  const forcedSpec = {
    ...automaticMeshFemSpec,
    fem_demag: "poisson_robin" as const,
    fem_airbox: {
      mode: "auto" as const,
      padding_factor: 3,
      boundary: "poisson_robin" as const,
      hmax_nm: 8,
      hmin_nm: 2,
      growth_rate: 1.35,
      field_atol: 1000,
      field_rtol: 0.02,
      max_dofs: 250000,
      force: true,
      optimize: "Gmsh" as const,
      optimize_iterations: 2,
    },
  };
  assert.equal(checkSolverSpecLegality(forcedSpec).supported, true);
  const forcedPy = generateVariantScript(base, forcedSpec);
  assert.match(forcedPy, /film\.mesh\.auto\(True, force=True\)/);
  assert.match(forcedPy, /study\.airbox\.auto\(True, force=True, field_atol=1000, field_rtol=0\.02, max_dofs=250000\)/);
  assert.match(forcedPy, /optimize="Gmsh"/);
  assert.match(forcedPy, /optimize_iterations=2/);
  assert.notEqual(
    canonicalSolverSpecHash(forcedSpec),
    canonicalSolverSpecHash({ ...forcedSpec, fem_airbox: { ...forcedSpec.fem_airbox, force: false } }),
  );

  // 2. optimize="None" disables mesh optimization cleanly
  const noOptPy = generateVariantScript(base, {
    ...forcedSpec,
    fem_airbox: { ...forcedSpec.fem_airbox, force: false, optimize: "None", optimize_iterations: null },
  });
  assert.doesNotMatch(noOptPy, /optimize=/);
  assert.match(noOptPy, /algorithm_3d=1,/);

  // 3. Authored thin_film() script preserves thin_film() under automesh v10 and attaches mesh.optimize + mesh.auto
  const cofebStudy = [
    "import fullmag as fm",
    'study = fm.study("cofeb")',
    'study.engine("fem")',
    'study.device("gpu", precision="double")',
    'study.mode("strict")',
    'study.universe(mode="auto")',
    'film = study.geometry(fm.Box(2300e-9, 700e-9, 1.7e-9), name="cofeb")',
    "film.Ms = 521e3",
    "film.Aex = 15e-12",
    "film.alpha = 0.045",
    "film.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))",
    "film.mesh.thin_film(",
    "    minimum_element_size=6e-9,",
    "    maximum_element_size=14e-9,",
    "    interface_maximum_element_size=14e-9,",
    "    layers=1,",
    "    order=1,",
    '    topology="tetrahedral",',
    ")",
    "study.exchange()",
    'study.demag(realization="poisson_robin")',
    'study.stages.add_relax(stage_id="probe", max_steps=1)',
  ].join("\n");
  const cofebAuto = generateVariantScript(cofebStudy, forcedSpec);
  assert.match(cofebAuto, /film\.mesh\.thin_film\(/);
  assert.match(cofebAuto, /film\.mesh\.optimize\("Gmsh", iterations=2\)/);
  assert.match(cofebAuto, /film\.mesh\.auto\(True, force=True\)/);
  assert.match(cofebAuto, /study\.airbox\.auto\(True, force=True, field_atol=1000, field_rtol=0\.02, max_dofs=250000\)/);
  // Switching back to FDM strips mesh.optimize cleanly
  const cofebFdm = generateVariantScript(cofebAuto, {
    engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double",
  });
  assert.doesNotMatch(cofebFdm, /mesh\.optimize|mesh\.auto|mesh\.thin_film|airbox\.auto/);

  // 4. Fredkin-Koehler FEM receives Delaunay + Netgen mesh optimization by default
  const fkPy = generateVariantScript(base, {
    ...automaticMeshFemSpec,
    fem_demag: "fredkin_koehler",
    fem_airbox: null,
  });
  assert.match(fkPy, /algorithm_3d=1,/);
  assert.match(fkPy, /optimize="Netgen"/);
  assert.match(fkPy, /study\.demag\(realization="fredkin_koehler"\)/);

  // 5. Invalid optimizer or optimize_iterations rejected fail-closed
  assert.equal(
    checkSolverSpecLegality({
      ...forcedSpec,
      fem_airbox: { ...forcedSpec.fem_airbox, optimize_iterations: 0 },
    }).supported,
    false,
  );

  // 6. Non-sweep MuMax3 oracle preserves reference.mx3 bytes verbatim (including trailing spaces/newlines)
  const rawMx3 = 'SetGridsize(2, 2, 2)\nexpect("kxx", B_demag.Average()[0], -1./3., 5e-4) \n\n';
  const renderedMx3 = generateVariantScript(
    base,
    { engine: "mumax3", discretization: "fdm", device: "gpu", precision: "single" },
    rawMx3,
  );
  assert.equal(renderedMx3, rawMx3);
});

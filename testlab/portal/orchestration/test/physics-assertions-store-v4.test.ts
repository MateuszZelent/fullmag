import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import type {
  FemGpuExecutionReceiptV1,
  StageProvenanceRecord,
  WorkerCompleteAttemptRequest,
} from "@testlab/contracts";
import { TestLabStore } from "../dist/index.js";

function createTempHubStore() {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-store-v4-assertions-"));
  const dbPath = path.join(dir, "hub.sqlite");
  const artifactsDir = path.join(dir, "artifacts");
  const store = new TestLabStore({ dbPath, artifactsDir });
  return {
    dir,
    store,
    cleanup: () => {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

function makeTelemetry(
  requestedProfile: string,
  targetExecutionId: string,
  opts: { isGpu?: boolean; gpuUuid?: string | null; vramBytes?: number | null } = {},
): NonNullable<WorkerCompleteAttemptRequest["telemetry"]> {
  const isGpu = opts.isGpu ?? false;
  return {
    target_execution_id: targetExecutionId,
    requested_profile: requestedProfile,
    resolved_profile: requestedProfile,
    telemetry_profile_version: isGpu ? "telemetry/v1-gpu" : "telemetry/v1-cpu",
    telemetry_complete: true,
    missing_required_metrics: [],
    cpu_time_s: 0.2,
    cpu_avg_pct: 55,
    cpu_peak_pct: 90,
    ram_peak_bytes: 128 * 1024 * 1024,
    gpu_device_id: isGpu ? (opts.gpuUuid ?? "GPU-11112222-3333-4444-5555-666677778888") : null,
    gpu_driver_version: isGpu ? "560.35.03" : null,
    gpu_avg_util_pct: isGpu ? 75 : null,
    gpu_peak_util_pct: isGpu ? 96 : null,
    vram_peak_bytes: isGpu ? (opts.vramBytes ?? 200 * 1024 * 1024) : null,
    gpu_devices: [],
    telemetry_jsonl_path: null,
    telemetry_jsonl_sha256: null,
  };
}

function uploadJsonArtifact(
  store: TestLabStore,
  attemptId: string,
  workerId: string,
  leaseToken: string,
  leaseGeneration: number,
  relativePath: string,
  payload: unknown,
): void {
  store.uploadAttemptArtifact(attemptId, {
    worker_id: workerId,
    lease_token: leaseToken,
    lease_generation: leaseGeneration,
    relative_path: relativePath,
    content_type: "application/json",
    content_base64: Buffer.from(JSON.stringify(payload), "utf8").toString("base64"),
  });
}

test("completeWorkerAttempt certifies vector numeric.close (l2), field3d.close, spectrum.peaks, hysteresis.metrics, and stochastic.ensemble while preserving blocked_by_fidelity & stagesProvenance gates", () => {
  const { store, cleanup } = createTempHubStore();
  try {
    const study = store.createScenarioDraft({
      scenario_id: "v4-all-single-run-assertions",
      title: "All v4 Single-Run Physics Assertions",
      goal: "Verify Hub store certifies all new first-class assertion engines fail-closed.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      evidence_tier: "legacy_compat",
      package_files: {
        "scenario.py": "print('v4 physics')\n",
      },
      steps: [{ step_id: "solve", action: "Run study" }],
      assertions: [
        { assertion_id: "done", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "vec_l2",
          step_id: "solve",
          kind: "numeric.close",
          norm: "l2",
          actual: { artifact: "observables.json", field: "m_vec" },
          reference: { field: "m_vec" },
          expected_value: [0.0, 0.0, 1.0],
          atol: 4.5e-4,
          rtol: 0,
          unit: "1",
        },
        {
          assertion_id: "s_state_3d",
          step_id: "solve",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "analytical",
          invariance: "collective_shift",
          max_rel_l2_interior: 0.008,
          max_core_shift_nm: 1.5,
        },
        {
          assertion_id: "fmr_peak",
          step_id: "solve",
          kind: "spectrum.peaks",
          artifact: "spectrum.json",
          expected_peaks_ghz: [9.31],
          max_freq_err_ghz: 0.03,
        },
        {
          assertion_id: "hyst_loop",
          step_id: "solve",
          kind: "hysteresis.metrics",
          artifact: "hysteresis.json",
          hc_expected_t: 0.045,
          hc_atol_t: 0.002,
          mr_expected: 0.92,
          mr_atol: 0.02,
        },
        {
          assertion_id: "thermal_ks",
          step_id: "solve",
          kind: "stochastic.ensemble",
          artifact: "ensemble_summary.json",
          confidence_level: 0.99,
          max_ks_stat: 0.06,
          min_samples: 500,
        },
      ],
    });

    const testGpuUuid = "GPU-11112222-3333-4444-5555-666677778888";
    const runScenarioOnce = (opts: {
      mVec: readonly number[];
      relL2Interior: number;
      fidelityStatus?: "verified" | "blocked_by_fidelity";
      stagesProvenance?: readonly StageProvenanceRecord[];
      requestedSpec?: {
        engine: "fullmag";
        discretization: "fem";
        device: "gpu";
        precision: "double";
        execution_mode: "strict";
      };
    }) => {
      const isGpu = Boolean(opts.requestedSpec);
      const workerId = isGpu ? "w-v4-gpu" : "w-v4-1";
      const enq = store.enqueueRun({
        scenario_id: study.scenario_id,
        force_rerun: true,
        ...(opts.requestedSpec
          ? {
              environment_id: "env-fullmag-solver-gpu",
              requested_profile: "fullmag-fem-gpu-fp64",
              requested_lane: "fem_gpu",
              requested_solver_spec: opts.requestedSpec,
            }
          : {}),
      });
      const claim = store.claimNextAttempt({
        worker_id: workerId,
        worker_type: "runner-solver",
        capabilities: isGpu ? ["python3", "cpu", "gpu"] : ["python3", "cpu"],
        environment_ids: [enq.run.environment_id],
        ...(isGpu
          ? { gpu_devices: [{ uuid: testGpuUuid, model: "NVIDIA Test GPU" }] }
          : {}),
      });
      assert.ok(claim);

      uploadJsonArtifact(
        store,
        claim.attempt_id,
        workerId,
        claim.lease_token,
        claim.lease_generation,
        "observables.json",
        { m_vec: opts.mVec },
      );
      uploadJsonArtifact(
        store,
        claim.attempt_id,
        workerId,
        claim.lease_token,
        claim.lease_generation,
        "field3d_comparison.json",
        {
          schema_version: "fullmagvalid.field3d_comparison.v1",
          by_assertion: {
            s_state_3d: {
              assertion_id: "s_state_3d",
              quantity: "m",
              invariance: "collective_shift",
              rel_l2_global: 0.012,
              linf_global: 0.03,
              rel_l2_interior: opts.relL2Interior,
              linf_interior: 0.02,
              core_shift_nm: 0.6,
              volume_overlap_ratio: 0.995,
            },
          },
        },
      );
      uploadJsonArtifact(
        store,
        claim.attempt_id,
        workerId,
        claim.lease_token,
        claim.lease_generation,
        "spectrum.json",
        {
          schema_version: "fullmagvalid.spectrum.v1",
          modes: [{ mode_index: 0, frequency_hz: 9.315e9, frequency_ghz: 9.315 }],
          frequencies_ghz: [9.315],
        },
      );
      uploadJsonArtifact(
        store,
        claim.attempt_id,
        workerId,
        claim.lease_token,
        claim.lease_generation,
        "hysteresis.json",
        {
          schema_version: "fullmagvalid.hysteresis.v1",
          hc_t: 0.0454,
          mr: 0.918,
        },
      );
      uploadJsonArtifact(
        store,
        claim.attempt_id,
        workerId,
        claim.lease_token,
        claim.lease_generation,
        "ensemble_summary.json",
        {
          sample_count: 1000,
          ks_stat: 0.035,
        },
      );

      return store.completeWorkerAttempt(claim.attempt_id, {
        worker_id: workerId,
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
        status: "completed",
        ...(isGpu
          ? {
              target_confirmed_stopped: true,
              confirmed_gpu_uuid: testGpuUuid,
              confirmed_gpu_model: "NVIDIA Test GPU",
            }
          : {}),
        resolved_profile: isGpu ? "fullmag-fem-gpu-fp64" : "fullmag-solver-cpu",
        target_execution_id: `exec_${claim.attempt_id}`,
        solver_completed: true,
        solver_duration_ms: 80,
        ...(opts.fidelityStatus ? { fidelity_status: opts.fidelityStatus } : {}),
        resolved_solver_spec: opts.requestedSpec
          ? { ...opts.requestedSpec, gpu_uuid: testGpuUuid }
          : {
              engine: "fullmag",
              discretization: "fdm",
              device: "cpu",
              precision: "double",
            },
        stages_provenance: opts.stagesProvenance ?? null,
        telemetry: makeTelemetry(
          isGpu ? "fullmag-fem-gpu-fp64" : "fullmag-solver-cpu",
          `exec_${claim.attempt_id}`,
          { isGpu, gpuUuid: testGpuUuid },
        ),
      });
    };

    // 1. All 6 assertions pass -> certified passed
    const passing = runScenarioOnce({
      mVec: [2e-4, 2e-4, 1.0], // l2 = 2.828e-4 <= 4.5e-4
      relL2Interior: 0.005,
    });
    assert.equal(passing.run.verdict, "passed");
    assert.equal(passing.run.physics_verdict, "passed");
    assert.equal(passing.result?.physical_verification_passed, true);

    // 2. Vector L2 norm fails even though L_inf (4e-4 <= 4.5e-4) would pass!
    const l2Fail = runScenarioOnce({
      mVec: [3e-4, 4e-4, 1.0], // linf = 4e-4, l2 = 5e-4 > 4.5e-4
      relL2Interior: 0.005,
    });
    assert.equal(l2Fail.run.verdict, "failed");
    assert.equal(l2Fail.run.physics_verdict, "failed");
    assert.equal(l2Fail.result?.physical_verification_passed, false);

    // 3. field3d.close threshold exceeded -> certified failed
    const field3dFail = runScenarioOnce({
      mVec: [2e-4, 2e-4, 1.0],
      relL2Interior: 0.015, // > 0.008
    });
    assert.equal(field3dFail.run.verdict, "failed");
    assert.equal(field3dFail.run.physics_verdict, "failed");

    // 4. Task 5 blocked_by_fidelity gate still blocks a passing assertion suite
    const fidBlocked = runScenarioOnce({
      mVec: [2e-4, 2e-4, 1.0],
      relL2Interior: 0.005,
      fidelityStatus: "blocked_by_fidelity",
    });
    assert.equal(fidBlocked.run.verdict, "incomplete");
    assert.equal(fidBlocked.run.fidelity_status, "blocked_by_fidelity");
    assert.equal(fidBlocked.run.physics_verdict, "blocked_by_fidelity");
    assert.equal(fidBlocked.result?.physical_verification_passed, false);

    // 5. Stage 1 hybrid_cpu_poisson receipt violation still blocks passed via stagesProvenance gate (Task 3)
    const badReceipt: FemGpuExecutionReceiptV1 = {
      execution_class: "hybrid_cpu_poisson",
      resolved_host_operator_mask: 1,
      executed_host_operator_mask: 1,
      fallback_count: 0,
      hot_loop_compute_h2d_bytes: 0,
      hot_loop_compute_d2h_bytes: 0,
      accounting_valid: true,
    };
    const stageBlocked = runScenarioOnce({
      mVec: [2e-4, 2e-4, 1.0],
      relL2Interior: 0.005,
      requestedSpec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
      },
      stagesProvenance: [
        {
          stage_index: 0,
          stage_id: "relax",
          study_kind: "relaxation",
          discretization: "fem",
          device: "gpu",
          precision: "double",
          execution_mode: "strict",
          fallback_occurred: false,
          fem_gpu_receipt: badReceipt,
        },
      ],
    });
    assert.equal(stageBlocked.run.verdict, "failed");
    assert.equal(stageBlocked.run.physics_verdict, "blocked_by_fidelity");
  } finally {
    cleanup();
  }
});

test("campaign re-evaluates pending series.close and vector parity.close when MuMax3 Oracle completes later", () => {
  const { store, cleanup } = createTempHubStore();
  try {
    const t = Array.from({ length: 201 }, (_, i) => i * 5e-12); // 0..1 ns
    const refMx = t.map((x) => Math.tanh((0.25e-9 - x) / 0.05e-9));
    const goodCandMx = t.map((x) => Math.tanh((0.258e-9 - x) / 0.05e-9)); // 8 ps switch shift <= 20 ps
    const badChiralityMy = t.map((x) => -Math.exp(-5e9 * x) * Math.sin(2 * Math.PI * 8e9 * x));
    const refMy = t.map((x) => Math.exp(-5e9 * x) * Math.sin(2 * Math.PI * 8e9 * x));

    const study = store.createScenarioDraft({
      scenario_id: "sp4-series-parity-campaign",
      title: "SP4 Series & Vector Parity Re-evaluation",
      goal: "Verify series.close and vector parity.close stay pending before Oracle and re-evaluate upon Oracle completion.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-fdm-cpu-fp64",
      evidence_tier: "legacy_compat",
      source_kind: "mx3",
      package_files: {
        "scenario.py": "print('sp4')\n",
        "reference.mx3": "SetGridsize(64, 16, 1)\nSetCellsize(4e-9, 4e-9, 3e-9)\nRun(1e-9)\n",
      },
      steps: [{ step_id: "solve", action: "Run SP4" }],
      assertions: [
        { assertion_id: "done", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "mx_switch_series",
          step_id: "solve",
          kind: "series.close",
          metric: "mx",
          unit: "1",
          baseline_source: "oracle_mumax3",
          max_rel_l2: 0.15,
          max_linf: 0.35,
          max_switch_time_err_s: 20e-12,
        },
        {
          assertion_id: "my_chirality_series",
          step_id: "solve",
          kind: "series.close",
          metric: "my",
          unit: "1",
          baseline_source: "oracle_mumax3",
          max_rel_l2: 0.05,
          max_linf: 0.1,
        },
        {
          assertion_id: "final_vec_parity",
          step_id: "solve",
          kind: "parity.close",
          norm: "l2",
          actual: { artifact: "observables.json", field: "m_final_vec" },
          baseline: { source: "oracle_mumax3", field: "m_final_vec" },
          unit: "1",
          atol: 4.5e-4,
          rtol: 0,
        },
      ],
    });

    const campaign = store.createComparisonCampaign(study.scenario_id, {
      include_mumax3_oracle: true,
      baseline_mode: "oracle_mumax3",
      target_commit: "a".repeat(40),
      variants: [
        {
          variant_id: "fdm-cpu-good",
          label: "FDM CPU Good",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fdm-cpu-good",
            discretization: "fdm",
            device: "cpu",
            precision: "double",
          },
        },
        {
          variant_id: "fem-cpu-bad-chirality",
          label: "FEM CPU Bad Chirality",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fem-cpu-bad-chirality",
            discretization: "fem",
            device: "cpu",
            precision: "double",
          },
        },
      ],
    });

    // Claim and complete both Fullmag CPU variants BEFORE MuMax3 Oracle runs!
    const claimGood = store.claimNextAttempt({
      worker_id: "w-cpu-1",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(claimGood);
    uploadJsonArtifact(store, claimGood.attempt_id, "w-cpu-1", claimGood.lease_token, claimGood.lease_generation, "observables.json", {
      m_final_vec: [-0.96, 0.0002, 0.0],
    });
    uploadJsonArtifact(store, claimGood.attempt_id, "w-cpu-1", claimGood.lease_token, claimGood.lease_generation, "series.json", {
      x_values: t,
      x_key: "time_s",
      x_label: "t",
      x_unit: "s",
      channels: {
        mx: { unit: "1", values: goodCandMx },
        my: { unit: "1", values: refMy },
      },
    });
    const pendingGood = store.completeWorkerAttempt(claimGood.attempt_id, {
      worker_id: "w-cpu-1",
      lease_token: claimGood.lease_token,
      lease_generation: claimGood.lease_generation,
      status: "completed",
      resolved_profile: claimGood.requested_profile,
      target_execution_id: "exec_good",
      solver_completed: true,
      executed_commit_sha: "a".repeat(40),
      solver_duration_ms: 120,
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
      },
      telemetry: makeTelemetry(claimGood.requested_profile, "exec_good"),
    });
    assert.equal(pendingGood.run.verdict, "incomplete");

    const claimBad = store.claimNextAttempt({
      worker_id: "w-cpu-1",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(claimBad);
    uploadJsonArtifact(store, claimBad.attempt_id, "w-cpu-1", claimBad.lease_token, claimBad.lease_generation, "observables.json", {
      m_final_vec: [-0.96, 0.0001, 0.0],
    });
    uploadJsonArtifact(store, claimBad.attempt_id, "w-cpu-1", claimBad.lease_token, claimBad.lease_generation, "series.json", {
      x_values: t,
      x_key: "time_s",
      x_label: "t",
      x_unit: "s",
      channels: {
        mx: { unit: "1", values: goodCandMx },
        my: { unit: "1", values: badChiralityMy }, // opposite precession chirality!
      },
    });
    const pendingBad = store.completeWorkerAttempt(claimBad.attempt_id, {
      worker_id: "w-cpu-1",
      lease_token: claimBad.lease_token,
      lease_generation: claimBad.lease_generation,
      status: "completed",
      resolved_profile: claimBad.requested_profile,
      target_execution_id: "exec_bad",
      solver_completed: true,
      executed_commit_sha: "a".repeat(40),
      solver_duration_ms: 140,
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "cpu",
        precision: "double",
      },
      telemetry: makeTelemetry(claimBad.requested_profile, "exec_bad"),
    });
    assert.equal(pendingBad.run.verdict, "incomplete");

    // Now complete MuMax3 Oracle LAST
    const claimOracle = store.claimNextAttempt({
      worker_id: "w-mumax3-1",
      worker_type: "runner-solver",
      capabilities: ["python3", "gpu", "mumax3"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(claimOracle);
    uploadJsonArtifact(store, claimOracle.attempt_id, "w-mumax3-1", claimOracle.lease_token, claimOracle.lease_generation, "observables.json", {
      m_final_vec: [-0.96, 0.0, 0.0],
      mx_final: -0.96,
    });
    uploadJsonArtifact(store, claimOracle.attempt_id, "w-mumax3-1", claimOracle.lease_token, claimOracle.lease_generation, "series.json", {
      x_values: t,
      x_key: "time_s",
      x_label: "t",
      x_unit: "s",
      channels: {
        mx: { unit: "1", values: refMx },
        my: { unit: "1", values: refMy },
      },
    });
    const oracleDone = store.completeWorkerAttempt(claimOracle.attempt_id, {
      worker_id: "w-mumax3-1",
      lease_token: claimOracle.lease_token,
      lease_generation: claimOracle.lease_generation,
      status: "completed",
      resolved_profile: claimOracle.requested_profile,
      target_execution_id: "exec_oracle",
      solver_completed: true,
      executed_commit_sha: "a".repeat(40),
      solver_duration_ms: 95,
      resolved_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        oracle_version: "mumax3.10",
        gpu_arch: "sm_89",
        epilogue_version: "fmv-epilogue-v2",
      },
      telemetry: makeTelemetry(claimOracle.requested_profile, "exec_oracle", { isGpu: true }),
    });
    assert.equal(oracleDone.run.verdict, "passed");

    // Verify re-evaluation updated both candidate runs accurately!
    const refreshedGood = store.getRun(pendingGood.run.lab_run_id);
    const refreshedBad = store.getRun(pendingBad.run.lab_run_id);
    assert.equal(refreshedGood?.verdict, "passed");
    assert.equal(refreshedGood?.physics_verdict, "passed");
    assert.equal(refreshedBad?.verdict, "failed");
    assert.equal(refreshedBad?.physics_verdict, "failed");

    const campDetail = store.getCampaignDetail(campaign.campaign_id);
    assert.equal(campDetail?.physics_summary.passed, 2); // Oracle + FDM CPU Good
    assert.equal(campDetail?.physics_summary.failed, 1); // FEM CPU Bad Chirality
  } finally {
    cleanup();
  }
});

test("campaign sweep honors apply_on_sweep=finest_only, certifies convergence.order across sweep points, generalizes metricError, and sets target_order_p", () => {
  const { store, cleanup } = createTempHubStore();
  try {
    const commitSha = "c".repeat(40);
    const study = store.createScenarioDraft({
      scenario_id: "demag-sphere-convergence-v4",
      title: "Demag Sphere Analytic Convergence",
      goal: "Verify apply_on_sweep=finest_only and convergence.order certification without exchange_convergence hardcoding.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      study_family: "magnetostatics_analytic",
      evidence_tier: "legacy_compat",
      package_files: {
        "scenario.py": "print('sphere')\n",
      },
      steps: [{ step_id: "solve", action: "Solve demag sphere" }],
      assertions: [
        { assertion_id: "done", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "finest_edemag",
          step_id: "solve",
          kind: "numeric.close",
          apply_on_sweep: "finest_only",
          actual: { artifact: "observables.json", field: "e_demag_rel_err" },
          reference: { field: "e_demag_rel_err" },
          expected_value: 0,
          atol: 5e-4,
          rtol: 0,
          unit: "1",
        },
        {
          assertion_id: "demag_order_p2",
          step_id: "solve",
          kind: "convergence.order",
          metric: "h_demag_l2_err",
          min_order_p: 1.8,
          min_r2: 0.98,
          require_monotonic_tail: true,
        },
      ],
    });

    const campaign = store.createComparisonCampaign(study.scenario_id, {
      include_mumax3_oracle: false,
      target_commit: commitSha,
      sweep_param_name: "nx",
      sweep_param_unit: "cells",
      sweep_points: [
        { label: "8 cells", value: 8 },
        { label: "16 cells", value: 16 },
        { label: "32 cells", value: 32 },
        { label: "64 cells", value: 64 },
      ],
      variants: [
        {
          variant_id: "fem-cpu-order2",
          label: "FEM CPU Order 2",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fem-cpu-order2",
            discretization: "fem",
            device: "cpu",
            precision: "double",
          },
        },
        {
          variant_id: "fdm-cpu-plateau",
          label: "FDM CPU Plateau",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fdm-cpu-plateau",
            discretization: "fdm",
            device: "cpu",
            precision: "double",
          },
        },
      ],
    });

    // Order-2 errors: nx=8 -> 1.6e-2, nx=16 -> 4.0e-3, nx=32 -> 1.0e-3, nx=64 -> 8e-16 (noise floor!)
    // Note: coarse points nx=8,16,32 have e_demag_rel_err > 5e-4, which MUST pass because apply_on_sweep="finest_only"!
    const order2ByNx: Record<number, { hErr: number; eErr: number }> = {
      8: { hErr: 1.6e-2, eErr: 1.6e-2 },
      16: { hErr: 4.0e-3, eErr: 4.0e-3 },
      32: { hErr: 1.0e-3, eErr: 1.0e-3 },
      64: { hErr: 8.0e-16, eErr: 2.0e-4 },
    };
    const plateauByNx: Record<number, { hErr: number; eErr: number }> = {
      8: { hErr: 1.6e-2, eErr: 2.0e-4 },
      16: { hErr: 1.52e-2, eErr: 2.0e-4 },
      32: { hErr: 1.49e-2, eErr: 2.0e-4 },
      64: { hErr: 1.48e-2, eErr: 2.0e-4 },
    };

    const order2RunIds: string[] = [];
    const plateauRunIds: string[] = [];

    for (let stepIdx = 0; stepIdx < 8; stepIdx += 1) {
      const claim = store.claimNextAttempt({
        worker_id: "w-sweep",
        worker_type: "runner-solver",
        capabilities: ["python3", "cpu"],
        environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(claim);
      const nx = Number(claim.requested_solver_spec?.sweep_param_numeric);
      const variantId = claim.requested_solver_spec?.variant_id;
      const vals = variantId === "fem-cpu-order2" ? order2ByNx[nx]! : plateauByNx[nx]!;

      uploadJsonArtifact(store, claim.attempt_id, "w-sweep", claim.lease_token, claim.lease_generation, "observables.json", {
        h_demag_l2_err: vals.hErr,
        e_demag_rel_err: vals.eErr,
      });

      const done = store.completeWorkerAttempt(claim.attempt_id, {
        worker_id: "w-sweep",
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
        status: "completed",
        resolved_profile: claim.requested_profile,
        target_execution_id: `exec_${claim.attempt_id}`,
        solver_completed: true,
        executed_commit_sha: commitSha,
        solver_duration_ms: 60,
        resolved_solver_spec: {
          engine: "fullmag",
          discretization: variantId === "fem-cpu-order2" ? "fem" : "fdm",
          device: "cpu",
          precision: "double",
        },
        telemetry: makeTelemetry(claim.requested_profile, `exec_${claim.attempt_id}`),
      });

      if (variantId === "fem-cpu-order2") {
        order2RunIds.push(done.run.lab_run_id);
      } else {
        plateauRunIds.push(done.run.lab_run_id);
      }
    }

    // All 4 runs of fem-cpu-order2 must now be certified 'passed', and all 4 runs of fdm-cpu-plateau 'failed'!
    for (const runId of order2RunIds) {
      const r = store.getRun(runId);
      assert.equal(r?.verdict, "passed");
      assert.equal(r?.physics_verdict, "passed");
    }
    for (const runId of plateauRunIds) {
      const r = store.getRun(runId);
      assert.equal(r?.verdict, "failed");
      assert.equal(r?.physics_verdict, "failed");
    }

    // Verify getStudyConvergence generalizes metricError beyond exchange_convergence and exposes target_order_p = 1.8
    const conv = store.getStudyConvergence({
      scenarioId: study.scenario_id,
      campaignId: campaign.campaign_id,
      metricKey: "h_demag_l2_err",
    });
    assert.equal(conv.target_order_p, 1.8);
    assert.ok(conv.available_metrics.includes("h_demag_l2_err"));
    assert.equal(conv.series.length, 2);
  } finally {
    cleanup();
  }
});

test("perf.regression compares ms_per_step and VRAM strictly against prior passed baselines on the same (host_node_id, gpu_uuid)", () => {
  const { store, cleanup } = createTempHubStore();
  try {
    const gpuFast = "GPU-11111111-2222-3333-4444-555555555555";
    const gpuSlow = "GPU-99999999-8888-7777-6666-555555555555";

    const study = store.createScenarioDraft({
      scenario_id: "fdm-gpu-perf-guard",
      title: "FDM GPU Throughput & VRAM Regression Guard",
      goal: "Verify perf.regression isolates baselines strictly per (host_node_id, gpu_uuid).",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-fdm-gpu-fp64",
      evidence_tier: "legacy_compat",
      package_files: {
        "scenario.py": "print('perf')\n",
      },
      steps: [{ step_id: "solve", action: "Benchmark 100 steps" }],
      assertions: [
        { assertion_id: "done", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "perf_guard",
          step_id: "solve",
          kind: "perf.regression",
          ms_per_step_max_ratio: 1.2,
          vram_max_ratio: 1.2,
          require_same_gpu_uuid: true,
        },
      ],
    });

    const executeOnGpu = (params: {
      workerId: string;
      nodeId: string;
      gpuUuid: string;
      durationMs: number;
      stepCount: number;
      vramBytes: number;
    }) => {
      const enq = store.enqueueRun({
        scenario_id: study.scenario_id,
        requested_profile: "fullmag-fdm-gpu-fp64",
        requested_lane: "fdm_gpu",
        force_rerun: true,
      });
      const claim = store.claimNextAttempt({
        worker_id: params.workerId,
        worker_type: "runner-solver",
        node_id: params.nodeId,
        capabilities: ["python3", "gpu"],
        environment_ids: [enq.run.environment_id],
        gpu_devices: [{ uuid: params.gpuUuid, model: "NVIDIA Test GPU" }],
      });
      assert.ok(claim);

      uploadJsonArtifact(store, claim.attempt_id, params.workerId, claim.lease_token, claim.lease_generation, "observables.json", {
        step_count: params.stepCount,
      });

      return store.completeWorkerAttempt(claim.attempt_id, {
        worker_id: params.workerId,
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
        status: "completed",
        target_confirmed_stopped: true,
        resolved_profile: "fullmag-fdm-gpu-fp64",
        target_execution_id: `exec_${claim.attempt_id}`,
        solver_completed: true,
        solver_duration_ms: params.durationMs,
        execution_node_id: params.nodeId,
        confirmed_gpu_uuid: params.gpuUuid,
        confirmed_gpu_model: "NVIDIA Test GPU",
        resolved_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
          host_node_id: params.nodeId,
          gpu_uuid: params.gpuUuid,
        },
        telemetry: makeTelemetry("fullmag-fdm-gpu-fp64", `exec_${claim.attempt_id}`, {
          isGpu: true,
          gpuUuid: params.gpuUuid,
          vramBytes: params.vramBytes,
        }),
      });
    };

    // 1. Establish baseline on (node-a, gpuFast): 100 ms / 100 steps = 1.0 ms/step, 200 MiB VRAM
    const baseFast = executeOnGpu({
      workerId: "w-gpu-fast",
      nodeId: "node-a",
      gpuUuid: gpuFast,
      durationMs: 100,
      stepCount: 100,
      vramBytes: 200 * 1024 * 1024,
    });
    assert.equal(baseFast.run.verdict, "passed");

    // 2. Run on slower card (node-a, gpuSlow): 250 ms / 100 steps = 2.5 ms/step -> MUST NOT compare against gpuFast!
    const baseSlow = executeOnGpu({
      workerId: "w-gpu-slow",
      nodeId: "node-a",
      gpuUuid: gpuSlow,
      durationMs: 250,
      stepCount: 100,
      vramBytes: 200 * 1024 * 1024,
    });
    assert.equal(baseSlow.run.verdict, "passed");

    // 3. Regression on (node-a, gpuFast): 135 ms / 100 steps = 1.35 ms/step (> 1.20x of 1.0) -> FAILS!
    const regFast = executeOnGpu({
      workerId: "w-gpu-fast",
      nodeId: "node-a",
      gpuUuid: gpuFast,
      durationMs: 135,
      stepCount: 100,
      vramBytes: 200 * 1024 * 1024,
    });
    assert.equal(regFast.run.verdict, "failed");
    assert.equal(regFast.run.physics_verdict, "failed");

    // 4. Non-regressing run on (node-a, gpuSlow): 275 ms / 100 steps = 2.75 ms/step (1.10x <= 1.20x of 2.5) -> PASSES!
    const okSlow = executeOnGpu({
      workerId: "w-gpu-slow",
      nodeId: "node-a",
      gpuUuid: gpuSlow,
      durationMs: 275,
      stepCount: 100,
      vramBytes: 210 * 1024 * 1024,
    });
    assert.equal(okSlow.run.verdict, "passed");

    // 5. Step count from fullmag_execution.json (without observables.json) is parsed BEFORE deferredPerfAssertions!
    const enqExecManifest = store.enqueueRun({
      scenario_id: study.scenario_id,
      requested_profile: "fullmag-fdm-gpu-fp64",
      requested_lane: "fdm_gpu",
      force_rerun: true,
    });
    const claimExecManifest = store.claimNextAttempt({
      worker_id: "w-gpu-manifest",
      worker_type: "runner-solver",
      node_id: "node-a",
      capabilities: ["python3", "gpu"],
      environment_ids: [enqExecManifest.run.environment_id],
      gpu_devices: [{ uuid: gpuFast, model: "NVIDIA Test GPU" }],
    });
    assert.ok(claimExecManifest);
    uploadJsonArtifact(
      store,
      claimExecManifest.attempt_id,
      "w-gpu-manifest",
      claimExecManifest.lease_token,
      claimExecManifest.lease_generation,
      "fullmag_execution.json",
      {
        fem_gpu_receipt: {
          execution_class: "device_resident",
          resolved_host_operator_mask: 0,
          executed_host_operator_mask: 0,
          fallback_count: 0,
          hot_loop_compute_h2d_bytes: 0,
          hot_loop_compute_d2h_bytes: 0,
          accounting_valid: true,
          accepted_step_count: 100,
        },
      },
    );
    const doneExecManifest = store.completeWorkerAttempt(claimExecManifest.attempt_id, {
      worker_id: "w-gpu-manifest",
      lease_token: claimExecManifest.lease_token,
      lease_generation: claimExecManifest.lease_generation,
      status: "completed",
      target_confirmed_stopped: true,
      resolved_profile: "fullmag-fdm-gpu-fp64",
      target_execution_id: `exec_${claimExecManifest.attempt_id}`,
      solver_completed: true,
      solver_duration_ms: 140, // 1.40 ms/step > 1.20x of 1.0 ms/step on (node-a, gpuFast) -> FAILS!
      execution_node_id: "node-a",
      confirmed_gpu_uuid: gpuFast,
      confirmed_gpu_model: "NVIDIA Test GPU",
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "gpu",
        precision: "double",
        host_node_id: "node-a",
        gpu_uuid: gpuFast,
      },
      telemetry: makeTelemetry("fullmag-fdm-gpu-fp64", `exec_${claimExecManifest.attempt_id}`, {
        isGpu: true,
        gpuUuid: gpuFast,
        vramBytes: 200 * 1024 * 1024,
      }),
    });
    assert.equal(doneExecManifest.run.verdict, "failed");

    // 6. Missing host_node_id (attempt with null allocated_node_id and no execution_node_id/host_node_id) fails closed (incomplete)!
    const enqNoNode = store.enqueueRun({
      scenario_id: study.scenario_id,
      requested_profile: "fullmag-fdm-gpu-fp64",
      requested_lane: "fdm_gpu",
      force_rerun: true,
    });
    const claimNoNode = store.claimNextAttempt({
      worker_id: "w-gpu-nonode",
      worker_type: "runner-solver",
      capabilities: ["python3", "gpu"],
      environment_ids: [enqNoNode.run.environment_id],
      gpu_devices: [{ uuid: gpuFast, model: "NVIDIA Test GPU" }],
    });
    assert.ok(claimNoNode);
    (store as unknown as { db: { prepare: (sql: string) => { run: (...args: unknown[]) => void } } }).db
      .prepare("UPDATE run_attempts SET allocated_node_id = NULL WHERE attempt_id = ?")
      .run(claimNoNode.attempt_id);
    uploadJsonArtifact(
      store,
      claimNoNode.attempt_id,
      "w-gpu-nonode",
      claimNoNode.lease_token,
      claimNoNode.lease_generation,
      "observables.json",
      { step_count: 100 },
    );
    const doneNoNode = store.completeWorkerAttempt(claimNoNode.attempt_id, {
      worker_id: "w-gpu-nonode",
      lease_token: claimNoNode.lease_token,
      lease_generation: claimNoNode.lease_generation,
      status: "completed",
      target_confirmed_stopped: true,
      resolved_profile: "fullmag-fdm-gpu-fp64",
      target_execution_id: `exec_${claimNoNode.attempt_id}`,
      solver_completed: true,
      solver_duration_ms: 100,
      confirmed_gpu_uuid: gpuFast,
      confirmed_gpu_model: "NVIDIA Test GPU",
      resolved_solver_spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "gpu",
        precision: "double",
        gpu_uuid: gpuFast,
      },
      telemetry: makeTelemetry("fullmag-fdm-gpu-fp64", `exec_${claimNoNode.attempt_id}`, {
        isGpu: true,
        gpuUuid: gpuFast,
        vramBytes: 200 * 1024 * 1024,
      }),
    });
    assert.equal(doneNoNode.run.verdict, "incomplete");
    assert.ok(
      doneNoNode.result?.verification_reasons.includes("MISSING_HOST_NODE_ID:perf_guard"),
      `expected MISSING_HOST_NODE_ID:perf_guard in ${JSON.stringify(doneNoNode.result?.verification_reasons)}`,
    );
  } finally {
    cleanup();
  }
});

test("Fix Round 1 #2 & #4: store wires E_scale = mu0 * Ms^2 * V_mag on unit='J' tolerance_profile and fails closed when any convergence.order sweep sibling diverges or fails", () => {
  const { store, cleanup } = createTempHubStore();
  try {
    // Part A: E_scale = mu0 * Ms^2 * V_mag on unit="J" with tolerance_profile="fdm_vs_mumax3_fp32"
    const energyStudy = store.createScenarioDraft({
      scenario_id: "v4-energy-scale-profile",
      title: "Micromagnetic Energy Scale Profile Certification",
      goal: "Ensure unit='J' tolerance_profile uses mu0 * Ms^2 * V_mag rather than 1.0 J.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      evidence_tier: "legacy_compat",
      package_files: { "scenario.py": "print('energy')\n" },
      steps: [{ step_id: "solve", action: "Compute energy" }],
      assertions: [
        { assertion_id: "done", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "e_tot_close",
          step_id: "solve",
          kind: "numeric.close",
          tolerance_profile: "fdm_vs_mumax3_fp32",
          actual: { artifact: "observables.json", field: "e_total_j" },
          reference: { field: "e_total_j" },
          expected_value: -1.50e-16,
          atol: 0,
          rtol: 0,
          unit: "J",
        },
      ],
    });

    const runEnergyAttempt = (eActualJ: number, withSeriesModel: boolean) => {
      const enq = store.enqueueRun({ scenario_id: energyStudy.scenario_id, force_rerun: true });
      const claim = store.claimNextAttempt({
        worker_id: "w-es-1",
        worker_type: "runner-solver",
        capabilities: ["python3", "cpu"],
        environment_ids: [enq.run.environment_id],
      });
      assert.ok(claim);
      uploadJsonArtifact(store, claim.attempt_id, "w-es-1", claim.lease_token, claim.lease_generation, "observables.json", {
        e_total_j: eActualJ,
      });
      if (withSeriesModel) {
        uploadJsonArtifact(store, claim.attempt_id, "w-es-1", claim.lease_token, claim.lease_generation, "series.json", {
          x_values: [0, 1e-9],
          x_unit: "s",
          channels: { mx: { unit: "1", values: [1, 1] } },
          stage_boundaries: [
            {
              stage_id: "relax",
              start: { time: 0, e_total: -1.50e-16 },
              end: { time: 1e-9, e_total: eActualJ },
              model: {
                alpha: 0.02,
                ms_max_a_per_m: 8.0e5,
                v_mag_m3: 500e-9 * 125e-9 * 3e-9, // E_scale = mu0 * Ms^2 * V_mag ~= 1.508e-16 J
              },
            },
          ],
        });
      }
      return store.completeWorkerAttempt(claim.attempt_id, {
        worker_id: "w-es-1",
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
        status: "completed",
        resolved_profile: "fullmag-solver-cpu",
        target_execution_id: `exec_${claim.attempt_id}`,
        solver_completed: true,
        solver_duration_ms: 40,
        resolved_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "cpu",
          precision: "double",
        },
        telemetry: makeTelemetry("fullmag-solver-cpu", `exec_${claim.attempt_id}`),
      });
    };

    // 1. Broken micromagnetic energy (-1.40e-16 J vs -1.50e-16 J = 1e-17 J error) MUST FAIL (not pass under 5e-4 J)!
    const brokenE = runEnergyAttempt(-1.40e-16, true);
    assert.equal(brokenE.run.verdict, "failed");

    // 2. Accurate micromagnetic energy (-1.5000003e-16 J vs -1.50e-16 J = 3e-23 J error) PASSES!
    const goodE = runEnergyAttempt(-1.5000003e-16, true);
    assert.equal(goodE.run.verdict, "passed");

    // 3. Missing energy scale metadata on unit="J" tolerance_profile MUST FAIL CLOSED (never default to 1.0 J)!
    const noScaleE = runEnergyAttempt(-1.40e-16, false);
    assert.notEqual(noScaleE.run.verdict, "passed");

    // Part B: 4-grid convergence.order sweep where finest point nx=64 finishes LAST with fidelity_status="diverged"
    const sweepStudy = store.createScenarioDraft({
      scenario_id: "v4-sweep-diverged-finest",
      title: "Sweep Diverged Finest Grid Fail-Closed",
      goal: "Ensure diverged finest sweep point neither strands siblings in SWEEP_PENDING nor passes on 3 coarse grids.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      evidence_tier: "legacy_compat",
      package_files: { "scenario.py": "print('sweep')\n" },
      steps: [{ step_id: "solve", action: "Sweep" }],
      assertions: [
        { assertion_id: "done", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "conv_p2",
          step_id: "solve",
          kind: "convergence.order",
          metric: "l2_err",
          min_order_p: 1.8,
          min_r2: 0.98,
        },
      ],
    });

    const camp = store.createComparisonCampaign(sweepStudy.scenario_id, {
      include_mumax3_oracle: false,
      target_commit: "d".repeat(40),
      sweep_param_name: "nx",
      sweep_param_unit: "cells",
      sweep_points: [
        { label: "8", value: 8 },
        { label: "16", value: 16 },
        { label: "32", value: 32 },
        { label: "64", value: 64 },
      ],
      variants: [
        {
          variant_id: "fem-cpu",
          label: "FEM CPU",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fem-cpu",
            discretization: "fem",
            device: "cpu",
            precision: "double",
          },
        },
      ],
    });

    const errByNx: Record<number, number> = { 8: 1.6e-2, 16: 4.0e-3, 32: 1.0e-3, 64: 2.5e-4 };
    // Claim and complete sequentially (CPU environment reservation is exclusive per active attempt):
    // nx=8, 16, 32 complete cleanly -> start in SWEEP_PENDING ('incomplete'); nx=64 completes LAST with fidelity_status='diverged'!
    for (let i = 0; i < 4; i += 1) {
      const c = store.claimNextAttempt({
        worker_id: "w-sw-seq",
        worker_type: "runner-solver",
        capabilities: ["python3", "cpu"],
        environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(c);
      const nx = Number(c.requested_solver_spec?.sweep_param_numeric);
      uploadJsonArtifact(store, c.attempt_id, "w-sw-seq", c.lease_token, c.lease_generation, "observables.json", {
        l2_err: errByNx[nx],
      });
      const isFinestDiverged = nx === 64;
      const res = store.completeWorkerAttempt(c.attempt_id, {
        worker_id: "w-sw-seq",
        lease_token: c.lease_token,
        lease_generation: c.lease_generation,
        status: "completed",
        ...(isFinestDiverged ? { fidelity_status: "diverged" as const } : {}),
        resolved_profile: c.requested_profile,
        target_execution_id: `exec_${c.attempt_id}`,
        solver_completed: true,
        executed_commit_sha: "d".repeat(40),
        solver_duration_ms: 50,
        resolved_solver_spec: {
          engine: "fullmag",
          discretization: "fem",
          device: "cpu",
          precision: "double",
        },
        telemetry: makeTelemetry(c.requested_profile, `exec_${c.attempt_id}`),
      });
      if (!isFinestDiverged) {
        assert.equal(res.run.verdict, "incomplete");
      } else {
        assert.equal(res.run.verdict, "failed");
      }
    }

    // None of the 4 runs may be 'passed' OR stranded in 'SWEEP_PENDING'!
    const refreshedCamp = store.getCampaignDetail(camp.campaign_id);
    assert.ok(refreshedCamp);
    for (const runId of refreshedCamp.run_ids) {
      const r = store.getRun(runId);
      assert.equal(r?.verdict, "failed", `expected run ${runId} to settle to failed when nx=64 diverged, got ${r?.verdict}`);
      const latestAtt = r?.attempts[r.attempts.length - 1];
      const hasSweepPending = (latestAtt?.result?.verification_reasons ?? []).some((x) =>
        x.startsWith("SWEEP_PENDING:"),
      );
      assert.equal(hasSweepPending, false, `run ${runId} must not remain stranded in SWEEP_PENDING`);
    }
  } finally {
    cleanup();
  }
});

test("preThreePart rejects final sweep convergence.order evidence on fidelity_diagnostics block or energy ratio failure, and reconcileAttempt settles sibling SWEEP_PENDING runs", () => {
  const { store, cleanup } = createTempHubStore();
  try {
    store.registerWorker({
      worker_id: "w-sw-min2",
      worker_type: "runner-solver",
      host: "local",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });

    // Part A: Version with blocking fidelity_diagnostics — final sweep point's convergence.order
    // evidence row itself must NOT remain passed=true!
    const blockedStudy = store.createScenarioDraft({
      scenario_id: "sweep-fidelity-diag-block-min2",
      title: "Sweep Fidelity Diagnostics Block on Final Point",
      goal: "Ensure preThreePart incorporates fidelity_diagnostics before writing final convergence.order evidence.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      catalog_tier: "release_gate",
      evidence_tier: "legacy_compat",
      fidelity_diagnostics: [
        {
          code: "UNTRANSLATED_CUSTOM_EXTENSION",
          severity: "diverged",
          message: "Untranslated custom extension blocks strict parity.",
        },
      ],
      steps: [{ step_id: "s1", action: "Run" }],
      assertions: [
        {
          assertion_id: "conv_p2_blocked",
          step_id: "s1",
          kind: "convergence.order",
          metric: "l2_err",
          min_order_p: 1.8,
          min_r2: 0.98,
        },
      ],
      package_files: { "scenario.py": "print('ok')\n" },
    });

    const campA = store.createComparisonCampaign(blockedStudy.scenario_id, {
      include_mumax3_oracle: false,
      target_commit: "e".repeat(40),
      sweep_param_name: "nx",
      sweep_param_unit: "cells",
      sweep_points: [
        { label: "8", value: 8 },
        { label: "16", value: 16 },
        { label: "32", value: 32 },
      ],
      variants: [
        {
          variant_id: "fem-cpu",
          label: "FEM CPU",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fem-cpu",
            discretization: "fem",
            device: "cpu",
            precision: "double",
          },
        },
      ],
    });

    const errByNx: Record<number, number> = { 8: 1.6e-2, 16: 4.0e-3, 32: 1.0e-3 };
    let finestRunId = "";
    for (let i = 0; i < 3; i += 1) {
      const c = store.claimNextAttempt({
        worker_id: "w-sw-min2",
        worker_type: "runner-solver",
        capabilities: ["python3", "cpu"],
        environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(c);
      const nx = Number(c.requested_solver_spec?.sweep_param_numeric);
      if (nx === 32) finestRunId = c.lab_run_id;
      uploadJsonArtifact(store, c.attempt_id, "w-sw-min2", c.lease_token, c.lease_generation, "observables.json", {
        l2_err: errByNx[nx],
      });
      store.completeWorkerAttempt(c.attempt_id, {
        worker_id: "w-sw-min2",
        lease_token: c.lease_token,
        lease_generation: c.lease_generation,
        status: "completed",
        resolved_profile: c.requested_profile,
        target_execution_id: `exec_${c.attempt_id}`,
        solver_completed: true,
        executed_commit_sha: "e".repeat(40),
        solver_duration_ms: 50,
        resolved_solver_spec: {
          engine: "fullmag",
          discretization: "fem",
          device: "cpu",
          precision: "double",
        },
        telemetry: makeTelemetry(c.requested_profile, `exec_${c.attempt_id}`),
      });
    }
    const finestRun = store.getRun(finestRunId);
    assert.ok(finestRun);
    const finestConvEv = finestRun.attempts[0]?.evidence.find((e) => e.assertion_id === "conv_p2_blocked");
    assert.ok(finestConvEv, "Expected convergence.order evidence row on final sweep point");
    assert.equal(
      finestConvEv.passed,
      false,
      `Expected final sweep point convergence.order evidence passed=false when blocked by fidelity_diagnostics, got ${JSON.stringify(finestConvEv)}`,
    );
    assert.ok(campA.campaign_id);

    // Part B: reconcileAttempt on an expired sweep point must trigger reevaluatePendingParityForCampaignsInternal(..., false)
    // so completed sibling sweep points settle out of SWEEP_PENDING!
    const cleanStudy = store.createScenarioDraft({
      scenario_id: "sweep-reconcile-settles-pending-min2",
      title: "Sweep Reconcile Settles Pending Sibling Points",
      goal: "Verify reconcileAttempt re-evaluates sibling SWEEP_PENDING runs.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      evidence_tier: "legacy_compat",
      steps: [{ step_id: "s1", action: "Run" }],
      assertions: [
        {
          assertion_id: "conv_p2_reconcile",
          step_id: "s1",
          kind: "convergence.order",
          metric: "l2_err",
          min_order_p: 1.8,
          min_r2: 0.98,
        },
      ],
      package_files: { "scenario.py": "print('ok')\n" },
    });

    const campB = store.createComparisonCampaign(cleanStudy.scenario_id, {
      include_mumax3_oracle: false,
      target_commit: "f".repeat(40),
      sweep_param_name: "nx",
      sweep_param_unit: "cells",
      sweep_points: [
        { label: "8", value: 8 },
        { label: "16", value: 16 },
        { label: "32", value: 32 },
      ],
      variants: [
        {
          variant_id: "fem-cpu",
          label: "FEM CPU",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fem-cpu",
            discretization: "fem",
            device: "cpu",
            precision: "double",
          },
        },
      ],
    });

    // Complete nx=8 and nx=16 cleanly (both enter SWEEP_PENDING)
    const completedSiblings: string[] = [];
    for (let i = 0; i < 2; i += 1) {
      const c = store.claimNextAttempt({
        worker_id: "w-sw-min2",
        worker_type: "runner-solver",
        capabilities: ["python3", "cpu"],
        environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(c);
      completedSiblings.push(c.lab_run_id);
      const nx = Number(c.requested_solver_spec?.sweep_param_numeric);
      uploadJsonArtifact(store, c.attempt_id, "w-sw-min2", c.lease_token, c.lease_generation, "observables.json", {
        l2_err: errByNx[nx],
      });
      const done = store.completeWorkerAttempt(c.attempt_id, {
        worker_id: "w-sw-min2",
        lease_token: c.lease_token,
        lease_generation: c.lease_generation,
        status: "completed",
        resolved_profile: c.requested_profile,
        target_execution_id: `exec_${c.attempt_id}`,
        solver_completed: true,
        executed_commit_sha: "f".repeat(40),
        solver_duration_ms: 50,
        resolved_solver_spec: {
          engine: "fullmag",
          discretization: "fem",
          device: "cpu",
          precision: "double",
        },
        telemetry: makeTelemetry(c.requested_profile, `exec_${c.attempt_id}`),
      });
      assert.equal(done.run.verdict, "incomplete");
    }

    // Claim nx=32 with lease_ttl_s=15, force lease expiry into reconciling, then reconcileAttempt!
    const hungClaim = store.claimNextAttempt({
      worker_id: "w-sw-min2",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
      lease_ttl_s: 15,
    });
    assert.ok(hungClaim);
    // Advance lease_expires_at into the past so reconcileAttempt transitions it cleanly
    (store as unknown as { db: { prepare: (sql: string) => { run: (...args: unknown[]) => unknown } } }).db
      .prepare("UPDATE run_attempts SET lease_expires_at = '2000-01-01T00:00:00.000Z' WHERE attempt_id = ?")
      .run(hungClaim.attempt_id);

    store.reconcileAttempt(hungClaim.attempt_id, {
      confirmed_target_state: "stopped",
      actor: "operator",
      actor_role: "operator",
      note: "Worker hung during sweep point nx=32",
    });

    for (const sibId of completedSiblings) {
      const sibRun = store.getRun(sibId);
      assert.ok(sibRun);
      const reasons = sibRun.attempts[0]?.result?.verification_reasons ?? [];
      assert.equal(
        reasons.some((r) => r.startsWith("SWEEP_PENDING:")),
        false,
        `Sibling run ${sibId} in campaign ${campB.campaign_id} remained stranded in SWEEP_PENDING after reconcileAttempt: ${JSON.stringify(reasons)}`,
      );
    }
  } finally {
    cleanup();
  }
});

test("claimNextAttempt gates non-baseline campaign runs on cold-cache oracle_mumax3 and baseline_variant field3d.close until baseline_run_id is terminal, and bypasses gate on warm lookupOracleCache hit", () => {
  const { store, cleanup } = createTempHubStore();
  try {
    // 1. Cold-cache oracle_mumax3 campaign with field3d.close
    const mx3Text = "SetGridsize(8, 8, 8)\nSetCellsize(2e-9, 2e-9, 2e-9)\nRelax()\n";
    const oracleStudy = store.createScenarioDraft({
      scenario_id: "field3d-oracle-gate-study",
      title: "Field3D Oracle Ordering Gate",
      goal: "Prevent cold-cache MISSING_FIELD3D_REPORT race between CPU worker and MuMax3 Oracle.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-gpu",
      source_kind: "mx3",
      evidence_tier: "legacy_compat",
      package_files: {
        "scenario.py": "print('fullmag')\n",
        "reference.mx3": mx3Text,
      },
      steps: [{ step_id: "solve", action: "Relax" }],
      assertions: [
        { assertion_id: "ok", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "f3d_oracle",
          step_id: "solve",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "oracle_mumax3",
          invariance: "none",
          max_rel_l2_interior: 0.02,
        },
      ],
    });

    const campCold = store.createComparisonCampaign(oracleStudy.scenario_id, {
      include_mumax3_oracle: true,
      target_commit: "1".repeat(40),
      force_rerun: true,
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fdm-cpu-fp64",
            discretization: "fdm",
            device: "cpu",
            precision: "double",
          },
        },
      ],
    });
    assert.ok(campCold.baseline_run_id, "Expected MuMax3 Oracle baseline_run_id");

    // While MuMax3 Oracle is queued (cold cache), CPU worker MUST NOT claim Fullmag variant!
    const prematureCpuClaim = store.claimNextAttempt({
      worker_id: "w-cpu-fast",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver", "env-fullmag-solver-gpu"],
    });
    assert.equal(
      prematureCpuClaim,
      null,
      "Fullmag variant must wait while cold-cache MuMax3 Oracle baseline_run_id is queued",
    );

    const fmColdRunId = campCold.run_ids.find((id) => id !== campCold.baseline_run_id)!;
    const fmQueuedRun = store.getRun(fmColdRunId);
    assert.equal(
      fmQueuedRun?.attempts[0]?.wait_reason,
      "waiting_for_campaign_3d_baseline",
      `Expected wait_reason='waiting_for_campaign_3d_baseline', got ${fmQueuedRun?.attempts[0]?.wait_reason}`,
    );

    // MuMax3 Oracle worker CAN claim the baseline attempt immediately (no deadlock!)
    const oracleClaim = store.claimNextAttempt({
      worker_id: "w-oracle-gpu",
      worker_type: "runner-solver",
      capabilities: ["python3", "gpu", "mumax3", "nvidia-telemetry"],
      environment_ids: ["env-mumax3-oracle"],
    });
    assert.ok(oracleClaim, "MuMax3 Oracle baseline must be claimable");
    assert.equal(oracleClaim.lab_run_id, campCold.baseline_run_id);
    assert.equal(oracleClaim.is_campaign_baseline, true);

    // While MuMax3 Oracle is running, CPU worker STILL waits
    const whileRunningClaim = store.claimNextAttempt({
      worker_id: "w-cpu-fast",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver", "env-fullmag-solver-gpu"],
    });
    assert.equal(whileRunningClaim, null);

    // Complete MuMax3 Oracle with observables.json + final_m.ovf (populates attested oracle_result_cache!)
    uploadJsonArtifact(
      store,
      oracleClaim.attempt_id,
      "w-oracle-gpu",
      oracleClaim.lease_token,
      oracleClaim.lease_generation,
      "observables.json",
      { mx_final: 0.0, my_final: 0.0, mz_final: 0.98 },
    );
    store.uploadAttemptArtifact(oracleClaim.attempt_id, {
      worker_id: "w-oracle-gpu",
      lease_token: oracleClaim.lease_token,
      lease_generation: oracleClaim.lease_generation,
      relative_path: "final_m.ovf",
      content_type: "application/octet-stream",
      content_base64: Buffer.from("# OOMMF OVF 2.0\n# cached oracle OVF\n", "utf8").toString("base64"),
    });
    const oracleCompleted = store.completeAttempt(oracleClaim.attempt_id, {
      worker_id: "w-oracle-gpu",
      lease_token: oracleClaim.lease_token,
      lease_generation: oracleClaim.lease_generation,
      status: "completed",
      resolved_profile: "mumax3-cuda-fp32",
      target_execution_id: "mumax3-gate-exec-1",
      solver_completed: true,
      solver_duration_ms: 120,
      confirmed_gpu_uuid: "GPU-11112222-3333-4444-5555-666677778888",
      fidelity_checks: [
        {
          check_id: "MUMAX3_PROCESS_GPU_ATTESTATION",
          label: "GPU attestation",
          expected: "GPU-11112222-3333-4444-5555-666677778888",
          observed: "GPU-11112222-3333-4444-5555-666677778888",
          passed: true,
          severity: "error",
        },
      ],
      resolved_solver_spec: {
        engine: "mumax3",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        oracle_version: "mumax3.10",
        gpu_uuid: "GPU-11112222-3333-4444-5555-666677778888",
        gpu_name: "RTX 4090",
        epilogue_version: "fmv-epilogue-v2",
      },
      telemetry: makeTelemetry("mumax3-cuda-fp32", "mumax3-gate-exec-1", { isGpu: true }),
    });
    assert.equal(oracleCompleted.status, "completed");

    // Now that baseline_run_id is terminal, CPU worker claims Fullmag run immediately and wait_reason is cleared!
    const unlockedCpuClaim = store.claimNextAttempt({
      worker_id: "w-cpu-fast",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver", "env-fullmag-solver-gpu"],
    });
    assert.ok(unlockedCpuClaim, "Fullmag variant must unlock once baseline_run_id reaches terminal status");
    assert.equal(unlockedCpuClaim.lab_run_id, fmColdRunId);
    assert.equal(unlockedCpuClaim.is_campaign_baseline, false);
    assert.equal(unlockedCpuClaim.campaign_baseline_run_id, campCold.baseline_run_id);
    assert.equal(store.getRun(fmColdRunId)?.attempts[0]?.wait_reason, null);
    store.completeWorkerAttempt(unlockedCpuClaim.attempt_id, {
      worker_id: "w-cpu-fast",
      lease_token: unlockedCpuClaim.lease_token,
      lease_generation: unlockedCpuClaim.lease_generation,
      status: "failed",
      verdict: "failed",
      target_execution_id: "fm-cold-done",
    });

    // 2. Warm Oracle cache (mumax3_force_rerun=true creates a new queued Oracle run, while lookupOracleCache ALREADY hits!)
    const campWarm = store.createComparisonCampaign(oracleStudy.scenario_id, {
      include_mumax3_oracle: true,
      mumax3_force_rerun: true,
      force_rerun: true,
      target_commit: "2".repeat(40),
      variants: [
        {
          variant_id: "fdm-cpu-fp64",
          label: "FDM CPU FP64",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fdm-cpu-fp64",
            discretization: "fdm",
            device: "cpu",
            precision: "double",
          },
        },
      ],
    });
    const warmCpuClaim = store.claimNextAttempt({
      worker_id: "w-cpu-fast",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver", "env-fullmag-solver-gpu"],
    });
    assert.ok(
      warmCpuClaim,
      "Expected warm lookupOracleCache hit with disk-verified final_m.ovf to allow immediate Fullmag claim",
    );
    assert.notEqual(warmCpuClaim.lab_run_id, campWarm.baseline_run_id);
    store.completeWorkerAttempt(warmCpuClaim.attempt_id, {
      worker_id: "w-cpu-fast",
      lease_token: warmCpuClaim.lease_token,
      lease_generation: warmCpuClaim.lease_generation,
      status: "failed",
      verdict: "failed",
      target_execution_id: "fm-warm-done",
    });

    // 3. baseline_variant campaign ordering (even when baseline_variant_id is enqueued SECOND after candidate!)
    const bvStudy = store.createScenarioDraft({
      scenario_id: "field3d-baseline-variant-gate-study",
      title: "Field3D Baseline Variant Ordering Gate",
      goal: "Verify baseline_variant ordering gate and ClaimedAttempt baseline metadata.",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-cpu",
      evidence_tier: "legacy_compat",
      package_files: { "scenario.py": "print('bv')\n" },
      steps: [{ step_id: "solve", action: "Solve" }],
      assertions: [
        { assertion_id: "ok", step_id: "solve", kind: "solver.completed" },
        {
          assertion_id: "f3d_bv",
          step_id: "solve",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "baseline_variant",
          baseline_variant_id: "fem-cpu-ref",
          invariance: "none",
          max_rel_l2_interior: 0.02,
        },
      ],
    });
    const campBv = store.createComparisonCampaign(bvStudy.scenario_id, {
      include_mumax3_oracle: false,
      force_rerun: true,
      target_commit: "3".repeat(40),
      variants: [
        {
          variant_id: "fdm-cpu-cand",
          label: "FDM CPU Candidate (enqueued first)",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fdm-cpu-cand",
            discretization: "fdm",
            device: "cpu",
            precision: "double",
          },
        },
        {
          variant_id: "fem-cpu-ref",
          label: "FEM CPU Baseline (enqueued second)",
          enabled: true,
          spec: {
            engine: "fullmag",
            variant_id: "fem-cpu-ref",
            discretization: "fem",
            device: "cpu",
            precision: "double",
          },
        },
      ],
    });

    // First claim MUST skip fdm-cpu-cand (marking wait_reason='waiting_for_campaign_3d_baseline') and hand out fem-cpu-ref!
    const firstBvClaim = store.claimNextAttempt({
      worker_id: "w-cpu-fast",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(firstBvClaim, "Expected baseline_variant run fem-cpu-ref to be claimed first without deadlock");
    assert.equal(firstBvClaim.requested_solver_spec?.variant_id, "fem-cpu-ref");
    assert.equal(firstBvClaim.is_campaign_baseline, true);
    assert.equal(firstBvClaim.campaign_baseline_run_id, firstBvClaim.lab_run_id);

    const candRunId = campBv.run_ids.find((id) => id !== firstBvClaim.lab_run_id)!;
    assert.equal(
      store.getRun(candRunId)?.attempts[0]?.wait_reason,
      "waiting_for_campaign_3d_baseline",
    );

    // Complete baseline fem-cpu-ref -> second claim now unlocks fdm-cpu-cand with campaign_baseline_run_id = fem-cpu-ref's run!
    store.completeWorkerAttempt(firstBvClaim.attempt_id, {
      worker_id: "w-cpu-fast",
      lease_token: firstBvClaim.lease_token,
      lease_generation: firstBvClaim.lease_generation,
      status: "completed",
      resolved_profile: firstBvClaim.requested_profile,
      target_execution_id: "bv-ref-exec",
      solver_completed: true,
      executed_commit_sha: "3".repeat(40),
      solver_duration_ms: 40,
      resolved_solver_spec: {
        engine: "fullmag",
        variant_id: "fem-cpu-ref",
        discretization: "fem",
        device: "cpu",
        precision: "double",
      },
      telemetry: makeTelemetry(firstBvClaim.requested_profile, "bv-ref-exec"),
    });

    const secondBvClaim = store.claimNextAttempt({
      worker_id: "w-cpu-fast",
      worker_type: "runner-solver",
      capabilities: ["python3", "cpu"],
      environment_ids: ["env-fullmag-solver"],
    });
    assert.ok(secondBvClaim, "Candidate run fdm-cpu-cand must unlock after baseline fem-cpu-ref finishes");
    assert.equal(secondBvClaim.requested_solver_spec?.variant_id, "fdm-cpu-cand");
    assert.equal(secondBvClaim.is_campaign_baseline, false);
    assert.equal(secondBvClaim.campaign_baseline_run_id, firstBvClaim.lab_run_id);
  } finally {
    cleanup();
  }
});

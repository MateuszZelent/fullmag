import assert from "node:assert/strict";
import test from "node:test";

import {
  canonicalizeScenarioYaml,
  hasOracleParityAssertions,
  parseScenarioManifestYaml,
  validateScenarioDraftInput,
  type FdmGpuExecutionReceiptV2,
  type FemDemagFormulation,
  type FemGpuExecutionReceiptV1,
  type FidelityStatusKind,
  type Field3dInvarianceKind,
  type ImporterDiagnosticItem,
  type Mx3ValidBridgeOutput,
  type RelaxationAlgorithmKind,
  type RunAttemptRecord,
  type StageProvenanceRecord,
  type ToleranceProfileId,
  type WorkerCompleteRequest,
} from "../dist/index.js";

test("validates all 7 v4 physics assertion kinds and blocked_by_fidelity status", () => {
  const status: FidelityStatusKind = "blocked_by_fidelity";
  assert.equal(status, "blocked_by_fidelity");

  const yaml = `
schema_version: testlab/scenario-v1
scenario_id: sp4-v4-contract-check
title: SP4 4-Lane Contract Check
mode: solver
entrypoint: scenario.py
assertions:
  - assertion_id: m_norm_l2
    kind: numeric.close
    norm: l2
    tolerance_profile: same_disc_fp64_cpu_gpu
    apply_on_sweep: finest_only
    actual: { artifact: observables.json, field: m_final_vec }
    expected_value: [0.0, 0.0, 1.0]
    unit: "1"
    atol: 1.0e-11
  - assertion_id: mx_trajectory
    kind: series.close
    metric: mx
    unit: "1"
    baseline_source: oracle_mumax3
    max_rel_l2: 0.015
    max_linf: 0.05
    max_lag_s: 1.5e-11
    max_switch_time_err_s: 2.0e-11
  - assertion_id: s_state_field3d
    kind: field3d.close
    quantity: m
    baseline_source: oracle_mumax3
    invariance: collective_shift
    max_rel_l2_global: 0.02
    max_rel_l2_interior: 0.008
    max_linf_interior: 0.03
    max_core_shift_nm: 1.5
  - assertion_id: spatial_order
    kind: convergence.order
    metric: l2_error
    min_order_p: 1.8
    min_r2: 0.98
    require_monotonic_tail: true
  - assertion_id: fmr_kittel
    kind: spectrum.peaks
    artifact: spectrum.json
    max_freq_err_ghz: 0.05
    max_fwhm_rel_err: 0.08
  - assertion_id: loop_coercivity
    kind: hysteresis.metrics
    artifact: hysteresis.json
    hc_expected_t: 0.045
    hc_atol_t: 0.002
    mr_expected: 0.92
    mr_atol: 0.02
  - assertion_id: thermal_boltzmann
    kind: stochastic.ensemble
    artifact: ensemble_summary.json
    confidence_level: 0.99
    max_ks_stat: 0.06
  - assertion_id: step_throughput
    kind: perf.regression
    ms_per_step_max_ratio: 1.20
    vram_max_ratio: 1.20
`;
  const manifest = parseScenarioManifestYaml(yaml);
  assert.equal(manifest.mode, "solver_headless");
  assert.equal(manifest.steps.length, 1);
  assert.equal(manifest.steps[0]?.step_id, "solve");
  assert.equal(manifest.assertions.length, 8);
  assert.equal(manifest.assertions[0]?.kind, "numeric.close");
  if (manifest.assertions[0]?.kind === "numeric.close") {
    assert.deepEqual(manifest.assertions[0].expected_value, [0.0, 0.0, 1.0]);
    assert.equal(manifest.assertions[0].tolerance_profile, "same_disc_fp64_cpu_gpu");
    assert.equal(manifest.assertions[0].apply_on_sweep, "finest_only");
    assert.equal(manifest.assertions[0].reference.field, "m_final_vec");
    assert.equal(manifest.assertions[0].step_id, "solve");
  }
  assert.equal(manifest.assertions[1]?.kind, "series.close");
  assert.equal(manifest.assertions[2]?.kind, "field3d.close");
  assert.equal(manifest.assertions[3]?.kind, "convergence.order");
  assert.equal(manifest.assertions[4]?.kind, "spectrum.peaks");
  assert.equal(manifest.assertions[5]?.kind, "hysteresis.metrics");
  assert.equal(manifest.assertions[6]?.kind, "stochastic.ensemble");
  assert.equal(manifest.assertions[7]?.kind, "perf.regression");
  assert.equal(hasOracleParityAssertions(manifest.assertions), true);

  // Round-trip canonical YAML serialization -> parseScenarioManifestYaml
  const roundTripYaml = canonicalizeScenarioYaml(manifest);
  const reparsed = parseScenarioManifestYaml(roundTripYaml);
  assert.deepEqual(reparsed, manifest);
});

test("preserves backward compatibility for testlab/v1 YAML and exposes v4 GPU receipt, provenance, and bridge contracts", () => {
  const legacyYaml = `
schema_version: testlab/v1
scenario_id: legacy-v1-compat
title: Legacy v1 Compatibility Check
goal: Ensure legacy testlab/v1 manifests parse identically through parseScenarioManifestYaml.
mode: solver_headless
entrypoint: scenario.py
target: solver-runtime-cpu
profile: solver-cpu-default
timeout_s: 90
inputs: []
steps:
  - step_id: s1
    action: Execute solver
assertions:
  - assertion_id: done
    step_id: s1
    kind: solver.completed
  - assertion_id: parity_mz
    step_id: s1
    kind: parity.close
    tolerance_profile: fdm_vs_mumax3_fp32
    apply_on_sweep: all
    actual: { artifact: observables.json, field: mz_final }
    baseline: { source: oracle_mumax3, field: mz_final }
    unit: "1"
    atol: 5.0e-4
    rtol: 0
`;
  const parsed = parseScenarioManifestYaml(legacyYaml);
  assert.equal(parsed.schema_version, "testlab/v1");
  assert.equal(parsed.steps[0]?.step_id, "s1");
  assert.equal(parsed.assertions[1]?.kind, "parity.close");
  if (parsed.assertions[1]?.kind === "parity.close") {
    assert.equal(parsed.assertions[1].tolerance_profile, "fdm_vs_mumax3_fp32");
    assert.equal(parsed.assertions[1].apply_on_sweep, "all");
  }

  const relaxAlg: RelaxationAlgorithmKind = "projected_gradient_bb";
  const demagForm: FemDemagFormulation = "poisson_robin";
  const tolProfile: ToleranceProfileId = "fdm_vs_fem_converged";
  const invariance: Field3dInvarianceKind = "u1_complex_phase";
  assert.equal(relaxAlg, "projected_gradient_bb");
  assert.equal(demagForm, "poisson_robin");
  assert.equal(tolProfile, "fdm_vs_fem_converged");
  assert.equal(invariance, "u1_complex_phase");

  const v3Diag: ImporterDiagnosticItem = {
    line: 12,
    construct: "SetPBC",
    symbol: "SetPBC",
    message: "Periodic boundary conditions require explicit translation check",
    severity: "partial",
  };
  const v4Diag: ImporterDiagnosticItem = {
    code: "STATIC_FALLBACK_UNVERIFIED",
    severity: "unsupported",
    message: "Offline regex fallback",
  };
  assert.equal(v3Diag.line, 12);
  assert.equal(v4Diag.code, "STATIC_FALLBACK_UNVERIFIED");

  const femReceipt: FemGpuExecutionReceiptV1 = {
    execution_class: "device_resident",
    resolved_host_operator_mask: 0,
    executed_host_operator_mask: 0,
    fallback_count: 0,
    hot_loop_compute_h2d_bytes: 0,
    hot_loop_compute_d2h_bytes: 0,
    accounting_valid: true,
  };
  const fdmReceipt: FdmGpuExecutionReceiptV2 = {
    precision_contract: "full_double.v1",
    accounting_valid: true,
  };
  const stageProv: StageProvenanceRecord = {
    stage_index: 0,
    stage_id: "stage_0000",
    study_kind: "Relaxation",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    execution_mode: "strict",
    fem_demag: demagForm,
    integrator: null,
    relaxation: relaxAlg,
    fallback_occurred: false,
    gpu_uuid: "GPU-11112222-3333-4444-5555-666677778888",
    fem_gpu_receipt: femReceipt,
    fdm_gpu_receipt: null,
  };
  const fdmStageProv: StageProvenanceRecord = {
    stage_index: 1,
    stage_id: "stage_0001",
    study_kind: "TimeEvolution",
    discretization: "fdm",
    device: "gpu",
    precision: "double",
    fallback_occurred: false,
    fdm_gpu_receipt: fdmReceipt,
  };

  const bridgeOut: Mx3ValidBridgeOutput = {
    canonical_python_script: "import fullmag as fm\n",
    extracted_expects: [],
    fidelity_diagnostics: [v3Diag, v4Diag],
    geometry_summary: { grid_size: [16, 16, 16], cell_size_m: [5e-9, 5e-9, 5e-9] },
    characteristic_lengths_nm: { l_ex_nm: 5.69, delta_w_nm: null },
    heterogeneous_ms: false,
    translator_source: "fullmag_importer",
  };
  assert.equal(bridgeOut.translator_source, "fullmag_importer");

  const completeReq: WorkerCompleteRequest = {
    worker_id: "worker-solver-1",
    lease_token: "lease_abc",
    lease_generation: 1,
    status: "completed",
    stages_provenance: [stageProv, fdmStageProv],
    fem_gpu_receipt: femReceipt,
  };
  assert.equal(completeReq.stages_provenance?.length, 2);
  assert.equal(completeReq.fem_gpu_receipt?.execution_class, "device_resident");

  const partialAttempt: Pick<RunAttemptRecord, "stages_provenance" | "fem_gpu_receipt"> = {
    stages_provenance: [stageProv],
    fem_gpu_receipt: femReceipt,
  };
  assert.equal(partialAttempt.stages_provenance?.[0]?.relaxation, "projected_gradient_bb");
});

test("rejects negative tolerances across all v4 physics assertion kinds", () => {
  const negativeCases: ReadonlyArray<{ readonly label: string; readonly assertionYaml: string }> = [
    {
      label: "series.close negative max_rel_l2",
      assertionYaml: `
  - assertion_id: bad_series
    kind: series.close
    metric: mx
    unit: "1"
    baseline_source: oracle_mumax3
    max_rel_l2: -0.01
    max_linf: 0.05`,
    },
    {
      label: "series.close negative max_lag_s",
      assertionYaml: `
  - assertion_id: bad_series_lag
    kind: series.close
    metric: mx
    unit: "1"
    baseline_source: oracle_mumax3
    max_rel_l2: 0.01
    max_linf: 0.05
    max_lag_s: -1.0e-12`,
    },
    {
      label: "field3d.close negative max_rel_l2_interior",
      assertionYaml: `
  - assertion_id: bad_field3d
    kind: field3d.close
    quantity: m
    baseline_source: oracle_mumax3
    invariance: none
    max_rel_l2_interior: -0.005`,
    },
    {
      label: "spectrum.peaks negative max_freq_err_ghz",
      assertionYaml: `
  - assertion_id: bad_spectrum
    kind: spectrum.peaks
    artifact: spectrum.json
    max_freq_err_ghz: -0.02`,
    },
    {
      label: "hysteresis.metrics negative hc_atol_t",
      assertionYaml: `
  - assertion_id: bad_hyst
    kind: hysteresis.metrics
    artifact: hysteresis.json
    hc_expected_t: 0.045
    hc_atol_t: -0.001`,
    },
    {
      label: "stochastic.ensemble negative max_ks_stat",
      assertionYaml: `
  - assertion_id: bad_stoch
    kind: stochastic.ensemble
    artifact: ensemble_summary.json
    confidence_level: 0.99
    max_ks_stat: -0.05`,
    },
    {
      label: "perf.regression non-positive ms_per_step_max_ratio",
      assertionYaml: `
  - assertion_id: bad_perf
    kind: perf.regression
    ms_per_step_max_ratio: -1.1`,
    },
  ];

  for (const { label, assertionYaml } of negativeCases) {
    const yaml = `
schema_version: testlab/scenario-v1
scenario_id: neg-tol-check
title: Negative Tolerance Check
mode: solver
entrypoint: scenario.py
assertions:${assertionYaml}
`;
    assert.throws(() => parseScenarioManifestYaml(yaml), /INVALID_/, `Expected rejection for ${label}`);
  }
});

test("rejects convergence.order min_r2 outside (0, 1] and non-positive min_order_p", () => {
  for (const badR2 of [0, -0.25, 1.0001, Number.NaN]) {
    const res = validateScenarioDraftInput({
      scenario_id: "bad-r2-check",
      title: "Convergence min_r2 bounds check",
      goal: "Reject min_r2 outside (0, 1].",
      mode: "solver",
      steps: [{ step_id: "solve", action: "Run convergence sweep" }],
      assertions: [
        {
          assertion_id: "conv_bad_r2",
          kind: "convergence.order",
          metric: "l2_error",
          min_order_p: 1.8,
          min_r2: badR2,
        },
      ],
    });
    assert.equal(res.ok, false, `Expected failure for min_r2=${String(badR2)}`);
    assert.ok(res.errors.some((e) => e.code === "INVALID_MIN_R2"));
  }

  const badOrder = validateScenarioDraftInput({
    scenario_id: "bad-order-p",
    title: "Convergence min_order_p check",
    goal: "Reject non-positive min_order_p.",
    mode: "solver",
    steps: [{ step_id: "solve", action: "Run convergence sweep" }],
    assertions: [
      {
        assertion_id: "conv_bad_p",
        kind: "convergence.order",
        metric: "l2_error",
        min_order_p: 0,
        min_r2: 1.0,
      },
    ],
  });
  assert.equal(badOrder.ok, false);
  assert.ok(badOrder.errors.some((e) => e.code === "INVALID_MIN_ORDER_P"));
});

test("rejects unknown Field3dInvarianceKind, invalid tolerance_profile, and numeric.close without reference or expected_value", () => {
  const badInvarianceYaml = `
schema_version: testlab/scenario-v1
scenario_id: bad-invariance-check
title: Invalid Field3D Invariance Check
mode: solver
entrypoint: scenario.py
assertions:
  - assertion_id: s_state_bad_inv
    kind: field3d.close
    quantity: m
    baseline_source: oracle_mumax3
    invariance: arbitrary_su2_spin_rotation
    max_rel_l2_global: 0.02
`;
  assert.throws(
    () => parseScenarioManifestYaml(badInvarianceYaml),
    /INVALID_FIELD3D_INVARIANCE/,
  );

  const badProfileYaml = `
schema_version: testlab/scenario-v1
scenario_id: bad-profile-check
title: Invalid Tolerance Profile Check
mode: solver
entrypoint: scenario.py
assertions:
  - assertion_id: bad_prof
    kind: numeric.close
    tolerance_profile: unknown_profile_v99
    actual: { artifact: observables.json, field: mz_final }
    expected_value: 1.0
    unit: "1"
    atol: 1.0e-6
`;
  assert.throws(
    () => parseScenarioManifestYaml(badProfileYaml),
    /INVALID_TOLERANCE_PROFILE/,
  );

  const missingRefAndExpectedYaml = `
schema_version: testlab/scenario-v1
scenario_id: missing-ref-check
title: Missing Reference and Expected Value
mode: solver
entrypoint: scenario.py
assertions:
  - assertion_id: no_ref
    kind: numeric.close
    actual: { artifact: observables.json, field: mz_final }
    unit: "1"
    atol: 1.0e-6
`;
  assert.throws(
    () => parseScenarioManifestYaml(missingRefAndExpectedYaml),
    /INVALID_NUMERIC_REFERENCE/,
  );
});

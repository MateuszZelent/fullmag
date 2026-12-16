import assert from "node:assert/strict";
import test from "node:test";
import type { AttemptTelemetrySummary } from "@testlab/contracts";
import {
  TOLERANCE_PROFILES,
  evaluateNumericClose,
} from "../dist/index.js";
import {
  evaluateConvergenceOrder,
  evaluateField3dClose,
  evaluateHysteresisMetrics,
  evaluatePerfRegression,
  evaluateSeriesClose,
  evaluateSpectrumPeaks,
  evaluateStochasticEnsemble,
} from "../dist/physics-validators.js";

test("evaluateNumericClose honors l2 vs linf vector norms", () => {
  // delta = [3e-4, 4e-4, 0] -> linf = 4e-4 <= 4.5e-4 (passes linf), l2 = 5e-4 > 4.5e-4 (fails l2)
  const linfRes = evaluateNumericClose({
    actual: [3e-4, 4e-4, 1.0],
    expected: [0.0, 0.0, 1.0],
    atol: 4.5e-4,
    rtol: 0,
    norm: "linf",
  });
  const l2Res = evaluateNumericClose({
    actual: [3e-4, 4e-4, 1.0],
    expected: [0.0, 0.0, 1.0],
    atol: 4.5e-4,
    rtol: 0,
    norm: "l2",
  });
  assert.equal(linfRes.passed, true);
  assert.equal(l2Res.passed, false);
});

test("evaluateNumericClose supports abs, rel with scaleFloor, and TOLERANCE_PROFILES defaults", () => {
  assert.equal(TOLERANCE_PROFILES.same_disc_fp64_cpu_gpu.atol, 1e-11);
  assert.equal(TOLERANCE_PROFILES.fdm_fp64_vs_fp32.atol, 1e-5);
  assert.equal(TOLERANCE_PROFILES.fdm_vs_mumax3_fp32.atol, 5e-4);
  assert.equal(TOLERANCE_PROFILES.fdm_vs_fem_converged.atol, 5e-3);

  // norm = "abs" ignores rtol * |e| and checks |a - e| <= atol strictly
  const absFail = evaluateNumericClose({
    actual: 100.05,
    expected: 100.0,
    atol: 0.01,
    rtol: 0.01, // would allow 1.01 if rtol were applied
    norm: "abs",
  });
  assert.equal(absFail.passed, false);

  const absPass = evaluateNumericClose({
    actual: 100.008,
    expected: 100.0,
    atol: 0.01,
    rtol: 0,
    norm: "abs",
  });
  assert.equal(absPass.passed, true);

  // norm = "rel" checks |a - e| <= rtol * max(|e|, scaleFloor) without adding atol
  const relZeroWithoutScale = evaluateNumericClose({
    actual: 1e-22,
    expected: 0,
    atol: 1e-3, // must NOT allow 1e-3 when norm === "rel"
    rtol: 5e-4,
    norm: "rel",
  });
  assert.equal(relZeroWithoutScale.passed, false);

  const relWithEnergyScale = evaluateNumericClose({
    actual: 1e-22,
    expected: 0,
    atol: 0,
    rtol: 5e-4,
    scaleFloor: 1e-18, // allowed = 5e-22 >= 1e-22
    norm: "rel",
  });
  assert.equal(relWithEnergyScale.passed, true);

  // Tolerance profile fallback when atol/rtol are omitted or 0
  const profilePass = evaluateNumericClose({
    actual: 1.0 + 4e-12,
    expected: 1.0,
    toleranceProfile: "same_disc_fp64_cpu_gpu",
  });
  assert.equal(profilePass.passed, true);

  const profileFail = evaluateNumericClose({
    actual: 1.0 + 5e-11,
    expected: 1.0,
    toleranceProfile: "same_disc_fp64_cpu_gpu",
  });
  assert.equal(profileFail.passed, false);
});

test("series.close accepts one identical MuMax3 autosave and TableSave endpoint only", () => {
  const rule = {
    assertion_id: "sp4_mx",
    kind: "series.close",
    metric: "mx",
    unit: "1",
    baseline_source: "oracle_mumax3",
    max_rel_l2: 0.08,
    max_linf: 0.2,
    max_switch_time_err_s: 25e-12,
  } as const;
  const curve = { x: [0, 100e-12, 200e-12, 1e-9], y: [1, 0.4, -0.6, -0.98] };
  const oracle = { x: [...curve.x, 1e-9], y: [...curve.y, -0.98] };
  const expected = evaluateSeriesClose(curve, curve, rule);
  assert.equal(expected.passed, true);
  assert.deepEqual(evaluateSeriesClose(oracle, curve, rule), expected);
  assert.equal(oracle.x.length, 5);
  assert.equal(oracle.y.length, 5);

  for (const invalid of [
    { ...oracle, y: [...curve.y, -0.97] },
    { ...oracle, x: [...curve.x, 0.9e-9] },
    { x: [0, 100e-12, 100e-12, 200e-12, 1e-9], y: [1, 0.4, 0.4, -0.6, -0.98] },
    { x: [...oracle.x, 1e-9], y: [...oracle.y, -0.98] },
    { x: [1e-9, 1e-9], y: [-0.98, -0.98] },
    { x: oracle.x, y: curve.y },
  ]) {
    assert.equal(evaluateSeriesClose(invalid, curve, rule).reason, "INVALID_SERIES_DATA");
  }
  assert.equal(evaluateSeriesClose(curve, oracle, rule).reason, "INVALID_SERIES_DATA");
  for (const baseline_source of ["baseline_variant", "analytical"] as const) {
    const other = evaluateSeriesClose(oracle, curve, { ...rule, baseline_source });
    assert.equal(other.reason, "INVALID_SERIES_DATA");
  }
});

test("evaluateSeriesClose rejects opposite precession chirality that relaxes to identical final state", () => {
  const t = Array.from({ length: 201 }, (_, i) => i * 5e-12); // 0..1 ns
  const refY = t.map((x) => Math.exp(-5e9 * x) * Math.sin(2 * Math.PI * 8e9 * x));
  const badChiralityY = t.map((x) => -Math.exp(-5e9 * x) * Math.sin(2 * Math.PI * 8e9 * x));
  const res = evaluateSeriesClose(
    { x: t, y: refY },
    { x: t, y: badChiralityY },
    {
      assertion_id: "sp4_my_series",
      kind: "series.close",
      metric: "my",
      unit: "1",
      baseline_source: "oracle_mumax3",
      max_rel_l2: 0.05,
      max_linf: 0.1,
    },
  );
  assert.equal(res.passed, false);
  assert.ok(res.relL2Error > 1.5);
});

test("evaluateSeriesClose enforces domain coverage >= 0.98, cross-correlation phase lag, and zero-crossing switch time", () => {
  const t = Array.from({ length: 401 }, (_, i) => i * 2.5e-12); // 0..1 ns

  // 1. Domain coverage < 0.98 fails closed
  const truncatedT = t.slice(0, 360); // 0..0.8975 ns (< 0.98 coverage)
  const covFail = evaluateSeriesClose(
    { x: t, y: t.map((x) => Math.cos(2 * Math.PI * 4e9 * x)) },
    { x: truncatedT, y: truncatedT.map((x) => Math.cos(2 * Math.PI * 4e9 * x)) },
    {
      assertion_id: "cov_check",
      kind: "series.close",
      metric: "mx",
      unit: "1",
      baseline_source: "oracle_mumax3",
      max_rel_l2: 0.05,
      max_linf: 0.05,
    },
  );
  assert.equal(covFail.passed, false);
  assert.equal(covFail.reason, "INSUFFICIENT_DOMAIN_COVERAGE");

  // 2. Cross-correlation phase lag detection (candidate delayed by 30 ps)
  const lagShift = 30e-12;
  const baseOsc = t.map((x) => Math.sin(2 * Math.PI * 3e9 * x));
  const laggedOsc = t.map((x) => Math.sin(2 * Math.PI * 3e9 * (x - lagShift)));
  const lagFail = evaluateSeriesClose(
    { x: t, y: baseOsc },
    { x: t, y: laggedOsc },
    {
      assertion_id: "lag_check",
      kind: "series.close",
      metric: "my",
      unit: "1",
      baseline_source: "oracle_mumax3",
      max_rel_l2: 1.0,
      max_linf: 1.0,
      max_lag_s: 15e-12,
    },
  );
  assert.equal(lagFail.passed, false);
  assert.equal(lagFail.reason, "PHASE_LAG_EXCEEDED");
  assert.ok(Math.abs(lagFail.absLagSeconds - lagShift) < 4e-12);

  // 3. Linearly interpolated zero-crossing switching time |Delta t_switch|
  const baseSwitch = t.map((x) => Math.tanh((0.24e-9 - x) / 0.06e-9)); // crosses 0 at 0.24 ns
  const candSwitchOk = t.map((x) => Math.tanh((0.252e-9 - x) / 0.06e-9)); // crosses 0 at 0.252 ns (12 ps shift)
  const candSwitchBad = t.map((x) => Math.tanh((0.285e-9 - x) / 0.06e-9)); // crosses 0 at 0.285 ns (45 ps shift)

  const swOk = evaluateSeriesClose(
    { x: t, y: baseSwitch },
    { x: t, y: candSwitchOk },
    {
      assertion_id: "sp4_switch_ok",
      kind: "series.close",
      metric: "mx",
      unit: "1",
      baseline_source: "oracle_mumax3",
      max_rel_l2: 0.5,
      max_linf: 0.5,
      max_switch_time_err_s: 20e-12,
    },
  );
  assert.equal(swOk.passed, true);
  assert.ok(swOk.switchTimeErrorS !== null && Math.abs(swOk.switchTimeErrorS - 12e-12) < 1e-13);

  const swFail = evaluateSeriesClose(
    { x: t, y: baseSwitch },
    { x: t, y: candSwitchBad },
    {
      assertion_id: "sp4_switch_fail",
      kind: "series.close",
      metric: "mx",
      unit: "1",
      baseline_source: "oracle_mumax3",
      max_rel_l2: 1.0,
      max_linf: 1.0,
      max_switch_time_err_s: 20e-12,
    },
  );
  assert.equal(swFail.passed, false);
  assert.equal(swFail.reason, "SWITCH_TIME_EXCEEDED");
});

test("enforces min_order_p, R2 >= 0.98, and noise-floor tail handling in evaluateConvergenceOrder", () => {
  // 3 asymptotic 2nd-order grids + 4th finest grid hitting FP64 machine noise floor (8e-16)
  const cleanOrder2 = evaluateConvergenceOrder(
    [
      { h: 4e-9, error: 1.6e-3 },
      { h: 2e-9, error: 4.0e-4 },
      { h: 1e-9, error: 1.0e-4 },
      { h: 0.5e-9, error: 8.0e-16 },
    ],
    {
      assertion_id: "conv_p2",
      kind: "convergence.order",
      metric: "l2_error",
      min_order_p: 1.8,
      min_r2: 0.98,
      require_monotonic_tail: true,
    },
  );
  assert.equal(cleanOrder2.passed, true);
  assert.ok(cleanOrder2.observedOrderP >= 1.99);
  assert.ok(cleanOrder2.gciFine !== null && Math.abs(cleanOrder2.gciFine - 1.25e-4) < 1e-6);
  assert.ok(cleanOrder2.richardsonExtrap !== null && Math.abs(cleanOrder2.richardsonExtrap) < 1e-9);

  const plateau = evaluateConvergenceOrder(
    [
      { h: 4e-9, error: 1.6e-3 },
      { h: 2e-9, error: 1.5e-3 },
      { h: 1e-9, error: 1.48e-3 },
    ],
    {
      assertion_id: "conv_plateau",
      kind: "convergence.order",
      metric: "l2_error",
      min_order_p: 1.8,
      min_r2: 0.98,
      require_monotonic_tail: true,
    },
  );
  assert.equal(plateau.passed, false);

  // Non-monotonic finest point fails require_monotonic_tail
  const nonMonotonic = evaluateConvergenceOrder(
    [
      { h: 8e-9, error: 6.4e-3 },
      { h: 4e-9, error: 1.6e-3 },
      { h: 2e-9, error: 4.0e-4 },
      { h: 1e-9, error: 4.5e-4 },
    ],
    {
      assertion_id: "conv_non_mono",
      kind: "convergence.order",
      metric: "l2_error",
      min_order_p: 1.0,
      min_r2: 0.8,
      require_monotonic_tail: true,
    },
  );
  assert.equal(nonMonotonic.passed, false);
  assert.equal(nonMonotonic.monotonicTail, false);
});

test("evaluateField3dClose certifies per-assertion field3d_comparison.json entries and fails closed on threshold exceedance", () => {
  const report = {
    schema_version: "fullmagvalid.field3d_comparison.v1",
    quantity: "m",
    invariance: "collective_shift",
    rel_l2_global: 0.014,
    linf_global: 0.045,
    rel_l2_interior: 0.005,
    linf_interior: 0.018,
    core_shift_nm: 0.8,
    skyrmion_charge_err: 0.002,
    max_unit_norm_defect: 1e-12,
    volume_overlap_ratio: 0.995,
    by_assertion: {
      s_state_3d: {
        assertion_id: "s_state_3d",
        quantity: "m",
        invariance: "collective_shift",
        rel_l2_global: 0.014,
        linf_global: 0.045,
        rel_l2_interior: 0.005,
        linf_interior: 0.018,
        core_shift_nm: 0.8,
        skyrmion_charge_err: 0.002,
        max_unit_norm_defect: 1e-12,
        volume_overlap_ratio: 0.995,
      },
      switched_3d: {
        assertion_id: "switched_3d",
        quantity: "m",
        invariance: "none",
        rel_l2_global: 0.019,
        linf_global: 0.06,
        rel_l2_interior: 0.015, // exceeds 0.008
        linf_interior: 0.022,
        core_shift_nm: 0.2,
        skyrmion_charge_err: 0.0,
        max_unit_norm_defect: 2e-12,
        volume_overlap_ratio: 0.995,
      },
    },
  };

  const passRes = evaluateField3dClose(report, {
    assertion_id: "s_state_3d",
    kind: "field3d.close",
    quantity: "m",
    baseline_source: "oracle_mumax3",
    invariance: "collective_shift",
    max_rel_l2_global: 0.02,
    max_rel_l2_interior: 0.008,
    max_linf_interior: 0.03,
    max_core_shift_nm: 1.5,
    max_unit_norm_defect: 1e-8,
    min_volume_overlap_ratio: 0.98,
  });
  assert.equal(passRes.passed, true);

  const failRes = evaluateField3dClose(report, {
    assertion_id: "switched_3d",
    kind: "field3d.close",
    quantity: "m",
    baseline_source: "oracle_mumax3",
    invariance: "none",
    max_rel_l2_interior: 0.008,
    max_linf_interior: 0.03,
  });
  assert.equal(failRes.passed, false);
  assert.equal(failRes.reason, "REL_L2_INTERIOR_EXCEEDED");
});

test("evaluateSpectrumPeaks validates FMR modes, FWHM/damping errors, and Kittel dispersion relation", () => {
  // Kittel: gamma = 1.7595e11 rad/(s*T), B0 = 0.1 T, Ms = 800e3 A/m -> mu0*Ms = 1.00530965 T
  // f_Kittel = (1.7595e11 / (2*pi)) * sqrt(0.1 * 1.10530965) ~= 9.3106 GHz
  const spectrum = {
    schema_version: "fullmagvalid.spectrum.v1",
    study_kind: "eigenmodes",
    mode_count: 2,
    modes: [
      {
        mode_index: 0,
        frequency_hz: 9.312e9,
        frequency_ghz: 9.312,
        fwhm_ghz: 0.204,
        expected_fwhm_ghz: 0.2,
        damping: 0.0101,
        expected_damping: 0.01,
      },
      {
        mode_index: 1,
        frequency_hz: 14.21e9,
        frequency_ghz: 14.21,
        fwhm_ghz: 0.312,
        expected_fwhm_ghz: 0.31,
        damping: 0.0102,
        expected_damping: 0.01,
      },
    ],
    frequencies_ghz: [9.312, 14.21],
    dispersion_params: {
      b_ext_t: 0.1,
      ms_a_per_m: 800e3,
      gamma_rad_s_per_t: 1.7595e11,
    },
  };

  const explicitOk = evaluateSpectrumPeaks(spectrum, {
    assertion_id: "fmr_peaks",
    kind: "spectrum.peaks",
    artifact: "spectrum.json",
    expected_peaks_ghz: [9.31, 14.2],
    max_freq_err_ghz: 0.02,
    max_fwhm_rel_err: 0.05,
    max_damping_rel_err: 0.05,
  });
  assert.equal(explicitOk.passed, true);

  const kittelOk = evaluateSpectrumPeaks(spectrum, {
    assertion_id: "fmr_kittel",
    kind: "spectrum.peaks",
    artifact: "spectrum.json",
    dispersion_relation: "kittel",
    max_freq_err_ghz: 0.01,
  });
  assert.equal(kittelOk.passed, true);

  const freqFail = evaluateSpectrumPeaks(spectrum, {
    assertion_id: "fmr_strict",
    kind: "spectrum.peaks",
    artifact: "spectrum.json",
    expected_peaks_ghz: [9.5, 14.2],
    max_freq_err_ghz: 0.05,
  });
  assert.equal(freqFail.passed, false);
  assert.equal(freqFail.reason, "PEAK_FREQ_ERROR_EXCEEDED");
});

test("evaluateHysteresisMetrics checks coercivity, remanence, saturation, loop area, exchange bias, and branch symmetry", () => {
  const hystPayload = {
    schema_version: "fullmagvalid.hysteresis.v1",
    study_kind: "hysteresis",
    point_count: 4,
    points: [
      { b_ext_t: 0.1, m_parallel: 0.999 },
      { b_ext_t: 0.0, m_parallel: 0.921 },
      { b_ext_t: -0.1, m_parallel: -0.999 },
      { b_ext_t: 0.0, m_parallel: -0.919 },
    ],
    hc_t: 0.0455,
    heb_t: -0.0004,
    mr: 0.92,
    mr_plus: 0.921,
    mr_minus: -0.919,
    ms_sat: 0.999,
    loop_area_t: 0.162,
  };

  const okRes = evaluateHysteresisMetrics(hystPayload, {
    assertion_id: "hyst_ok",
    kind: "hysteresis.metrics",
    artifact: "hysteresis.json",
    hc_expected_t: 0.045,
    hc_atol_t: 0.002,
    mr_expected: 0.92,
    mr_atol: 0.01,
    ms_sat_expected: 1.0,
    ms_sat_atol: 0.005,
    loop_area_expected: 0.16,
    loop_area_rtol: 0.03,
    heb_expected_t: 0.0,
    heb_atol_t: 0.001,
    max_branch_asymmetry: 0.01,
  });
  assert.equal(okRes.passed, true);

  const asymFail = evaluateHysteresisMetrics(
    { ...hystPayload, mr_plus: 0.95, mr_minus: -0.82 },
    {
      assertion_id: "hyst_asym",
      kind: "hysteresis.metrics",
      artifact: "hysteresis.json",
      max_branch_asymmetry: 0.05,
    },
  );
  assert.equal(asymFail.passed, false);
  assert.equal(asymFail.reason, "BRANCH_ASYMMETRY_EXCEEDED");
});

test("evaluateStochasticEnsemble validates Boltzmann KS statistic, mean, variance, and sample size", () => {
  const ensemblePayload = {
    sample_count: 2000,
    ks_stat: 0.032,
    mean: 0.748,
    variance: 0.0195,
  };

  const passRes = evaluateStochasticEnsemble(ensemblePayload, {
    assertion_id: "thermal_ok",
    kind: "stochastic.ensemble",
    artifact: "ensemble_summary.json",
    confidence_level: 0.99,
    min_samples: 1000,
    max_ks_stat: 0.06,
    mean_expected: 0.75,
    mean_atol: 0.01,
    variance_expected: 0.02,
    variance_rtol: 0.05,
  });
  assert.equal(passRes.passed, true);

  const ksFail = evaluateStochasticEnsemble(
    { ...ensemblePayload, ks_stat: 0.085 },
    {
      assertion_id: "thermal_ks_fail",
      kind: "stochastic.ensemble",
      artifact: "ensemble_summary.json",
      confidence_level: 0.99,
      max_ks_stat: 0.06,
    },
  );
  assert.equal(ksFail.passed, false);
  assert.equal(ksFail.reason, "KS_STAT_EXCEEDED");
});

test("evaluatePerfRegression enforces ms_per_step and VRAM ratios strictly on matching (host_node_id, gpu_uuid)", () => {
  const telemetry: AttemptTelemetrySummary & { ms_per_step?: number } = {
    attempt_id: "att_perf_1",
    target_execution_id: "exec_1",
    requested_profile: "fullmag-solver-gpu",
    resolved_profile: "fullmag-solver-gpu",
    telemetry_profile_version: "telemetry/v1-gpu",
    telemetry_complete: true,
    missing_required_metrics: [],
    cpu_time_s: 0.4,
    cpu_avg_pct: 60,
    cpu_peak_pct: 95,
    ram_peak_bytes: 256 * 1024 * 1024,
    gpu_device_id: "GPU-aaaa1111-2222-3333-4444-555566667777",
    gpu_driver_version: "560.35.03",
    gpu_avg_util_pct: 80,
    gpu_peak_util_pct: 98,
    vram_peak_bytes: 220 * 1024 * 1024,
    recorded_at: "2026-12-13T05:00:00Z",
    telemetry_jsonl_path: null,
    telemetry_jsonl_sha256: null,
    ms_per_step: 1.15,
  };

  // Within 1.20x budget on same hardware
  const okPerf = evaluatePerfRegression(telemetry, 1.0, 200 * 1024 * 1024, {
    assertion_id: "perf_ok",
    kind: "perf.regression",
    ms_per_step_max_ratio: 1.2,
    vram_max_ratio: 1.2,
  });
  assert.equal(okPerf.passed, true);

  // Exceeds 1.20x step time budget
  const slowPerf = evaluatePerfRegression(
    { ...telemetry, ms_per_step: 1.35 },
    1.0,
    200 * 1024 * 1024,
    {
      assertion_id: "perf_slow",
      kind: "perf.regression",
      ms_per_step_max_ratio: 1.2,
      vram_max_ratio: 1.2,
    },
  );
  assert.equal(slowPerf.passed, false);
  assert.equal(slowPerf.reason, "MS_PER_STEP_REGRESSION");

  // Initial baseline establishment when prior baseline on (host_node_id, gpu_uuid) is null
  const bootstrapPerf = evaluatePerfRegression(telemetry, null, null, {
    assertion_id: "perf_bootstrap",
    kind: "perf.regression",
    ms_per_step_max_ratio: 1.2,
    vram_max_ratio: 1.2,
  });
  assert.equal(bootstrapPerf.passed, true);
});

test("Fix Round 1 #1: evaluateField3dClose fails closed when by_assertion omits assertion_id (even with top-level primary spread) and checks stage_id", () => {
  // Mirrors fullmagvalid_field3d.py: primary_res.to_dict() spread at top level without top-level assertion_id
  const multiReport = {
    schema_version: "fullmagvalid.field3d_comparison.v1",
    quantity: "m",
    invariance: "collective_shift",
    rel_l2_global: 0.002,
    linf_global: 0.005,
    rel_l2_interior: 0.001,
    linf_interior: 0.004,
    core_shift_nm: 0.2,
    volume_overlap_ratio: 0.999,
    by_assertion: {
      primary_3d: {
        assertion_id: "primary_3d",
        stage_id: "relax",
        quantity: "m",
        invariance: "collective_shift",
        rel_l2_global: 0.002,
        linf_global: 0.005,
        rel_l2_interior: 0.001,
        linf_interior: 0.004,
        core_shift_nm: 0.2,
        volume_overlap_ratio: 0.999,
      },
    },
  };

  const missingEntry = evaluateField3dClose(multiReport, {
    assertion_id: "second_stage_3d",
    kind: "field3d.close",
    quantity: "m",
    baseline_source: "oracle_mumax3",
    invariance: "collective_shift",
    max_rel_l2_interior: 0.01,
  });
  assert.equal(missingEntry.passed, false);
  assert.equal(missingEntry.reason, "MISSING_ASSERTION_ENTRY");

  const stageMismatch = evaluateField3dClose(multiReport, {
    assertion_id: "primary_3d",
    stage_id: "dynamics",
    kind: "field3d.close",
    quantity: "m",
    baseline_source: "oracle_mumax3",
    invariance: "collective_shift",
    max_rel_l2_interior: 0.01,
  });
  assert.equal(stageMismatch.passed, false);
  assert.equal(stageMismatch.reason, "STAGE_MISMATCH");
});

test("Fix Round 1 #2: evaluateNumericClose fails closed on unit='J' tolerance_profile without energy scale and scales atol by mu0 * Ms^2 * V_mag", async () => {
  const verifMod = (await import("../dist/index.js")) as Record<string, unknown>;
  const computeScale = verifMod.computeMicromagneticEnergyScaleJ as
    | ((ms: number, vMag: number) => number | null)
    | undefined;
  assert.equal(typeof computeScale, "function");

  const ms = 8.0e5;
  const vMag = 500e-9 * 125e-9 * 3e-9; // 1.875e-22 m^3
  const expectedEScale = 4e-7 * Math.PI * ms * ms * vMag; // ~1.50796e-16 J
  const eScale = computeScale!(ms, vMag);
  assert.ok(eScale !== null && Math.abs(eScale - expectedEScale) < 1e-28);

  // Without scaleFloor on dimensional energy unit "J", tolerance_profile MUST fail closed (never default to 5e-4 J!)
  const missingScaleRes = evaluateNumericClose({
    actual: -1.40e-16,
    reference: -1.50e-16, // 1e-17 J error (~6.7% of E_scale!)
    atol: 0,
    rtol: 0,
    toleranceProfile: "fdm_vs_mumax3_fp32",
    actualUnit: "J",
    referenceUnit: "J",
    expectedUnit: "J",
  });
  assert.equal(missingScaleRes.passed, false);
  assert.equal(missingScaleRes.reason, "MISSING_ENERGY_SCALE");

  // With E_scale, 1e-17 J error exceeds 5e-4 * E_scale (~7.54e-20 J) + 5e-4 * |ref| (~7.5e-20 J) -> FAILS!
  const brokenEnergyRes = evaluateNumericClose({
    actual: -1.40e-16,
    reference: -1.50e-16,
    atol: 0,
    rtol: 0,
    toleranceProfile: "fdm_vs_mumax3_fp32",
    scaleFloor: eScale,
    actualUnit: "J",
    referenceUnit: "J",
    expectedUnit: "J",
  });
  assert.equal(brokenEnergyRes.passed, false);
  assert.equal(brokenEnergyRes.reason, "TOLERANCE_EXCEEDED");

  // Even near zero total energy (ref = 0 J), E_scale provides physical floor 5e-4 * E_scale (~7.54e-20 J)
  const nearZeroPass = evaluateNumericClose({
    actual: 3.0e-20,
    reference: 0.0,
    atol: 0,
    rtol: 0,
    toleranceProfile: "fdm_vs_mumax3_fp32",
    scaleFloor: eScale,
    actualUnit: "J",
    referenceUnit: "J",
    expectedUnit: "J",
  });
  assert.equal(nearZeroPass.passed, true);
});

test("Fix Round 1 #3: evaluateSeriesClose recovers unbiased 30 ps lag on tanh switching and damped ringdown in < 15 ms", () => {
  const n = 501;
  const t = Array.from({ length: n }, (_, i) => i * 2e-12); // 0 .. 1 ns
  const trueLagS = 30e-12; // 30 ps

  // 1. tanh switching trajectory with nonzero +/-1 boundaries
  const baseTanh: SeriesCurve = {
    x: t,
    y: t.map((x) => Math.tanh((0.5e-9 - x) / 0.05e-9)),
    unit: "1",
    xUnit: "s",
  };
  const laggedTanh: SeriesCurve = {
    x: t,
    y: t.map((x) => Math.tanh((0.5e-9 - (x - trueLagS)) / 0.05e-9)),
    unit: "1",
    xUnit: "s",
  };
  const tanhRes = evaluateSeriesClose(baseTanh, laggedTanh, {
    assertion_id: "tanh_lag_30ps",
    kind: "series.close",
    metric: "mx",
    unit: "1",
    baseline_source: "oracle_mumax3",
    max_rel_l2: 1.0,
    max_linf: 2.0,
    max_lag_s: 15e-12,
  });
  assert.equal(tanhRes.passed, false);
  assert.equal(tanhRes.reason, "PHASE_LAG_EXCEEDED");
  assert.ok(
    Math.abs(tanhRes.absLagSeconds - trueLagS) < 1.5e-12,
    `expected ~30 ps lag on tanh switching, got ${tanhRes.absLagSeconds} s`,
  );

  // 2. Damped ringdown exp(-3 * t_ns) * cos(2*pi * 2.5 * t_ns) with 30 ps lag
  const ringFn = (timeS: number) => {
    const u = timeS * 1e9;
    return Math.exp(-3 * u) * Math.cos(2 * Math.PI * 2.5 * u);
  };
  const baseRing: SeriesCurve = {
    x: t,
    y: t.map((x) => ringFn(x)),
    unit: "1",
    xUnit: "s",
  };
  const laggedRing: SeriesCurve = {
    x: t,
    y: t.map((x) => ringFn(x - trueLagS)),
    unit: "1",
    xUnit: "s",
  };
  const ringRes = evaluateSeriesClose(baseRing, laggedRing, {
    assertion_id: "ring_lag_30ps",
    kind: "series.close",
    metric: "my",
    unit: "1",
    baseline_source: "oracle_mumax3",
    max_rel_l2: 1.0,
    max_linf: 2.0,
    max_lag_s: 15e-12,
  });
  assert.equal(ringRes.passed, false);
  assert.equal(ringRes.reason, "PHASE_LAG_EXCEEDED");
  assert.ok(
    Math.abs(ringRes.absLagSeconds - trueLagS) < 1.5e-12,
    `expected ~30 ps lag on damped ringdown, got ${ringRes.absLagSeconds} s`,
  );

  // 3. Performance budget: 12 consecutive trajectory evaluations must complete in < 15 ms (after V8 JIT warmup)
  for (let warm = 0; warm < 4; warm += 1) {
    evaluateSeriesClose(baseRing, laggedRing, {
      assertion_id: `warm_${warm}`,
      kind: "series.close",
      metric: "my",
      unit: "1",
      baseline_source: "oracle_mumax3",
      max_rel_l2: 1.0,
      max_linf: 2.0,
      max_lag_s: 15e-12,
    });
  }
  const t0 = performance.now();
  for (let iter = 0; iter < 12; iter += 1) {
    evaluateSeriesClose(baseRing, laggedRing, {
      assertion_id: `perf_series_${iter}`,
      kind: "series.close",
      metric: "my",
      unit: "1",
      baseline_source: "oracle_mumax3",
      max_rel_l2: 1.0,
      max_linf: 2.0,
      max_lag_s: 15e-12,
    });
  }
  const elapsedMs = performance.now() - t0;
  assert.ok(elapsedMs < 15, `expected 12 evaluateSeriesClose calls < 15 ms, took ${elapsedMs.toFixed(2)} ms`);
});

test("Fix Round 1 #5: evaluateSpectrumPeaks and evaluateHysteresisMetrics support native Fullmag runner schemas and multi-mode FWHM/damping checks", () => {
  // Native eigen/spectrum.v3.json schema: linewidth_fwhm_hz & damping_rate_hz / frequency_imag_hz
  const baseNativeSpec = {
    modes: [
      {
        index: 0,
        frequency_hz: 9.2e9,
        linewidth_fwhm_hz: 280e6,
        damping_rate_hz: 140e6,
      },
      {
        index: 1,
        frequency_hz: 14.5e9,
        linewidth_fwhm_hz: 420e6,
        damping_rate_hz: 210e6,
      },
    ],
  };
  const candNativeSpecOk = {
    modes: [
      {
        index: 0,
        frequency_hz: 9.205e9,
        linewidth_fwhm_hz: 283e6,
        frequency_imag_hz: 141.5e6,
      },
      {
        index: 1,
        frequency_hz: 14.508e9,
        linewidth_fwhm_hz: 424e6,
        frequency_imag_hz: 212e6,
      },
    ],
  };
  const nativeSpecPass = evaluateSpectrumPeaks(
    candNativeSpecOk,
    {
      assertion_id: "native_spec_ok",
      kind: "spectrum.peaks",
      artifact: "spectrum.json",
      max_freq_err_ghz: 0.02,
      max_fwhm_rel_err: 0.03,
      max_damping_rel_err: 0.03,
    },
    baseNativeSpec,
  );
  assert.equal(nativeSpecPass.passed, true);

  // Missing FWHM on second mode (j = 1) MUST fail closed with MISSING_FWHM_METRIC
  const candMissingMode1Fwhm = {
    modes: [
      {
        index: 0,
        frequency_hz: 9.205e9,
        linewidth_fwhm_hz: 283e6,
        damping_rate_hz: 141.5e6,
      },
      {
        index: 1,
        frequency_hz: 14.508e9,
        damping_rate_hz: 212e6,
      },
    ],
  };
  const missingMode1Res = evaluateSpectrumPeaks(
    candMissingMode1Fwhm,
    {
      assertion_id: "native_spec_missing_m1_fwhm",
      kind: "spectrum.peaks",
      artifact: "spectrum.json",
      max_freq_err_ghz: 0.02,
      max_fwhm_rel_err: 0.03,
      max_damping_rel_err: 0.03,
    },
    baseNativeSpec,
  );
  assert.equal(missingMode1Res.passed, false);
  assert.ok(missingMode1Res.reasons.includes("MISSING_FWHM_METRIC"));

  // Negative max_fwhm_rel_err MUST fail with INVALID_TOLERANCE
  const badTolSpec = evaluateSpectrumPeaks(
    candNativeSpecOk,
    {
      assertion_id: "native_spec_bad_tol",
      kind: "spectrum.peaks",
      artifact: "spectrum.json",
      max_freq_err_ghz: 0.02,
      max_fwhm_rel_err: -0.1,
    },
    baseNativeSpec,
  );
  assert.equal(badTolSpec.passed, false);
  assert.ok(badTolSpec.reasons.includes("INVALID_TOLERANCE"));

  // Native hysteresis.rs metrics: H_c_plus & H_c_minus in mT inside metrics
  const nativeHyst = {
    schema_version: "fullmagvalid.hysteresis.v1",
    metrics: {
      H_c_plus: 44.0, // +44 mT = +0.044 T
      H_c_minus: -48.0, // -48 mT = -0.048 T -> hc_t = 0.046 T, heb_t = -0.002 T
      M_r_plus: 0.90,
      M_r_minus: -0.90,
      loop_area: 150.0, // 150 mT = 0.150 T
    },
  };
  const nativeHystPass = evaluateHysteresisMetrics(nativeHyst, {
    assertion_id: "native_hyst_ok",
    kind: "hysteresis.metrics",
    artifact: "hysteresis.json",
    hc_expected_t: 0.046,
    hc_atol_t: 0.001,
    heb_expected_t: -0.002,
    heb_atol_t: 0.0005,
    max_branch_asymmetry: 0.1,
  });
  assert.equal(nativeHystPass.passed, true);
});

test("Fix Round 1 #6: evaluateStochasticEnsemble enforces ksCriticalValue from confidence_level, p_value, and two-sample KS factor", () => {
  // N = 2000, confidence_level = 0.99 -> D_crit = 1.62762 / sqrt(2000) = 0.03639
  // ks_stat = 0.045 exceeds D_crit (0.03639) even though max_ks_stat = 0.06!
  const critFail = evaluateStochasticEnsemble(
    {
      sample_count: 2000,
      ks_stat: 0.045,
    },
    {
      assertion_id: "ks_crit_enforced",
      kind: "stochastic.ensemble",
      artifact: "ensemble_summary.json",
      confidence_level: 0.99,
      max_ks_stat: 0.06,
    },
  );
  assert.equal(critFail.passed, false);
  assert.equal(critFail.reason, "KS_CRITICAL_VALUE_EXCEEDED");

  // p_value < 1 - confidence_level fails closed
  const pValFail = evaluateStochasticEnsemble(
    {
      sample_count: 2000,
      ks_stat: 0.02,
      p_value: 0.003, // < 0.01
    },
    {
      assertion_id: "ks_pval_enforced",
      kind: "stochastic.ensemble",
      artifact: "ensemble_summary.json",
      confidence_level: 0.99,
    },
  );
  assert.equal(pValFail.passed, false);
  assert.equal(pValFail.reason, "KS_P_VALUE_BELOW_ALPHA");

  // Two-sample KS (n_a = 400, n_b = 400) uses sqrt((400+400)/(400*400)) = sqrt(2/400) -> D_crit ~= 0.11509
  const samplesA = Array.from({ length: 400 }, (_, i) => (i + 0.5) / 400);
  const samplesB = Array.from({ length: 400 }, (_, i) => Math.min(1, (i + 0.5) / 400 + 0.09)); // D_ks ~= 0.09
  // Notice 0.09 > one-sample D_crit (1.62762/20 = 0.08138), so incorrect 1/sqrt(n_a) would FAIL,
  // whereas exact two-sample D_crit (0.11509) PASSES!
  const twoSamplePass = evaluateStochasticEnsemble(
    {
      samples: samplesA,
      reference_samples: samplesB,
    },
    {
      assertion_id: "two_sample_ks_factor",
      kind: "stochastic.ensemble",
      artifact: "ensemble_summary.json",
      confidence_level: 0.99,
    },
  );
  assert.equal(twoSamplePass.passed, true);
});

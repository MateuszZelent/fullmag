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

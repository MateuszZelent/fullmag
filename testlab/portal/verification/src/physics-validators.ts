import type {
  AttemptTelemetrySummary,
  ConvergenceOrderAssertion,
  Field3dCloseAssertion,
  HysteresisMetricsAssertion,
  PerfRegressionAssertion,
  SeriesCloseAssertion,
  SpectrumPeaksAssertion,
  StochasticEnsembleAssertion,
} from "@testlab/contracts";
import {
  TOLERANCE_PROFILES,
  computeMicromagneticEnergyScaleJ,
  energyUnitFactorToJoules,
  evaluateNumericClose,
  extractMicromagneticEnergyScaleInUnit,
  extractMicromagneticEnergyScaleJ,
  isDimensionalEnergyUnit,
  resolveNumericTolerances,
} from "./index.js";

export {
  TOLERANCE_PROFILES,
  computeMicromagneticEnergyScaleJ,
  energyUnitFactorToJoules,
  evaluateNumericClose,
  extractMicromagneticEnergyScaleInUnit,
  extractMicromagneticEnergyScaleJ,
  isDimensionalEnergyUnit,
};

const MU0_SI = 4 * Math.PI * 1e-7;
const DEFAULT_GAMMA_RAD_S_PER_T = 1.7595e11;

export interface AssertionOutcome {
  readonly passed: boolean;
  readonly reason: string | null;
  readonly reasons: readonly string[];
  readonly observed: Record<string, unknown>;
  readonly expected: Record<string, unknown>;
  readonly deviation: Record<string, unknown>;
  readonly toleranceBudgetPct: number | null;
}

export interface SeriesCurve {
  readonly x: readonly number[];
  readonly y: readonly number[];
  readonly unit?: string | null;
  readonly xUnit?: string | null;
}

export interface SeriesAssertionOutcome extends AssertionOutcome {
  readonly relL2Error: number;
  readonly linfError: number;
  readonly l2Error: number;
  readonly rmsError: number;
  readonly lagSeconds: number;
  readonly absLagSeconds: number;
  readonly switchTimeBaselineS: number | null;
  readonly switchTimeCandidateS: number | null;
  readonly switchTimeErrorS: number | null;
  readonly domainCoverage: number;
}

export interface Field3dComparisonEntry {
  readonly assertion_id?: string;
  readonly stage_id?: string | null;
  readonly quantity?: string;
  readonly invariance?: string;
  readonly interior_margin_cells?: number;
  readonly rel_l2_global?: number;
  readonly linf_global?: number;
  readonly rel_l2_interior?: number;
  readonly linf_interior?: number;
  readonly rel_l2_boundary?: number;
  readonly linf_boundary?: number;
  readonly core_shift_nm?: number;
  readonly skyrmion_charge_q?: number;
  readonly skyrmion_charge_ref?: number;
  readonly skyrmion_charge_err?: number;
  readonly max_unit_norm_defect?: number;
  readonly volume_overlap_ratio?: number;
  readonly [key: string]: unknown;
}

export interface Field3dComparisonReport extends Field3dComparisonEntry {
  readonly schema_version?: string;
  readonly by_assertion?: Readonly<Record<string, Field3dComparisonEntry>>;
  readonly assertions?: Readonly<Record<string, Field3dComparisonEntry>>;
}

export interface ConvergencePoint {
  readonly h: number;
  readonly error: number;
}

export interface ConvergenceOrderOutcome extends AssertionOutcome {
  readonly observedOrderP: number;
  readonly rSquared: number;
  readonly monotonicTail: boolean;
  readonly activePointCount: number;
  readonly noiseFloorFilteredCount: number;
  readonly finestError: number | null;
  readonly gciFine: number | null;
  readonly richardsonExtrap: number | null;
  readonly segmentOrders: readonly number[];
}

export interface SpectrumModeEntry {
  readonly mode_index?: number;
  readonly index?: number;
  readonly frequency_ghz?: number;
  readonly frequency_hz?: number;
  readonly frequency_real_hz?: number;
  readonly frequency_imag_hz?: number;
  readonly omega_rad_s?: number;
  readonly angular_frequency_rad_per_s?: number;
  readonly angular_frequency_imag_rad_per_s?: number;
  readonly freq_ghz?: number;
  readonly fwhm_ghz?: number;
  readonly fwhm_hz?: number;
  readonly linewidth_fwhm_hz?: number;
  readonly linewidth_fwhm_ghz?: number;
  readonly linewidth_ghz?: number;
  readonly expected_frequency_ghz?: number;
  readonly expected_fwhm_ghz?: number;
  readonly damping?: number;
  readonly damping_alpha?: number;
  readonly alpha_eff?: number;
  readonly effective_alpha?: number;
  readonly damping_rate_hz?: number;
  readonly damping_rate_per_s?: number;
  readonly expected_damping?: number;
  readonly expected_damping_rate_hz?: number;
  readonly amplitude?: number;
  readonly peak_amplitude?: number;
  readonly [key: string]: unknown;
}

export interface SpectrumDispersionParams {
  readonly b_ext_t?: number;
  readonly h_ext_a_per_m?: number;
  readonly ms_a_per_m?: number;
  readonly gamma_rad_s_per_t?: number;
  readonly ku1_j_per_m3?: number;
  readonly aex_j_per_m?: number;
  readonly thickness_m?: number;
  readonly k_rad_per_m?: number;
  readonly phi_k_rad?: number;
  readonly alpha?: number;
  readonly demag_factors?: readonly [number, number, number];
}

export interface SpectrumArtifact {
  readonly schema_version?: string;
  readonly study_kind?: string;
  readonly mode_count?: number;
  readonly modes?: readonly SpectrumModeEntry[];
  readonly peaks?: readonly SpectrumModeEntry[];
  readonly frequencies_ghz?: readonly number[];
  readonly frequencies_hz?: readonly number[];
  readonly peaks_ghz?: readonly number[];
  readonly expected_peaks_ghz?: readonly number[];
  readonly reference_peaks_ghz?: readonly number[];
  readonly fwhm_ghz?: number;
  readonly expected_fwhm_ghz?: number;
  readonly damping?: number;
  readonly alpha_eff?: number;
  readonly expected_damping?: number;
  readonly kittel_freq_ghz?: number;
  readonly kalinikos_slavin_freq_ghz?: number;
  readonly dispersion_params?: SpectrumDispersionParams;
  readonly [key: string]: unknown;
}

export interface HysteresisPointEntry {
  readonly b_ext_t?: number;
  readonly h_ext_t?: number;
  readonly field_t?: number;
  readonly h_ext_mt?: number;
  readonly h_mt?: number;
  readonly m_parallel?: number;
  readonly m?: number;
  readonly mz?: number;
  readonly mx?: number;
  readonly branch?: string;
  readonly [key: string]: unknown;
}

export interface HysteresisArtifact {
  readonly schema_version?: string;
  readonly study_kind?: string;
  readonly point_count?: number;
  readonly points?: readonly HysteresisPointEntry[];
  readonly ascending?: readonly HysteresisPointEntry[];
  readonly descending?: readonly HysteresisPointEntry[];
  readonly metrics?: Readonly<Record<string, unknown>>;
  readonly hc_t?: number;
  readonly hc_plus_t?: number;
  readonly hc_minus_t?: number;
  readonly hc_left_t?: number;
  readonly hc_right_t?: number;
  readonly heb_t?: number;
  readonly mr?: number;
  readonly mr_plus?: number;
  readonly mr_minus?: number;
  readonly ms_sat?: number;
  readonly loop_area_t?: number;
  readonly loop_area?: number;
  readonly branch_asymmetry?: number;
  readonly branch_symmetry_linf?: number;
  readonly [key: string]: unknown;
}

export interface EnsembleArtifact {
  readonly schema_version?: string;
  readonly sample_count?: number;
  readonly n_samples?: number;
  readonly reference_sample_count?: number;
  readonly samples?: readonly number[];
  readonly reference_samples?: readonly number[];
  readonly ks_stat?: number;
  readonly ks_statistic?: number;
  readonly d_ks?: number;
  readonly p_value?: number;
  readonly ks_p_value?: number;
  readonly mean?: number;
  readonly sample_mean?: number;
  readonly expected_mean?: number;
  readonly variance?: number;
  readonly sample_variance?: number;
  readonly expected_variance?: number;
  readonly [key: string]: unknown;
}

export interface PerfRegressionOptions {
  readonly observedMsPerStep?: number | null;
  readonly solverDurationMs?: number | null;
  readonly stepCount?: number | null;
  readonly hostNodeId?: string | null;
  readonly gpuUuid?: string | null;
  readonly baselineHostNodeId?: string | null;
  readonly baselineGpuUuid?: string | null;
}

function isFiniteNumber(val: unknown): val is number {
  return typeof val === "number" && Number.isFinite(val);
}

function roundBudgetPct(ratio: number | null): number | null {
  if (ratio === null || !Number.isFinite(ratio)) return null;
  return Math.round(ratio * 1000) / 10;
}

function interpolateLinearCurve(
  xs: readonly number[],
  ys: readonly number[],
  targetX: number,
): number {
  const n = xs.length;
  if (n === 0) return Number.NaN;
  if (n === 1) return ys[0]!;
  if (targetX <= xs[0]!) return ys[0]!;
  if (targetX >= xs[n - 1]!) return ys[n - 1]!;

  let lo = 0;
  let hi = n - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (xs[mid]! <= targetX) {
      lo = mid;
    } else {
      hi = mid;
    }
  }
  const x0 = xs[lo]!;
  const x1 = xs[hi]!;
  const y0 = ys[lo]!;
  const y1 = ys[hi]!;
  const span = x1 - x0;
  if (span <= 0) return y0;
  return y0 + ((targetX - x0) / span) * (y1 - y0);
}

function isStrictlyIncreasingCurve(curve: SeriesCurve): boolean {
  const xs = curve.x;
  const ys = curve.y;
  if (!Array.isArray(xs) || !Array.isArray(ys) || xs.length < 2 || xs.length !== ys.length) {
    return false;
  }
  let prevX = xs[0]!;
  if (!Number.isFinite(prevX) || !Number.isFinite(ys[0]!)) {
    return false;
  }
  for (let i = 1; i < xs.length; i += 1) {
    const x = xs[i]!;
    const y = ys[i]!;
    if (!Number.isFinite(x) || !Number.isFinite(y) || !(x > prevX)) {
      return false;
    }
    prevX = x;
  }
  return true;
}

function findZeroCrossingsInDomain(
  xs: readonly number[],
  ys: readonly number[],
  domainStart: number,
  domainEnd: number,
): number[] {
  const crossings: number[] = [];
  let lastNonZeroVal = 0;
  let zeroRunStartIdx = -1;

  for (let i = 0; i < xs.length; i += 1) {
    const x = xs[i]!;
    const y = ys[i]!;
    if (x < domainStart - 1e-30 || x > domainEnd + 1e-30) continue;

    if (y === 0) {
      if (lastNonZeroVal !== 0 && zeroRunStartIdx === -1) {
        zeroRunStartIdx = i;
      }
      continue;
    }

    if (lastNonZeroVal !== 0 && ((lastNonZeroVal > 0 && y < 0) || (lastNonZeroVal < 0 && y > 0))) {
      if (zeroRunStartIdx !== -1) {
        const xZeroStart = xs[zeroRunStartIdx]!;
        const xZeroEnd = xs[i - 1]!;
        const midZero = 0.5 * (xZeroStart + xZeroEnd);
        if (midZero >= domainStart && midZero <= domainEnd) {
          crossings.push(midZero);
        }
      } else if (i > 0) {
        const x0 = xs[i - 1]!;
        const y0 = ys[i - 1]!;
        const frac = -y0 / (y - y0);
        const crossX = x0 + frac * (x - x0);
        if (crossX >= domainStart && crossX <= domainEnd) {
          crossings.push(crossX);
        }
      }
    }

    lastNonZeroVal = y;
    zeroRunStartIdx = -1;
  }

  return crossings;
}

const LAG_MAX_SAMPLES = 256;
const LAG_MAX_FFT = 512;
const FFT_BITREV = new Uint16Array(LAG_MAX_FFT);
{
  for (let i = 1, j = 0; i < LAG_MAX_FFT; i += 1) {
    let bit = LAG_MAX_FFT >> 1;
    while (j & bit) {
      j ^= bit;
      bit >>= 1;
    }
    j ^= bit;
    FFT_BITREV[i] = j;
  }
}

const FFT_TWIDDLE_COS = new Float64Array(LAG_MAX_FFT);
const FFT_TWIDDLE_SIN = new Float64Array(LAG_MAX_FFT);
{
  for (let len = 2; len <= LAG_MAX_FFT; len <<= 1) {
    const half = len >> 1;
    const step = (2 * Math.PI) / len;
    for (let j = 0; j < half; j += 1) {
      const ang = step * j;
      FFT_TWIDDLE_COS[half + j] = Math.cos(ang);
      FFT_TWIDDLE_SIN[half + j] = Math.sin(ang);
    }
  }
}

function fftInPlaceFixed(re: Float64Array, im: Float64Array, inverse: boolean): void {
  const n = LAG_MAX_FFT;
  for (let i = 1; i < n; i += 1) {
    const j = FFT_BITREV[i]!;
    if (i < j) {
      const tr = re[i]!;
      re[i] = re[j]!;
      re[j] = tr;
      const ti = im[i]!;
      im[i] = im[j]!;
      im[j] = ti;
    }
  }
  const sign = inverse ? 1 : -1;
  for (let len = 2; len <= n; len <<= 1) {
    const half = len >> 1;
    for (let i = 0; i < n; i += len) {
      for (let j = 0; j < half; j += 1) {
        const wRe = FFT_TWIDDLE_COS[half + j]!;
        const wIm = sign * FFT_TWIDDLE_SIN[half + j]!;
        const uIdx = i + j;
        const vIdx = uIdx + half;
        const rv = re[vIdx]!;
        const iv = im[vIdx]!;
        const vr = rv * wRe - iv * wIm;
        const vi = rv * wIm + iv * wRe;
        const ur = re[uIdx]!;
        const ui = im[uIdx]!;
        re[uIdx] = ur + vr;
        im[uIdx] = ui + vi;
        re[vIdx] = ur - vr;
        im[vIdx] = ui - vi;
      }
    }
  }
  if (inverse) {
    const invN = 1 / n;
    for (let i = 0; i < n; i += 1) {
      re[i] = re[i]! * invN;
      im[i] = im[i]! * invN;
    }
  }
}

function sampleMonotonicCurveInto(
  xs: readonly number[],
  ys: readonly number[],
  targetX: Float64Array,
  targetLen: number,
  out: Float64Array,
): void {
  const n = xs.length;
  const xFirst = xs[0]!;
  const xLast = xs[n - 1]!;
  let seg = 0;
  for (let i = 0; i < targetLen; i += 1) {
    const x = targetX[i]!;
    if (x <= xFirst) {
      out[i] = ys[0]!;
      continue;
    }
    if (x >= xLast) {
      out[i] = ys[n - 1]!;
      continue;
    }
    while (seg + 1 < n - 1 && xs[seg + 1]! < x) {
      seg += 1;
    }
    const x0 = xs[seg]!;
    const x1 = xs[seg + 1]!;
    const span = x1 - x0;
    out[i] = span <= 0 ? ys[seg]! : ys[seg]! + ((x - x0) / span) * (ys[seg + 1]! - ys[seg]!);
  }
}

function evalWindowPearsonCorrelation(
  k: number,
  sampleCount: number,
  fftLen: number,
  prefB: Float64Array,
  prefB2: Float64Array,
  prefC: Float64Array,
  prefC2: Float64Array,
  crossRe: Float64Array,
  minWinVarB: number,
  minWinVarC: number,
): number {
  const i0 = k < 0 ? -k : 0;
  const i1 = k > 0 ? sampleCount - 1 - k : sampleCount - 1;
  const m = i1 - i0 + 1;
  if (m < 8) return Number.NaN;
  const j0 = i0 + k;
  const j1 = i1 + k;

  const sumB = prefB[i1 + 1]! - prefB[i0]!;
  const sumB2 = prefB2[i1 + 1]! - prefB2[i0]!;
  const sumC = prefC[j1 + 1]! - prefC[j0]!;
  const sumC2 = prefC2[j1 + 1]! - prefC2[j0]!;

  const sBB = sumB2 - (sumB * sumB) / m;
  const sCC = sumC2 - (sumC * sumC) / m;
  if (!(sBB > minWinVarB) || !(sCC > minWinVarC)) {
    return Number.NaN;
  }
  const crossBC = crossRe[k >= 0 ? k : fftLen + k]!;
  const sBC = crossBC - (sumB * sumC) / m;
  const denom = Math.sqrt(sBB * sCC);
  return denom > 0 ? sBC / denom : Number.NaN;
}

const lagGridBuf = new Float64Array(LAG_MAX_SAMPLES);
const lagBSamplesBuf = new Float64Array(LAG_MAX_SAMPLES);
const lagCSamplesBuf = new Float64Array(LAG_MAX_SAMPLES);
const lagPrefBBuf = new Float64Array(LAG_MAX_SAMPLES + 1);
const lagPrefB2Buf = new Float64Array(LAG_MAX_SAMPLES + 1);
const lagPrefCBuf = new Float64Array(LAG_MAX_SAMPLES + 1);
const lagPrefC2Buf = new Float64Array(LAG_MAX_SAMPLES + 1);
const lagReZBuf = new Float64Array(LAG_MAX_FFT);
const lagImZBuf = new Float64Array(LAG_MAX_FFT);
const lagCrossReBuf = new Float64Array(LAG_MAX_FFT);
const lagCrossImBuf = new Float64Array(LAG_MAX_FFT);
const lagRValuesBuf = new Float64Array(LAG_MAX_SAMPLES * 2 + 1);

function estimateCrossCorrelationLagSeconds(
  baseline: SeriesCurve,
  candidate: SeriesCurve,
  domainStart: number,
  domainEnd: number,
  hasLagConstraint: boolean,
): number {
  if (!hasLagConstraint) return 0;
  const span = domainEnd - domainStart;
  if (!(span > 0)) return 0;

  const sampleCount = LAG_MAX_SAMPLES;
  const fftLen = LAG_MAX_FFT;
  const dt = span / (sampleCount - 1);
  for (let i = 0; i < sampleCount; i += 1) {
    lagGridBuf[i] = i === sampleCount - 1 ? domainEnd : domainStart + i * dt;
  }
  sampleMonotonicCurveInto(baseline.x, baseline.y, lagGridBuf, sampleCount, lagBSamplesBuf);
  sampleMonotonicCurveInto(candidate.x, candidate.y, lagGridBuf, sampleCount, lagCSamplesBuf);

  lagPrefBBuf[0] = 0;
  lagPrefB2Buf[0] = 0;
  lagPrefCBuf[0] = 0;
  lagPrefC2Buf[0] = 0;
  lagReZBuf.fill(0, sampleCount);
  lagImZBuf.fill(0, sampleCount);

  for (let i = 0; i < sampleCount; i += 1) {
    const vb = lagBSamplesBuf[i]!;
    const vc = lagCSamplesBuf[i]!;
    lagPrefBBuf[i + 1] = lagPrefBBuf[i]! + vb;
    lagPrefB2Buf[i + 1] = lagPrefB2Buf[i]! + vb * vb;
    lagPrefCBuf[i + 1] = lagPrefCBuf[i]! + vc;
    lagPrefC2Buf[i + 1] = lagPrefC2Buf[i]! + vc * vc;
    // Pack two real signals into one complex signal Z[i] = b[i] + i * c[i]
    lagReZBuf[i] = vb;
    lagImZBuf[i] = vc;
  }

  const totalSumB = lagPrefBBuf[sampleCount]!;
  const totalSumC = lagPrefCBuf[sampleCount]!;
  const varB0 = lagPrefB2Buf[sampleCount]! - (totalSumB * totalSumB) / sampleCount;
  const varC0 = lagPrefC2Buf[sampleCount]! - (totalSumC * totalSumC) / sampleCount;
  if (!(varB0 > 0) || !(varC0 > 0)) {
    return 0;
  }
  const minWinVarB = 1e-10 * varB0;
  const minWinVarC = 1e-10 * varC0;

  // Single forward FFT extracts both B[w] and C[w] via conjugate symmetry!
  fftInPlaceFixed(lagReZBuf, lagImZBuf, false);
  for (let w = 0; w < fftLen; w += 1) {
    const mIdx = w === 0 ? 0 : fftLen - w;
    const zr = lagReZBuf[w]!;
    const zi = lagImZBuf[w]!;
    const zmr = lagReZBuf[mIdx]!;
    const zmi = lagImZBuf[mIdx]!;
    const br = 0.5 * (zr + zmr);
    const bi = 0.5 * (zi - zmi);
    const cr = 0.5 * (zi + zmi);
    const ci = 0.5 * (zmr - zr);
    // conj(B) * C
    lagCrossReBuf[w] = br * cr + bi * ci;
    lagCrossImBuf[w] = br * ci - bi * cr;
  }
  fftInPlaceFixed(lagCrossReBuf, lagCrossImBuf, true);

  const maxLagIdx = Math.floor((sampleCount - 1) * 0.45);
  const centerOffset = maxLagIdx;
  let globalMaxR = -Infinity;

  for (let k = -maxLagIdx; k <= maxLagIdx; k += 1) {
    const r = evalWindowPearsonCorrelation(
      k,
      sampleCount,
      fftLen,
      lagPrefBBuf,
      lagPrefB2Buf,
      lagPrefCBuf,
      lagPrefC2Buf,
      lagCrossReBuf,
      minWinVarB,
      minWinVarC,
    );
    lagRValuesBuf[k + centerOffset] = r;
    if (!Number.isNaN(r) && r > globalMaxR) {
      globalMaxR = r;
    }
  }
  if (!Number.isFinite(globalMaxR)) return 0;

  // Select the principal (smallest |k|) local maximum within 2e-3 of globalMaxR
  // so periodic trajectories select the fundamental phase lag rather than lag +/- T_period.
  const nearPeakFloor = globalMaxR - 2e-3;
  let bestK = 0;
  let foundLocalPeak = false;
  const checkLocalPeak = (k: number): boolean => {
    const r = lagRValuesBuf[k + centerOffset]!;
    if (Number.isNaN(r) || r < nearPeakFloor) return false;
    const rLeft = k > -maxLagIdx ? lagRValuesBuf[k - 1 + centerOffset]! : -Infinity;
    const rRight = k < maxLagIdx ? lagRValuesBuf[k + 1 + centerOffset]! : -Infinity;
    return (Number.isNaN(rLeft) || r >= rLeft) && (Number.isNaN(rRight) || r >= rRight);
  };
  for (let absK = 0; absK <= maxLagIdx; absK += 1) {
    if (absK === 0) {
      if (checkLocalPeak(0)) {
        bestK = 0;
        foundLocalPeak = true;
        break;
      }
      continue;
    }
    const okPos = checkLocalPeak(absK);
    const okNeg = checkLocalPeak(-absK);
    if (okPos && okNeg) {
      bestK =
        lagRValuesBuf[absK + centerOffset]! >= lagRValuesBuf[-absK + centerOffset]!
          ? absK
          : -absK;
      foundLocalPeak = true;
      break;
    }
    if (okPos) {
      bestK = absK;
      foundLocalPeak = true;
      break;
    }
    if (okNeg) {
      bestK = -absK;
      foundLocalPeak = true;
      break;
    }
  }
  if (!foundLocalPeak) {
    for (let k = -maxLagIdx; k <= maxLagIdx; k += 1) {
      if (lagRValuesBuf[k + centerOffset] === globalMaxR) {
        bestK = k;
        break;
      }
    }
  }

  let subSampleShift = 0;
  if (bestK > -maxLagIdx && bestK < maxLagIdx) {
    const bestR = lagRValuesBuf[bestK + centerOffset]!;
    const left = lagRValuesBuf[bestK - 1 + centerOffset]!;
    const right = lagRValuesBuf[bestK + 1 + centerOffset]!;
    if (!Number.isNaN(left) && !Number.isNaN(right)) {
      const denom = 2 * (left - 2 * bestR + right);
      if (denom < 0 && Number.isFinite(denom)) {
        const delta = (left - right) / denom;
        if (delta >= -0.5 && delta <= 0.5) {
          subSampleShift = delta;
        }
      }
    }
  }

  return (bestK + subSampleShift) * dt;
}

// TableAutoSave may already have emitted the endpoint when the MuMax3 worker
// appends TableSave(). Collapse exactly one identical (time, value) pair for
// this metric without modifying the recorded series or sorting any other rows.
function withoutRepeatedOracleEndpoint(curve: SeriesCurve): SeriesCurve {
  const { x, y } = curve;
  if (!Array.isArray(x) || !Array.isArray(y) || x.length < 3 || x.length !== y.length) {
    return curve;
  }
  const last = x.length - 1;
  if (x[last] !== x[last - 1] || y[last] !== y[last - 1]) return curve;
  return { ...curve, x: x.slice(0, last), y: y.slice(0, last) };
}

/**
 * Evaluates full trajectory closeness (`series.close`): domain coverage >= 0.98,
 * continuous piecewise-linear relative L2 & L_inf norms, cross-correlation phase lag |Delta t_lag|,
 * and linearly interpolated zero-crossing switching time |Delta t_switch|.
 */
export function evaluateSeriesClose(
  rawBaseline: SeriesCurve,
  candidate: SeriesCurve,
  rule: SeriesCloseAssertion,
): SeriesAssertionOutcome {
  const baseline = rule.baseline_source === "oracle_mumax3"
    ? withoutRepeatedOracleEndpoint(rawBaseline)
    : rawBaseline;
  const expectedUnit = rule.unit.trim();
  const baseUnit = baseline.unit ? baseline.unit.trim() : expectedUnit;
  const candUnit = candidate.unit ? candidate.unit.trim() : expectedUnit;
  if (
    expectedUnit &&
    ((baseUnit && baseUnit !== expectedUnit) || (candUnit && candUnit !== expectedUnit))
  ) {
    return {
      passed: false,
      reason: "UNIT_MISMATCH",
      reasons: ["UNIT_MISMATCH"],
      relL2Error: Number.NaN,
      linfError: Number.NaN,
      l2Error: Number.NaN,
      rmsError: Number.NaN,
      lagSeconds: Number.NaN,
      absLagSeconds: Number.NaN,
      switchTimeBaselineS: null,
      switchTimeCandidateS: null,
      switchTimeErrorS: null,
      domainCoverage: 0,
      observed: { unit: candUnit },
      expected: { unit: expectedUnit },
      deviation: { reason: "UNIT_MISMATCH", baseline_unit: baseUnit, candidate_unit: candUnit },
      toleranceBudgetPct: null,
    };
  }

  if (!isStrictlyIncreasingCurve(baseline) || !isStrictlyIncreasingCurve(candidate)) {
    return {
      passed: false,
      reason: "INVALID_SERIES_DATA",
      reasons: ["INVALID_SERIES_DATA"],
      relL2Error: Number.NaN,
      linfError: Number.NaN,
      l2Error: Number.NaN,
      rmsError: Number.NaN,
      lagSeconds: Number.NaN,
      absLagSeconds: Number.NaN,
      switchTimeBaselineS: null,
      switchTimeCandidateS: null,
      switchTimeErrorS: null,
      domainCoverage: 0,
      observed: {},
      expected: { metric: rule.metric, unit: rule.unit },
      deviation: { reason: "INVALID_SERIES_DATA" },
      toleranceBudgetPct: null,
    };
  }

  const baseStart = baseline.x[0]!;
  const baseEnd = baseline.x[baseline.x.length - 1]!;
  const candStart = candidate.x[0]!;
  const candEnd = candidate.x[candidate.x.length - 1]!;
  const domainStart = Math.max(baseStart, candStart);
  const domainEnd = Math.min(baseEnd, candEnd);
  const overlapSpan = Math.max(0, domainEnd - domainStart);
  const unionSpan = Math.max(baseEnd, candEnd) - Math.min(baseStart, candStart);
  const domainCoverage = unionSpan > 0 ? overlapSpan / unionSpan : 0;
  const minDomainCoverage = rule.min_domain_coverage ?? 0.98;

  if (overlapSpan <= 0 || domainCoverage < minDomainCoverage) {
    return {
      passed: false,
      reason: "INSUFFICIENT_DOMAIN_COVERAGE",
      reasons: ["INSUFFICIENT_DOMAIN_COVERAGE"],
      relL2Error: Number.NaN,
      linfError: Number.NaN,
      l2Error: Number.NaN,
      rmsError: Number.NaN,
      lagSeconds: Number.NaN,
      absLagSeconds: Number.NaN,
      switchTimeBaselineS: null,
      switchTimeCandidateS: null,
      switchTimeErrorS: null,
      domainCoverage,
      observed: { domain_coverage: domainCoverage, candidate_span: [candStart, candEnd] },
      expected: { min_domain_coverage: minDomainCoverage, baseline_span: [baseStart, baseEnd] },
      deviation: {
        reason: "INSUFFICIENT_DOMAIN_COVERAGE",
        domain_coverage: domainCoverage,
        min_domain_coverage: minDomainCoverage,
      },
      toleranceBudgetPct: null,
    };
  }

  let linfError = 0;
  let diffSqIntegral = 0;
  let baseSqIntegral = 0;
  let sharedGrid = baseline.x === candidate.x;
  if (!sharedGrid && baseline.x.length === candidate.x.length) {
    sharedGrid = true;
    for (let i = 0; i < baseline.x.length; i += 1) {
      if (baseline.x[i] !== candidate.x[i]) {
        sharedGrid = false;
        break;
      }
    }
  }

  if (sharedGrid) {
    const xs = baseline.x;
    const bys = baseline.y;
    const cys = candidate.y;
    const nPts = xs.length;
    if (nPts > 0) {
      let b0 = bys[0]!;
      let d0 = cys[0]! - b0;
      const abs0 = Math.abs(d0);
      if (abs0 > linfError) linfError = abs0;
      let x0 = xs[0]!;
      for (let i = 0; i < nPts - 1; i += 1) {
        const x1 = xs[i + 1]!;
        const dx3 = (x1 - x0) / 3;
        const b1 = bys[i + 1]!;
        const d1 = cys[i + 1]! - b1;
        const absD = Math.abs(d1);
        if (absD > linfError) linfError = absD;
        diffSqIntegral += dx3 * (d0 * d0 + d0 * d1 + d1 * d1);
        baseSqIntegral += dx3 * (b0 * b0 + b0 * b1 + b1 * b1);
        x0 = x1;
        b0 = b1;
        d0 = d1;
      }
    }
  } else {
    const maxMergedCap = baseline.x.length + candidate.x.length + 2;
    const mergedXBuf = new Float64Array(maxMergedCap);
    let mergedLen = 0;
    let iBase = 0;
    let iCand = 0;
    while (iBase < baseline.x.length && baseline.x[iBase]! < domainStart) iBase += 1;
    while (iCand < candidate.x.length && candidate.x[iCand]! < domainStart) iCand += 1;
    mergedXBuf[mergedLen++] = domainStart;
    while (iBase < baseline.x.length || iCand < candidate.x.length) {
      const xb = iBase < baseline.x.length ? baseline.x[iBase]! : Infinity;
      const xc = iCand < candidate.x.length ? candidate.x[iCand]! : Infinity;
      const x = xb <= xc ? xb : xc;
      if (x > domainEnd) break;
      if (x > mergedXBuf[mergedLen - 1]!) {
        mergedXBuf[mergedLen++] = x;
      }
      if (x === xb) iBase += 1;
      if (x === xc) iCand += 1;
    }
    if (mergedXBuf[mergedLen - 1]! < domainEnd) {
      mergedXBuf[mergedLen++] = domainEnd;
    }

    const baseVals = new Float64Array(mergedLen);
    const candVals = new Float64Array(mergedLen);
    const diffVals = new Float64Array(mergedLen);
    sampleMonotonicCurveInto(baseline.x, baseline.y, mergedXBuf, mergedLen, baseVals);
    sampleMonotonicCurveInto(candidate.x, candidate.y, mergedXBuf, mergedLen, candVals);
    for (let i = 0; i < mergedLen; i += 1) {
      const d = candVals[i]! - baseVals[i]!;
      diffVals[i] = d;
      const absD = Math.abs(d);
      if (absD > linfError) {
        linfError = absD;
      }
    }

    for (let i = 0; i < mergedLen - 1; i += 1) {
      const dx = mergedXBuf[i + 1]! - mergedXBuf[i]!;
      const d0 = diffVals[i]!;
      const d1 = diffVals[i + 1]!;
      const b0 = baseVals[i]!;
      const b1 = baseVals[i + 1]!;
      diffSqIntegral += (dx / 3) * (d0 * d0 + d0 * d1 + d1 * d1);
      baseSqIntegral += (dx / 3) * (b0 * b0 + b0 * b1 + b1 * b1);
    }
  }

  const l2Error = Math.sqrt(Math.max(0, diffSqIntegral));
  const baseL2 = Math.sqrt(Math.max(0, baseSqIntegral));
  const rmsError = l2Error / Math.sqrt(overlapSpan);
  const relL2Error = baseL2 > 0 ? l2Error / baseL2 : l2Error === 0 ? 0 : Infinity;

  const lagSeconds = estimateCrossCorrelationLagSeconds(
    baseline,
    candidate,
    domainStart,
    domainEnd,
    rule.max_lag_s !== undefined && rule.max_lag_s !== null,
  );
  const absLagSeconds = Math.abs(lagSeconds);

  const needsSwitchCheck =
    rule.max_switch_time_err_s !== undefined && rule.max_switch_time_err_s !== null;
  const baseCrossings = needsSwitchCheck
    ? findZeroCrossingsInDomain(baseline.x, baseline.y, domainStart, domainEnd)
    : null;
  const candCrossings = needsSwitchCheck
    ? findZeroCrossingsInDomain(candidate.x, candidate.y, domainStart, domainEnd)
    : null;
  const switchTimeBaselineS =
    baseCrossings && baseCrossings.length > 0 ? baseCrossings[0]! : null;
  const switchTimeCandidateS =
    candCrossings && candCrossings.length > 0 ? candCrossings[0]! : null;
  const switchTimeErrorS =
    switchTimeBaselineS !== null && switchTimeCandidateS !== null
      ? Math.abs(switchTimeCandidateS - switchTimeBaselineS)
      : null;

  const profDefaults = rule.tolerance_profile ? TOLERANCE_PROFILES[rule.tolerance_profile] : null;
  const maxRelL2 =
    rule.max_rel_l2 === 0 && profDefaults ? profDefaults.rtol : rule.max_rel_l2;
  const maxLinf = rule.max_linf === 0 && profDefaults ? profDefaults.atol : rule.max_linf;

  const reasons: string[] = [];
  let maxBudgetRatio = 0;

  if (!isFiniteNumber(maxRelL2) || maxRelL2 < 0 || !isFiniteNumber(maxLinf) || maxLinf < 0) {
    reasons.push("INVALID_TOLERANCE");
  } else {
    if (relL2Error > maxRelL2) {
      reasons.push("REL_L2_EXCEEDED");
    }
    if (maxRelL2 > 0) {
      maxBudgetRatio = Math.max(maxBudgetRatio, relL2Error / maxRelL2);
    } else if (relL2Error > 0) {
      maxBudgetRatio = Infinity;
    }

    if (linfError > maxLinf) {
      reasons.push("LINF_EXCEEDED");
    }
    if (maxLinf > 0) {
      maxBudgetRatio = Math.max(maxBudgetRatio, linfError / maxLinf);
    } else if (linfError > 0) {
      maxBudgetRatio = Infinity;
    }
  }

  if (rule.max_lag_s !== undefined && rule.max_lag_s !== null) {
    if (!isFiniteNumber(rule.max_lag_s) || rule.max_lag_s < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else {
      if (absLagSeconds > rule.max_lag_s) {
        reasons.push("PHASE_LAG_EXCEEDED");
      }
      if (rule.max_lag_s > 0) {
        maxBudgetRatio = Math.max(maxBudgetRatio, absLagSeconds / rule.max_lag_s);
      }
    }
  }

  if (rule.max_switch_time_err_s !== undefined && rule.max_switch_time_err_s !== null) {
    if (!isFiniteNumber(rule.max_switch_time_err_s) || rule.max_switch_time_err_s < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (switchTimeErrorS === null) {
      reasons.push("SWITCH_CROSSING_MISSING");
    } else {
      if (switchTimeErrorS > rule.max_switch_time_err_s) {
        reasons.push("SWITCH_TIME_EXCEEDED");
      }
      if (rule.max_switch_time_err_s > 0) {
        maxBudgetRatio = Math.max(maxBudgetRatio, switchTimeErrorS / rule.max_switch_time_err_s);
      }
    }
  }

  const passed = reasons.length === 0;
  return {
    passed,
    reason: reasons[0] ?? null,
    reasons,
    relL2Error,
    linfError,
    l2Error,
    rmsError,
    lagSeconds,
    absLagSeconds,
    switchTimeBaselineS,
    switchTimeCandidateS,
    switchTimeErrorS,
    domainCoverage,
    observed: {
      metric: rule.metric,
      unit: rule.unit,
      rel_l2_error: relL2Error,
      linf_error: linfError,
      rms_error: rmsError,
      lag_s: lagSeconds,
      abs_lag_s: absLagSeconds,
      switch_time_s: switchTimeCandidateS,
      switch_time_err_s: switchTimeErrorS,
      domain_coverage: domainCoverage,
    },
    expected: {
      metric: rule.metric,
      unit: rule.unit,
      baseline_source: rule.baseline_source,
      max_rel_l2: maxRelL2,
      max_linf: maxLinf,
      max_lag_s: rule.max_lag_s ?? null,
      max_switch_time_err_s: rule.max_switch_time_err_s ?? null,
      min_domain_coverage: minDomainCoverage,
      baseline_switch_time_s: switchTimeBaselineS,
    },
    deviation: {
      reason: reasons[0] ?? null,
      reasons,
      rel_l2_error: relL2Error,
      linf_error: linfError,
      abs_lag_s: absLagSeconds,
      switch_time_err_s: switchTimeErrorS,
      domain_coverage: domainCoverage,
    },
    toleranceBudgetPct: roundBudgetPct(maxBudgetRatio),
  };
}

/**
 * Evaluates worker-computed 3D spatial reduction metrics (`field3d_comparison.json`)
 * against `field3d.close` global, interior, core-shift, topological-charge, norm-defect,
 * and volume-overlap thresholds.
 */
export function evaluateField3dClose(
  report: Field3dComparisonReport,
  rule: Field3dCloseAssertion,
): AssertionOutcome {
  if (!report || typeof report !== "object") {
    return {
      passed: false,
      reason: "INVALID_FIELD3D_REPORT",
      reasons: ["INVALID_FIELD3D_REPORT"],
      observed: {},
      expected: { quantity: rule.quantity, invariance: rule.invariance },
      deviation: { reason: "INVALID_FIELD3D_REPORT" },
      toleranceBudgetPct: null,
    };
  }

  const byAssertion =
    report.by_assertion && typeof report.by_assertion === "object"
      ? report.by_assertion
      : report.assertions && typeof report.assertions === "object"
        ? report.assertions
        : null;

  let entry: Field3dComparisonEntry | null = null;
  if (byAssertion !== null) {
    entry = Object.prototype.hasOwnProperty.call(byAssertion, rule.assertion_id)
      ? (byAssertion[rule.assertion_id] ?? null)
      : null;
  } else if (
    typeof report.assertion_id === "string" &&
    report.assertion_id.trim().length > 0 &&
    report.assertion_id.trim() !== rule.assertion_id.trim()
  ) {
    entry = null;
  } else {
    entry = report;
  }

  if (!entry || typeof entry !== "object") {
    return {
      passed: false,
      reason: "MISSING_ASSERTION_ENTRY",
      reasons: ["MISSING_ASSERTION_ENTRY"],
      observed: {},
      expected: { assertion_id: rule.assertion_id, quantity: rule.quantity },
      deviation: { reason: "MISSING_ASSERTION_ENTRY", assertion_id: rule.assertion_id },
      toleranceBudgetPct: null,
    };
  }

  const reasons: string[] = [];
  if (
    typeof rule.stage_id === "string" &&
    rule.stage_id.trim().length > 0 &&
    typeof entry.stage_id === "string" &&
    entry.stage_id.trim().length > 0 &&
    entry.stage_id.trim() !== rule.stage_id.trim()
  ) {
    reasons.push("STAGE_MISMATCH");
  }
  if (
    typeof entry.quantity === "string" &&
    entry.quantity.trim().length > 0 &&
    rule.quantity.trim().length > 0 &&
    entry.quantity.trim() !== rule.quantity.trim()
  ) {
    reasons.push("QUANTITY_MISMATCH");
  }
  if (
    typeof entry.invariance === "string" &&
    entry.invariance.trim().length > 0 &&
    rule.invariance &&
    entry.invariance.trim() !== rule.invariance
  ) {
    reasons.push("INVARIANCE_MISMATCH");
  }

  if (rule.min_volume_overlap_ratio !== undefined && rule.min_volume_overlap_ratio !== null) {
    if (!isFiniteNumber(entry.volume_overlap_ratio)) {
      reasons.push("MISSING_FIELD3D_METRIC:volume_overlap_ratio");
    } else if (entry.volume_overlap_ratio < rule.min_volume_overlap_ratio) {
      reasons.push("VOLUME_OVERLAP_BELOW_THRESHOLD");
    }
  } else if (
    entry.volume_overlap_ratio !== undefined &&
    (!isFiniteNumber(entry.volume_overlap_ratio) || entry.volume_overlap_ratio <= 0)
  ) {
    reasons.push("VOLUME_OVERLAP_BELOW_THRESHOLD");
  }

  const thresholdSpecs: ReadonlyArray<{
    readonly ruleVal: number | null | undefined;
    readonly metricKey: keyof Field3dComparisonEntry;
    readonly failCode: string;
  }> = [
    {
      ruleVal: rule.max_rel_l2_global,
      metricKey: "rel_l2_global",
      failCode: "REL_L2_GLOBAL_EXCEEDED",
    },
    {
      ruleVal: rule.max_linf_global,
      metricKey: "linf_global",
      failCode: "LINF_GLOBAL_EXCEEDED",
    },
    {
      ruleVal: rule.max_rel_l2_interior,
      metricKey: "rel_l2_interior",
      failCode: "REL_L2_INTERIOR_EXCEEDED",
    },
    {
      ruleVal: rule.max_linf_interior,
      metricKey: "linf_interior",
      failCode: "LINF_INTERIOR_EXCEEDED",
    },
    {
      ruleVal: rule.max_core_shift_nm,
      metricKey: "core_shift_nm",
      failCode: "CORE_SHIFT_EXCEEDED",
    },
    {
      ruleVal: rule.max_skyrmion_charge_err,
      metricKey: "skyrmion_charge_err",
      failCode: "SKYRMION_CHARGE_ERR_EXCEEDED",
    },
    {
      ruleVal: rule.max_unit_norm_defect,
      metricKey: "max_unit_norm_defect",
      failCode: "UNIT_NORM_DEFECT_EXCEEDED",
    },
  ];

  let activeChecks = 0;
  let maxBudgetRatio = 0;

  for (const spec of thresholdSpecs) {
    if (spec.ruleVal === undefined || spec.ruleVal === null) continue;
    activeChecks += 1;
    if (!isFiniteNumber(spec.ruleVal) || spec.ruleVal < 0) {
      reasons.push("INVALID_TOLERANCE");
      continue;
    }
    const rawMetric = entry[spec.metricKey];
    if (!isFiniteNumber(rawMetric) || rawMetric < 0) {
      reasons.push(`MISSING_FIELD3D_METRIC:${String(spec.metricKey)}`);
      continue;
    }
    if (rawMetric > spec.ruleVal) {
      reasons.push(spec.failCode);
    }
    if (spec.ruleVal > 0) {
      maxBudgetRatio = Math.max(maxBudgetRatio, rawMetric / spec.ruleVal);
    } else if (rawMetric > 0) {
      maxBudgetRatio = Infinity;
    }
  }

  if (activeChecks === 0 && rule.tolerance_profile) {
    const profTol = TOLERANCE_PROFILES[rule.tolerance_profile]?.rtol;
    if (isFiniteNumber(profTol)) {
      activeChecks += 1;
      const rawInterior = entry.rel_l2_interior;
      if (!isFiniteNumber(rawInterior) || rawInterior < 0) {
        reasons.push("MISSING_FIELD3D_METRIC:rel_l2_interior");
      } else {
        if (rawInterior > profTol) {
          reasons.push("REL_L2_INTERIOR_EXCEEDED");
        }
        maxBudgetRatio = Math.max(maxBudgetRatio, rawInterior / profTol);
      }
    }
  }

  if (activeChecks === 0) {
    reasons.push("NO_THRESHOLDS_CONFIGURED");
  }

  const passed = reasons.length === 0;
  return {
    passed,
    reason: reasons[0] ?? null,
    reasons,
    observed: {
      quantity: entry.quantity ?? rule.quantity,
      invariance: entry.invariance ?? rule.invariance,
      rel_l2_global: entry.rel_l2_global ?? null,
      linf_global: entry.linf_global ?? null,
      rel_l2_interior: entry.rel_l2_interior ?? null,
      linf_interior: entry.linf_interior ?? null,
      core_shift_nm: entry.core_shift_nm ?? null,
      skyrmion_charge_err: entry.skyrmion_charge_err ?? null,
      max_unit_norm_defect: entry.max_unit_norm_defect ?? null,
      volume_overlap_ratio: entry.volume_overlap_ratio ?? null,
    },
    expected: {
      quantity: rule.quantity,
      invariance: rule.invariance,
      baseline_source: rule.baseline_source,
      max_rel_l2_global: rule.max_rel_l2_global ?? null,
      max_linf_global: rule.max_linf_global ?? null,
      max_rel_l2_interior: rule.max_rel_l2_interior ?? null,
      max_linf_interior: rule.max_linf_interior ?? null,
      max_core_shift_nm: rule.max_core_shift_nm ?? null,
      max_skyrmion_charge_err: rule.max_skyrmion_charge_err ?? null,
      max_unit_norm_defect: rule.max_unit_norm_defect ?? null,
      min_volume_overlap_ratio: rule.min_volume_overlap_ratio ?? null,
    },
    deviation: {
      reason: reasons[0] ?? null,
      reasons,
      rel_l2_global: entry.rel_l2_global ?? null,
      rel_l2_interior: entry.rel_l2_interior ?? null,
      linf_interior: entry.linf_interior ?? null,
      core_shift_nm: entry.core_shift_nm ?? null,
    },
    toleranceBudgetPct: roundBudgetPct(maxBudgetRatio),
  };
}

/**
 * Evaluates spatial/temporal asymptotic convergence order (`convergence.order`):
 * trims trailing fine-grid machine noise floor (`noise_floor ?? 1e-14`), checks monotonic
 * error reduction on the last 3 active grids, computes OLS log-log slope `p` & `R^2`,
 * Richardson continuum extrapolation, and Roache's Grid Convergence Index (`gciFine`).
 */
export function evaluateConvergenceOrder(
  points: readonly ConvergencePoint[],
  rule: ConvergenceOrderAssertion,
): ConvergenceOrderOutcome {
  if (
    !Array.isArray(points) ||
    points.length < 2 ||
    points.some((p) => !isFiniteNumber(p.h) || p.h <= 0 || !isFiniteNumber(p.error) || p.error < 0)
  ) {
    return {
      passed: false,
      reason: "INVALID_CONVERGENCE_POINTS",
      reasons: ["INVALID_CONVERGENCE_POINTS"],
      observedOrderP: Number.NaN,
      rSquared: 0,
      monotonicTail: false,
      activePointCount: 0,
      noiseFloorFilteredCount: 0,
      finestError: null,
      gciFine: null,
      richardsonExtrap: null,
      segmentOrders: [],
      observed: {},
      expected: { metric: rule.metric, min_order_p: rule.min_order_p },
      deviation: { reason: "INVALID_CONVERGENCE_POINTS" },
      toleranceBudgetPct: null,
    };
  }

  const byStep = new Map<number, number[]>();
  for (const pt of points) {
    const arr = byStep.get(pt.h) ?? [];
    arr.push(pt.error);
    byStep.set(pt.h, arr);
  }

  // Sort coarsest (largest h) to finest (smallest h) with median error per h
  const sortedAll = [...byStep.entries()]
    .sort(([hA], [hB]) => hB - hA)
    .map(([h, errs]) => {
      errs.sort((a, b) => a - b);
      const mid = Math.floor(errs.length / 2);
      const low = errs[Math.floor((errs.length - 1) / 2)]!;
      return { h, error: low + (errs[mid]! - low) / 2 };
    });

  const finestError = sortedAll[sortedAll.length - 1]?.error ?? null;
  const noiseFloor = rule.noise_floor ?? 1e-14;
  const minR2 = rule.min_r2 ?? 0.98;
  const requireMonotonicTail = rule.require_monotonic_tail ?? true;

  // Strip ONLY the fine-grid noise-floor tail so coarse accidental cancellation cannot hide divergence
  let activeEnd = sortedAll.length;
  while (activeEnd > 0 && sortedAll[activeEnd - 1]!.error <= noiseFloor) {
    activeEnd -= 1;
  }
  const active = sortedAll.slice(0, activeEnd);
  const noiseFloorFilteredCount = sortedAll.length - active.length;

  const reasons: string[] = [];
  if (!isFiniteNumber(rule.min_order_p) || rule.min_order_p <= 0) {
    reasons.push("INVALID_MIN_ORDER_P");
  }
  if (!isFiniteNumber(minR2) || minR2 <= 0 || minR2 > 1) {
    reasons.push("INVALID_MIN_R2");
  }
  if (requireMonotonicTail && sortedAll.length < 3) {
    reasons.push("INSUFFICIENT_SWEEP_POINTS");
  }
  if (active.length < 2 || active.some((p) => p.error <= noiseFloor)) {
    reasons.push("INSUFFICIENT_ASYMPTOTIC_POINTS");
  }

  if (rule.max_finest_error !== undefined && rule.max_finest_error !== null) {
    if (!isFiniteNumber(rule.max_finest_error) || rule.max_finest_error < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (finestError === null || finestError > rule.max_finest_error) {
      reasons.push("FINEST_ERROR_EXCEEDED");
    }
  }

  if (active.length < 2 || active.some((p) => p.error <= 0)) {
    return {
      passed: false,
      reason: reasons[0] ?? "INSUFFICIENT_ASYMPTOTIC_POINTS",
      reasons: reasons.length > 0 ? reasons : ["INSUFFICIENT_ASYMPTOTIC_POINTS"],
      observedOrderP: Number.NaN,
      rSquared: 0,
      monotonicTail: false,
      activePointCount: active.length,
      noiseFloorFilteredCount,
      finestError,
      gciFine: null,
      richardsonExtrap: null,
      segmentOrders: [],
      observed: {
        active_point_count: active.length,
        noise_floor_filtered_count: noiseFloorFilteredCount,
        finest_error: finestError,
      },
      expected: {
        metric: rule.metric,
        min_order_p: rule.min_order_p,
        min_r2: minR2,
      },
      deviation: { reason: reasons[0] ?? "INSUFFICIENT_ASYMPTOTIC_POINTS", reasons },
      toleranceBudgetPct: null,
    };
  }

  // Monotonic tail check on the last 3 active points (strictly decreasing error as h decreases)
  const tail = active.slice(-3);
  let monotonicTail = tail.length >= 2;
  for (let i = 1; i < tail.length; i += 1) {
    if (!(tail[i]!.error < tail[i - 1]!.error)) {
      monotonicTail = false;
      break;
    }
  }
  if (requireMonotonicTail && !monotonicTail) {
    reasons.push("NON_MONOTONIC_CONVERGENCE_TAIL");
  }

  // Segment-by-segment local orders & OLS log-log regression
  const logPts = active.map((p) => ({ x: Math.log(p.h), y: Math.log(p.error) }));
  const segmentOrders: number[] = [];
  for (let i = 1; i < logPts.length; i += 1) {
    const dLogH = logPts[i - 1]!.x - logPts[i]!.x;
    if (dLogH > 1e-12) {
      segmentOrders.push((logPts[i - 1]!.y - logPts[i]!.y) / dLogH);
    }
  }

  const n = logPts.length;
  const meanX = logPts.reduce((acc, p) => acc + p.x, 0) / n;
  const meanY = logPts.reduce((acc, p) => acc + p.y, 0) / n;
  let sxx = 0;
  let syy = 0;
  let sxy = 0;
  for (const p of logPts) {
    const dx = p.x - meanX;
    const dy = p.y - meanY;
    sxx += dx * dx;
    syy += dy * dy;
    sxy += dx * dy;
  }

  const observedOrderP = sxx > 1e-15 ? sxy / sxx : Number.NaN;
  const rSquared = sxx > 1e-15 && syy > 1e-30 ? (sxy * sxy) / (sxx * syy) : 0;

  if (!Number.isFinite(observedOrderP) || observedOrderP < rule.min_order_p) {
    reasons.push("CONVERGENCE_ORDER_BELOW_MINIMUM");
  }
  if (rSquared < minR2) {
    reasons.push("CONVERGENCE_R2_BELOW_MINIMUM");
  }

  // Richardson continuum extrapolation & Roache's GCI on the two finest active grids
  const coarseActive = active[active.length - 2]!;
  const fineActive = active[active.length - 1]!;
  const r21 = coarseActive.h / fineActive.h;
  let richardsonExtrap: number | null = null;
  let gciFine: number | null = null;

  if (Number.isFinite(observedOrderP) && observedOrderP > 0 && r21 > 1 + 1e-12) {
    const rPowP = Math.pow(r21, observedOrderP);
    if (Number.isFinite(rPowP) && rPowP > 1 + 1e-12) {
      richardsonExtrap = fineActive.error + (fineActive.error - coarseActive.error) / (rPowP - 1);
      const safetyFactor = active.length >= 3 ? 1.25 : 3.0;
      gciFine = (safetyFactor * Math.abs(fineActive.error - coarseActive.error)) / (rPowP - 1);
    }
  }

  if (rule.max_gci_fine !== undefined && rule.max_gci_fine !== null) {
    if (!isFiniteNumber(rule.max_gci_fine) || rule.max_gci_fine < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (gciFine === null || !Number.isFinite(gciFine) || gciFine > rule.max_gci_fine) {
      reasons.push("GCI_FINE_EXCEEDED");
    }
  }

  const passed = reasons.length === 0;
  const orderBudgetRatio =
    Number.isFinite(observedOrderP) && observedOrderP > 0 ? rule.min_order_p / observedOrderP : null;

  return {
    passed,
    reason: reasons[0] ?? null,
    reasons,
    observedOrderP,
    rSquared,
    monotonicTail,
    activePointCount: active.length,
    noiseFloorFilteredCount,
    finestError,
    gciFine,
    richardsonExtrap,
    segmentOrders,
    observed: {
      metric: rule.metric,
      observed_order_p: observedOrderP,
      r2: rSquared,
      monotonic_tail: monotonicTail,
      active_point_count: active.length,
      noise_floor_filtered_count: noiseFloorFilteredCount,
      finest_error: finestError,
      gci_fine: gciFine,
      richardson_extrap: richardsonExtrap,
      segment_orders: segmentOrders,
    },
    expected: {
      metric: rule.metric,
      min_order_p: rule.min_order_p,
      min_r2: minR2,
      require_monotonic_tail: requireMonotonicTail,
      noise_floor: noiseFloor,
      max_finest_error: rule.max_finest_error ?? null,
      max_gci_fine: rule.max_gci_fine ?? null,
    },
    deviation: {
      reason: reasons[0] ?? null,
      reasons,
      observed_order_p: observedOrderP,
      r2: rSquared,
      gci_fine: gciFine,
      richardson_extrap: richardsonExtrap,
    },
    toleranceBudgetPct: roundBudgetPct(orderBudgetRatio),
  };
}

interface NormalizedSpectrumMode {
  readonly freqGhz: number;
  readonly fwhmGhz: number | null;
  readonly dampingAlpha: number | null;
  readonly dampingRateHz: number | null;
  readonly expectedFreqGhz: number | null;
  readonly expectedFwhmGhz: number | null;
  readonly expectedDampingAlpha: number | null;
  readonly expectedDampingRateHz: number | null;
}

function extractNormalizedSpectrumModes(payload: SpectrumArtifact): NormalizedSpectrumMode[] {
  const rawList = Array.isArray(payload.modes)
    ? payload.modes
    : Array.isArray(payload.peaks)
      ? payload.peaks
      : null;

  const payloadFwhmGhz = isFiniteNumber(payload.fwhm_ghz)
    ? payload.fwhm_ghz
    : isFiniteNumber(payload.linewidth_fwhm_hz)
      ? payload.linewidth_fwhm_hz * 1e-9
      : null;
  const payloadDampingAlpha = isFiniteNumber(payload.damping)
    ? payload.damping
    : isFiniteNumber(payload.alpha_eff)
      ? payload.alpha_eff
      : isFiniteNumber(payload.effective_alpha)
        ? payload.effective_alpha
        : null;
  const payloadDampingRateHz = isFiniteNumber(payload.damping_rate_hz)
    ? payload.damping_rate_hz
    : isFiniteNumber(payload.frequency_imag_hz)
      ? payload.frequency_imag_hz
      : null;

  const modes: NormalizedSpectrumMode[] = [];
  if (rawList && rawList.length > 0) {
    for (const item of rawList) {
      if (!item || typeof item !== "object") continue;
      const freqGhz = isFiniteNumber(item.frequency_ghz)
        ? item.frequency_ghz
        : isFiniteNumber(item.freq_ghz)
          ? item.freq_ghz
          : isFiniteNumber(item.frequency_hz)
            ? item.frequency_hz * 1e-9
            : isFiniteNumber(item.frequency_real_hz)
              ? item.frequency_real_hz * 1e-9
              : isFiniteNumber(item.omega_rad_s)
                ? (Math.abs(item.omega_rad_s) / (2 * Math.PI)) * 1e-9
                : isFiniteNumber(item.angular_frequency_rad_per_s)
                  ? (Math.abs(item.angular_frequency_rad_per_s) / (2 * Math.PI)) * 1e-9
                  : null;
      if (freqGhz === null || freqGhz < 0) continue;

      const fwhmGhz = isFiniteNumber(item.fwhm_ghz)
        ? item.fwhm_ghz
        : isFiniteNumber(item.linewidth_fwhm_ghz)
          ? item.linewidth_fwhm_ghz
          : isFiniteNumber(item.linewidth_ghz)
            ? item.linewidth_ghz
            : isFiniteNumber(item.fwhm_hz)
              ? item.fwhm_hz * 1e-9
              : isFiniteNumber(item.linewidth_fwhm_hz)
                ? item.linewidth_fwhm_hz * 1e-9
                : payloadFwhmGhz;

      const dampingAlpha = isFiniteNumber(item.damping)
        ? item.damping
        : isFiniteNumber(item.damping_alpha)
          ? item.damping_alpha
          : isFiniteNumber(item.alpha_eff)
            ? item.alpha_eff
            : isFiniteNumber(item.effective_alpha)
              ? item.effective_alpha
              : payloadDampingAlpha;

      const dampingRateHz = isFiniteNumber(item.damping_rate_hz)
        ? item.damping_rate_hz
        : isFiniteNumber(item.frequency_imag_hz)
          ? item.frequency_imag_hz
          : isFiniteNumber(item.damping_rate_per_s)
            ? item.damping_rate_per_s
            : isFiniteNumber(item.angular_frequency_imag_rad_per_s)
              ? item.angular_frequency_imag_rad_per_s / (2 * Math.PI)
              : payloadDampingRateHz;

      const expectedFreqGhz = isFiniteNumber(item.expected_frequency_ghz)
        ? item.expected_frequency_ghz
        : null;
      const expectedFwhmGhz = isFiniteNumber(item.expected_fwhm_ghz)
        ? item.expected_fwhm_ghz
        : isFiniteNumber(payload.expected_fwhm_ghz)
          ? payload.expected_fwhm_ghz
          : null;
      const expectedDampingAlpha = isFiniteNumber(item.expected_damping)
        ? item.expected_damping
        : isFiniteNumber(payload.expected_damping)
          ? payload.expected_damping
          : isFiniteNumber(payload.dispersion_params?.alpha)
            ? payload.dispersion_params.alpha
            : null;
      const expectedDampingRateHz = isFiniteNumber(item.expected_damping_rate_hz)
        ? item.expected_damping_rate_hz
        : isFiniteNumber(payload.expected_damping_rate_hz)
          ? payload.expected_damping_rate_hz
          : null;

      modes.push({
        freqGhz,
        fwhmGhz,
        dampingAlpha,
        dampingRateHz,
        expectedFreqGhz,
        expectedFwhmGhz,
        expectedDampingAlpha,
        expectedDampingRateHz,
      });
    }
  }

  if (modes.length === 0) {
    const rawGhz = Array.isArray(payload.frequencies_ghz)
      ? payload.frequencies_ghz
      : Array.isArray(payload.peaks_ghz)
        ? payload.peaks_ghz
        : Array.isArray(payload.frequencies_hz)
          ? payload.frequencies_hz.map((hz) => (isFiniteNumber(hz) ? hz * 1e-9 : Number.NaN))
          : [];
    for (const f of rawGhz) {
      if (isFiniteNumber(f) && f >= 0) {
        modes.push({
          freqGhz: f,
          fwhmGhz: payloadFwhmGhz,
          dampingAlpha: payloadDampingAlpha,
          dampingRateHz: payloadDampingRateHz,
          expectedFreqGhz: null,
          expectedFwhmGhz: isFiniteNumber(payload.expected_fwhm_ghz)
            ? payload.expected_fwhm_ghz
            : null,
          expectedDampingAlpha: isFiniteNumber(payload.expected_damping)
            ? payload.expected_damping
            : isFiniteNumber(payload.dispersion_params?.alpha)
              ? payload.dispersion_params.alpha
              : null,
          expectedDampingRateHz: isFiniteNumber(payload.expected_damping_rate_hz)
            ? payload.expected_damping_rate_hz
            : null,
        });
      }
    }
  }

  return modes;
}

function computeAnalyticDispersionPeakGhz(
  relation: "kittel" | "kalinikos_slavin",
  payload: SpectrumArtifact,
): number | null {
  if (relation === "kittel" && isFiniteNumber(payload.kittel_freq_ghz)) {
    return payload.kittel_freq_ghz;
  }
  if (relation === "kalinikos_slavin" && isFiniteNumber(payload.kalinikos_slavin_freq_ghz)) {
    return payload.kalinikos_slavin_freq_ghz;
  }
  const params = payload.dispersion_params;
  if (!params || typeof params !== "object") return null;

  const b0 = isFiniteNumber(params.b_ext_t)
    ? Math.abs(params.b_ext_t)
    : isFiniteNumber(params.h_ext_a_per_m)
      ? Math.abs(params.h_ext_a_per_m) * MU0_SI
      : null;
  const ms = isFiniteNumber(params.ms_a_per_m) ? params.ms_a_per_m : null;
  if (b0 === null || ms === null || ms <= 0) return null;

  const rawGamma = isFiniteNumber(params.gamma_rad_s_per_t)
    ? params.gamma_rad_s_per_t
    : DEFAULT_GAMMA_RAD_S_PER_T;
  const gammaRadST = rawGamma > 1e8 ? rawGamma : rawGamma / MU0_SI;
  const ku1 = isFiniteNumber(params.ku1_j_per_m3) ? params.ku1_j_per_m3 : 0;
  const mu0Meff = MU0_SI * ms - (2 * ku1) / ms;

  if (relation === "kittel") {
    if (
      Array.isArray(params.demag_factors) &&
      params.demag_factors.length === 3 &&
      params.demag_factors.every(isFiniteNumber)
    ) {
      const [nx, ny, nz] = params.demag_factors;
      const term1 = b0 + (nx - nz) * MU0_SI * ms;
      const term2 = b0 + (ny - nz) * MU0_SI * ms;
      if (term1 < 0 || term2 < 0) return null;
      return (gammaRadST / (2 * Math.PI)) * Math.sqrt(term1 * term2) * 1e-9;
    }
    const radicand = b0 * (b0 + mu0Meff);
    if (radicand < 0) return null;
    return (gammaRadST / (2 * Math.PI)) * Math.sqrt(radicand) * 1e-9;
  }

  // Kalinikos-Slavin fundamental (n=0) dipole-exchange spin-wave dispersion
  const k = isFiniteNumber(params.k_rad_per_m) ? Math.abs(params.k_rad_per_m) : 0;
  const d = isFiniteNumber(params.thickness_m) ? params.thickness_m : 0;
  const aex = isFiniteNumber(params.aex_j_per_m) ? params.aex_j_per_m : 0;
  const phi = isFiniteNumber(params.phi_k_rad) ? params.phi_k_rad : Math.PI / 2;
  const kd = k * d;
  const pFactor = kd > 1e-12 ? 1 - (1 - Math.exp(-kd)) / kd : 0.5 * kd;
  const bEx = (2 * aex * k * k) / ms;
  const sinPhiSq = Math.sin(phi) ** 2;
  const omega1 = b0 + bEx + mu0Meff * (1 - pFactor);
  const omega2 = b0 + bEx + MU0_SI * ms * pFactor * sinPhiSq;
  if (omega1 < 0 || omega2 < 0) return null;
  return (gammaRadST / (2 * Math.PI)) * Math.sqrt(omega1 * omega2) * 1e-9;
}

/**
 * Evaluates FMR / eigenmode peak positions, FWHM linewidths, Gilbert damping,
 * and Kittel / Kalinikos-Slavin dispersion relations (`spectrum.peaks`).
 */
export function evaluateSpectrumPeaks(
  payload: SpectrumArtifact,
  rule: SpectrumPeaksAssertion,
  baselinePayload?: SpectrumArtifact | null,
): AssertionOutcome {
  if (!payload || typeof payload !== "object") {
    return {
      passed: false,
      reason: "INVALID_SPECTRUM_PAYLOAD",
      reasons: ["INVALID_SPECTRUM_PAYLOAD"],
      observed: {},
      expected: {},
      deviation: { reason: "INVALID_SPECTRUM_PAYLOAD" },
      toleranceBudgetPct: null,
    };
  }

  const observedModes = extractNormalizedSpectrumModes(payload);
  const baselineModes = baselinePayload ? extractNormalizedSpectrumModes(baselinePayload) : [];

  let expectedFreqs: number[] = [];
  if (Array.isArray(rule.expected_peaks_ghz) && rule.expected_peaks_ghz.length > 0) {
    expectedFreqs = [...rule.expected_peaks_ghz];
  } else if (baselineModes.length > 0) {
    expectedFreqs = baselineModes.map((m) => m.freqGhz);
  } else if (rule.dispersion_relation) {
    const dispFreq = computeAnalyticDispersionPeakGhz(rule.dispersion_relation, payload);
    if (dispFreq !== null) {
      expectedFreqs = [dispFreq];
    }
  }
  if (expectedFreqs.length === 0) {
    if (Array.isArray(payload.expected_peaks_ghz) && payload.expected_peaks_ghz.length > 0) {
      expectedFreqs = payload.expected_peaks_ghz.filter(isFiniteNumber);
    } else if (
      Array.isArray(payload.reference_peaks_ghz) &&
      payload.reference_peaks_ghz.length > 0
    ) {
      expectedFreqs = payload.reference_peaks_ghz.filter(isFiniteNumber);
    } else {
      const modeExpected = observedModes
        .map((m) => m.expectedFreqGhz)
        .filter((f): f is number => f !== null);
      if (modeExpected.length > 0) {
        expectedFreqs = modeExpected;
      }
    }
  }

  if (expectedFreqs.length === 0) {
    return {
      passed: false,
      reason: "MISSING_SPECTRUM_REFERENCE",
      reasons: ["MISSING_SPECTRUM_REFERENCE"],
      observed: { observed_peaks_ghz: observedModes.map((m) => m.freqGhz) },
      expected: {},
      deviation: { reason: "MISSING_SPECTRUM_REFERENCE" },
      toleranceBudgetPct: null,
    };
  }

  if (observedModes.length < expectedFreqs.length) {
    return {
      passed: false,
      reason: "MISSING_SPECTRUM_PEAKS",
      reasons: ["MISSING_SPECTRUM_PEAKS"],
      observed: { observed_peaks_ghz: observedModes.map((m) => m.freqGhz) },
      expected: { expected_peaks_ghz: expectedFreqs },
      deviation: {
        reason: "MISSING_SPECTRUM_PEAKS",
        observed_count: observedModes.length,
        expected_count: expectedFreqs.length,
      },
      toleranceBudgetPct: null,
    };
  }

  const reasons: string[] = [];
  if (!isFiniteNumber(rule.max_freq_err_ghz) || rule.max_freq_err_ghz < 0) {
    reasons.push("INVALID_TOLERANCE");
  }
  const fwhmTolValid =
    rule.max_fwhm_rel_err === undefined ||
    rule.max_fwhm_rel_err === null ||
    (isFiniteNumber(rule.max_fwhm_rel_err) && rule.max_fwhm_rel_err >= 0);
  if (!fwhmTolValid) {
    reasons.push("INVALID_TOLERANCE");
  }
  const dampingTolValid =
    rule.max_damping_rel_err === undefined ||
    rule.max_damping_rel_err === null ||
    (isFiniteNumber(rule.max_damping_rel_err) && rule.max_damping_rel_err >= 0);
  if (!dampingTolValid) {
    reasons.push("INVALID_TOLERANCE");
  }

  // Distinct 1-to-1 peak matching
  const usedIndices = new Set<number>();
  let maxFreqErrGhz = 0;
  let maxFwhmRelErr: number | null = null;
  let maxDampingRelErr: number | null = null;
  let maxBudgetRatio = 0;
  const matchedObservedFreqs: number[] = [];

  for (let j = 0; j < expectedFreqs.length; j += 1) {
    const refFreq = expectedFreqs[j]!;
    let bestIdx = -1;
    let bestErr = Infinity;
    for (let i = 0; i < observedModes.length; i += 1) {
      if (usedIndices.has(i)) continue;
      const err = Math.abs(observedModes[i]!.freqGhz - refFreq);
      if (err < bestErr) {
        bestErr = err;
        bestIdx = i;
      }
    }
    if (bestIdx === -1) {
      reasons.push("MISSING_SPECTRUM_PEAKS");
      break;
    }
    usedIndices.add(bestIdx);
    const matched = observedModes[bestIdx]!;
    matchedObservedFreqs.push(matched.freqGhz);
    if (bestErr > maxFreqErrGhz) {
      maxFreqErrGhz = bestErr;
    }
    if (isFiniteNumber(rule.max_freq_err_ghz) && rule.max_freq_err_ghz >= 0) {
      if (bestErr > rule.max_freq_err_ghz) {
        reasons.push("PEAK_FREQ_ERROR_EXCEEDED");
      }
      if (rule.max_freq_err_ghz > 0) {
        maxBudgetRatio = Math.max(maxBudgetRatio, bestErr / rule.max_freq_err_ghz);
      } else if (bestErr > 0) {
        maxBudgetRatio = Infinity;
      }
    }

    if (rule.max_fwhm_rel_err !== undefined && rule.max_fwhm_rel_err !== null && fwhmTolValid) {
      const refFwhm = baselineModes[j]?.fwhmGhz ?? matched.expectedFwhmGhz;
      if (matched.fwhmGhz === null || refFwhm === null || refFwhm <= 0) {
        reasons.push("MISSING_FWHM_METRIC");
      } else {
        const relErr = Math.abs(matched.fwhmGhz - refFwhm) / refFwhm;
        maxFwhmRelErr = maxFwhmRelErr === null ? relErr : Math.max(maxFwhmRelErr, relErr);
        if (relErr > rule.max_fwhm_rel_err) {
          reasons.push("FWHM_REL_ERROR_EXCEEDED");
        }
        if (rule.max_fwhm_rel_err > 0) {
          maxBudgetRatio = Math.max(maxBudgetRatio, relErr / rule.max_fwhm_rel_err);
        } else if (relErr > 0) {
          maxBudgetRatio = Infinity;
        }
      }
    }

    if (
      rule.max_damping_rel_err !== undefined &&
      rule.max_damping_rel_err !== null &&
      dampingTolValid
    ) {
      const baseMode = baselineModes[j];
      let obsDamp: number | null = null;
      let refDamp: number | null = null;
      if (
        matched.dampingAlpha !== null &&
        (baseMode?.dampingAlpha ?? matched.expectedDampingAlpha) !== null
      ) {
        obsDamp = matched.dampingAlpha;
        refDamp = baseMode?.dampingAlpha ?? matched.expectedDampingAlpha;
      } else if (
        matched.dampingRateHz !== null &&
        (baseMode?.dampingRateHz ?? matched.expectedDampingRateHz) !== null
      ) {
        obsDamp = matched.dampingRateHz;
        refDamp = baseMode?.dampingRateHz ?? matched.expectedDampingRateHz;
      } else if (
        matched.dampingRateHz !== null &&
        matched.expectedDampingAlpha !== null &&
        matched.freqGhz > 0
      ) {
        obsDamp = Math.abs(matched.dampingRateHz) / (matched.freqGhz * 1e9);
        refDamp = matched.expectedDampingAlpha;
      }

      if (obsDamp === null || refDamp === null || Math.abs(refDamp) <= 0) {
        reasons.push("MISSING_DAMPING_METRIC");
      } else {
        const relErr = Math.abs(obsDamp - refDamp) / Math.abs(refDamp);
        maxDampingRelErr = maxDampingRelErr === null ? relErr : Math.max(maxDampingRelErr, relErr);
        if (relErr > rule.max_damping_rel_err) {
          reasons.push("DAMPING_REL_ERROR_EXCEEDED");
        }
        if (rule.max_damping_rel_err > 0) {
          maxBudgetRatio = Math.max(maxBudgetRatio, relErr / rule.max_damping_rel_err);
        } else if (relErr > 0) {
          maxBudgetRatio = Infinity;
        }
      }
    }
  }

  const uniqueReasons = Array.from(new Set(reasons));
  const passed = uniqueReasons.length === 0;
  return {
    passed,
    reason: uniqueReasons[0] ?? null,
    reasons: uniqueReasons,
    observed: {
      observed_peaks_ghz: matchedObservedFreqs,
      max_freq_err_ghz: maxFreqErrGhz,
      max_fwhm_rel_err: maxFwhmRelErr,
      max_damping_rel_err: maxDampingRelErr,
    },
    expected: {
      expected_peaks_ghz: expectedFreqs,
      dispersion_relation: rule.dispersion_relation ?? null,
      max_freq_err_ghz: rule.max_freq_err_ghz,
      max_fwhm_rel_err: rule.max_fwhm_rel_err ?? null,
      max_damping_rel_err: rule.max_damping_rel_err ?? null,
    },
    deviation: {
      reason: uniqueReasons[0] ?? null,
      reasons: uniqueReasons,
      max_freq_err_ghz: maxFreqErrGhz,
      max_fwhm_rel_err: maxFwhmRelErr,
      max_damping_rel_err: maxDampingRelErr,
    },
    toleranceBudgetPct: roundBudgetPct(maxBudgetRatio),
  };
}

function extractHysteresisMetrics(payload: HysteresisArtifact): {
  readonly hcT: number | null;
  readonly mr: number | null;
  readonly msSat: number | null;
  readonly loopAreaT: number | null;
  readonly hebT: number | null;
  readonly branchAsymmetry: number | null;
} {
  const met =
    payload.metrics && typeof payload.metrics === "object" ? payload.metrics : {};

  const hcPlusT: number | null = isFiniteNumber(payload.hc_plus_t)
    ? payload.hc_plus_t
    : isFiniteNumber(payload.hc_right_t)
      ? payload.hc_right_t
      : isFiniteNumber(met.hc_plus_t)
        ? met.hc_plus_t
        : isFiniteNumber(met.H_c_plus)
          ? met.H_c_plus * 1e-3
          : isFiniteNumber(met.hc_plus_mT)
            ? met.hc_plus_mT * 1e-3
            : null;
  const hcMinusT: number | null = isFiniteNumber(payload.hc_minus_t)
    ? payload.hc_minus_t
    : isFiniteNumber(payload.hc_left_t)
      ? payload.hc_left_t
      : isFiniteNumber(met.hc_minus_t)
        ? met.hc_minus_t
        : isFiniteNumber(met.H_c_minus)
          ? met.H_c_minus * 1e-3
          : isFiniteNumber(met.hc_minus_mT)
            ? met.hc_minus_mT * 1e-3
            : null;

  let hcT: number | null = isFiniteNumber(payload.hc_t)
    ? payload.hc_t
    : isFiniteNumber(met.hc_t)
      ? met.hc_t
      : isFiniteNumber(met.H_c)
        ? Math.abs(met.H_c) * 1e-3
        : isFiniteNumber(met.hc_mT)
          ? Math.abs(met.hc_mT) * 1e-3
          : null;
  if (hcT === null && hcPlusT !== null && hcMinusT !== null) {
    hcT = 0.5 * (Math.abs(hcPlusT) + Math.abs(hcMinusT));
  }

  const mrPlus = isFiniteNumber(payload.mr_plus)
    ? payload.mr_plus
    : isFiniteNumber(met.M_r_plus)
      ? met.M_r_plus
      : null;
  const mrMinus = isFiniteNumber(payload.mr_minus)
    ? payload.mr_minus
    : isFiniteNumber(met.M_r_minus)
      ? met.M_r_minus
      : null;
  let mr: number | null = isFiniteNumber(payload.mr)
    ? payload.mr
    : isFiniteNumber(met.mr)
      ? met.mr
      : null;
  if (mr === null && mrPlus !== null && mrMinus !== null) {
    mr = 0.5 * (Math.abs(mrPlus) + Math.abs(mrMinus));
  }

  let msSat: number | null = isFiniteNumber(payload.ms_sat)
    ? payload.ms_sat
    : isFiniteNumber(met.ms_sat)
      ? met.ms_sat
      : null;
  const allPts = Array.isArray(payload.points)
    ? payload.points
    : [
        ...(Array.isArray(payload.ascending) ? payload.ascending : []),
        ...(Array.isArray(payload.descending) ? payload.descending : []),
      ];
  if (msSat === null && allPts.length > 0) {
    const vals = allPts
      .map((p) =>
        isFiniteNumber(p.m_parallel)
          ? Math.abs(p.m_parallel)
          : isFiniteNumber(p.m)
            ? Math.abs(p.m)
            : null,
      )
      .filter((v): v is number => v !== null);
    if (vals.length > 0) {
      msSat = Math.max(...vals);
    }
  }

  const loopAreaT: number | null = isFiniteNumber(payload.loop_area_t)
    ? payload.loop_area_t
    : isFiniteNumber(payload.loop_area)
      ? payload.loop_area
      : isFiniteNumber(met.loop_area_t)
        ? met.loop_area_t
        : isFiniteNumber(met.loop_area)
          ? Math.abs(met.loop_area) * 1e-3
          : null;

  let hebT: number | null = isFiniteNumber(payload.heb_t)
    ? payload.heb_t
    : isFiniteNumber(met.heb_t)
      ? met.heb_t
      : isFiniteNumber(met.H_eb)
        ? met.H_eb * 1e-3
        : isFiniteNumber(met.heb_mT)
          ? met.heb_mT * 1e-3
          : null;
  if (hebT === null && hcPlusT !== null && hcMinusT !== null) {
    hebT = 0.5 * (hcPlusT + hcMinusT);
  }

  let branchAsymmetry: number | null = isFiniteNumber(payload.branch_asymmetry)
    ? payload.branch_asymmetry
    : isFiniteNumber(payload.branch_symmetry_linf)
      ? payload.branch_symmetry_linf
      : isFiniteNumber(met.branch_asymmetry)
        ? met.branch_asymmetry
        : isFiniteNumber(met.branch_symmetry_linf)
          ? met.branch_symmetry_linf
          : null;
  if (branchAsymmetry === null && mrPlus !== null && mrMinus !== null) {
    branchAsymmetry = Math.abs(mrPlus + mrMinus);
    if (hcPlusT !== null && hcMinusT !== null && hcT !== null && hcT > 0) {
      branchAsymmetry = Math.max(branchAsymmetry, Math.abs(hcPlusT + hcMinusT) / hcT);
    }
  }
  if (
    branchAsymmetry === null &&
    Array.isArray(payload.ascending) &&
    Array.isArray(payload.descending) &&
    payload.ascending.length > 0 &&
    payload.ascending.length === payload.descending.length
  ) {
    let maxBranchDiff = 0;
    let validPairs = 0;
    const len = payload.ascending.length;
    for (let i = 0; i < len; i += 1) {
      const a = payload.ascending[i];
      const d = payload.descending[len - 1 - i];
      const ma = isFiniteNumber(a?.m_parallel) ? a.m_parallel : isFiniteNumber(a?.m) ? a.m : null;
      const md = isFiniteNumber(d?.m_parallel) ? d.m_parallel : isFiniteNumber(d?.m) ? d.m : null;
      if (ma !== null && md !== null) {
        validPairs += 1;
        maxBranchDiff = Math.max(maxBranchDiff, Math.abs(ma + md));
      }
    }
    if (validPairs > 0) {
      branchAsymmetry = maxBranchDiff;
    }
  }

  return { hcT, mr, msSat, loopAreaT, hebT, branchAsymmetry };
}

/**
 * Evaluates hysteresis loop metrics (`hysteresis.json`): coercivity `hc_t`, remanence `mr`,
 * saturation `ms_sat`, loop area `loop_area_t`, exchange bias `heb_t`, and branch symmetry.
 */
export function evaluateHysteresisMetrics(
  payload: HysteresisArtifact,
  rule: HysteresisMetricsAssertion,
  baselinePayload?: HysteresisArtifact | null,
): AssertionOutcome {
  if (!payload || typeof payload !== "object") {
    return {
      passed: false,
      reason: "INVALID_HYSTERESIS_PAYLOAD",
      reasons: ["INVALID_HYSTERESIS_PAYLOAD"],
      observed: {},
      expected: {},
      deviation: { reason: "INVALID_HYSTERESIS_PAYLOAD" },
      toleranceBudgetPct: null,
    };
  }

  const obs = extractHysteresisMetrics(payload);
  const base = baselinePayload ? extractHysteresisMetrics(baselinePayload) : null;
  const reasons: string[] = [];
  let checksEvaluated = 0;
  let maxBudgetRatio = 0;

  const checkAbs = (
    obsVal: number | null,
    expVal: number | null | undefined,
    atol: number | null | undefined,
    metricName: string,
    failCode: string,
  ) => {
    if (expVal === undefined && atol === undefined) return;
    if (expVal === null && atol === null) return;
    const resolvedExp = expVal ?? null;
    if (resolvedExp === null && atol !== null && atol !== undefined) {
      checksEvaluated += 1;
      reasons.push(`MISSING_HYSTERESIS_REFERENCE:${metricName}`);
      return;
    }
    if (resolvedExp === null) return;
    checksEvaluated += 1;
    const resolvedAtol = atol ?? 0;
    if (!isFiniteNumber(resolvedAtol) || resolvedAtol < 0) {
      reasons.push("INVALID_TOLERANCE");
      return;
    }
    if (obsVal === null || !Number.isFinite(obsVal)) {
      reasons.push(`MISSING_HYSTERESIS_METRIC:${metricName}`);
      return;
    }
    const err = Math.abs(obsVal - resolvedExp);
    if (err > resolvedAtol) {
      reasons.push(failCode);
    }
    if (resolvedAtol > 0) {
      maxBudgetRatio = Math.max(maxBudgetRatio, err / resolvedAtol);
    } else if (err > 0) {
      maxBudgetRatio = Infinity;
    }
  };

  checkAbs(
    obs.hcT,
    rule.hc_expected_t ?? base?.hcT,
    rule.hc_atol_t,
    "hc_t",
    "HC_TOLERANCE_EXCEEDED",
  );
  checkAbs(
    obs.mr,
    rule.mr_expected ?? base?.mr,
    rule.mr_atol,
    "mr",
    "MR_TOLERANCE_EXCEEDED",
  );
  checkAbs(
    obs.msSat,
    rule.ms_sat_expected ?? base?.msSat,
    rule.ms_sat_atol,
    "ms_sat",
    "MS_SAT_TOLERANCE_EXCEEDED",
  );
  checkAbs(
    obs.hebT,
    rule.heb_expected_t ?? base?.hebT,
    rule.heb_atol_t,
    "heb_t",
    "HEB_TOLERANCE_EXCEEDED",
  );

  // Relative tolerance on loop area
  const expArea = rule.loop_area_expected ?? base?.loopAreaT ?? null;
  if (
    (rule.loop_area_rtol !== undefined && rule.loop_area_rtol !== null) ||
    (rule.loop_area_expected !== undefined && rule.loop_area_expected !== null)
  ) {
    checksEvaluated += 1;
    const rtol = rule.loop_area_rtol ?? 0;
    if (!isFiniteNumber(rtol) || rtol < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (expArea === null || !Number.isFinite(expArea)) {
      reasons.push("MISSING_HYSTERESIS_REFERENCE:loop_area_t");
    } else if (obs.loopAreaT === null || !Number.isFinite(obs.loopAreaT)) {
      reasons.push("MISSING_HYSTERESIS_METRIC:loop_area_t");
    } else {
      const allowed = rtol * Math.max(Math.abs(expArea), 1e-30);
      const err = Math.abs(obs.loopAreaT - expArea);
      if (err > allowed) {
        reasons.push("LOOP_AREA_TOLERANCE_EXCEEDED");
      }
      if (allowed > 0) {
        maxBudgetRatio = Math.max(maxBudgetRatio, err / allowed);
      } else if (err > 0) {
        maxBudgetRatio = Infinity;
      }
    }
  }

  if (rule.max_branch_asymmetry !== undefined && rule.max_branch_asymmetry !== null) {
    checksEvaluated += 1;
    if (!isFiniteNumber(rule.max_branch_asymmetry) || rule.max_branch_asymmetry < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (obs.branchAsymmetry === null || !Number.isFinite(obs.branchAsymmetry)) {
      reasons.push("MISSING_HYSTERESIS_METRIC:branch_asymmetry");
    } else {
      if (obs.branchAsymmetry > rule.max_branch_asymmetry) {
        reasons.push("BRANCH_ASYMMETRY_EXCEEDED");
      }
      if (rule.max_branch_asymmetry > 0) {
        maxBudgetRatio = Math.max(
          maxBudgetRatio,
          obs.branchAsymmetry / rule.max_branch_asymmetry,
        );
      }
    }
  }

  if (checksEvaluated === 0) {
    reasons.push("NO_HYSTERESIS_CHECKS_EVALUATED");
  }

  const passed = reasons.length === 0;
  return {
    passed,
    reason: reasons[0] ?? null,
    reasons,
    observed: {
      hc_t: obs.hcT,
      mr: obs.mr,
      ms_sat: obs.msSat,
      loop_area_t: obs.loopAreaT,
      heb_t: obs.hebT,
      branch_asymmetry: obs.branchAsymmetry,
    },
    expected: {
      hc_expected_t: rule.hc_expected_t ?? base?.hcT ?? null,
      hc_atol_t: rule.hc_atol_t ?? null,
      mr_expected: rule.mr_expected ?? base?.mr ?? null,
      mr_atol: rule.mr_atol ?? null,
      ms_sat_expected: rule.ms_sat_expected ?? base?.msSat ?? null,
      ms_sat_atol: rule.ms_sat_atol ?? null,
      loop_area_expected: expArea,
      loop_area_rtol: rule.loop_area_rtol ?? null,
      heb_expected_t: rule.heb_expected_t ?? base?.hebT ?? null,
      heb_atol_t: rule.heb_atol_t ?? null,
      max_branch_asymmetry: rule.max_branch_asymmetry ?? null,
    },
    deviation: {
      reason: reasons[0] ?? null,
      reasons,
    },
    toleranceBudgetPct: roundBudgetPct(maxBudgetRatio),
  };
}

function computeTwoSampleKsStatistic(
  samplesA: readonly number[],
  samplesB: readonly number[],
): number | null {
  if (
    samplesA.length === 0 ||
    samplesB.length === 0 ||
    !samplesA.every(Number.isFinite) ||
    !samplesB.every(Number.isFinite)
  ) {
    return null;
  }
  const a = [...samplesA].sort((x, y) => x - y);
  const b = [...samplesB].sort((x, y) => x - y);
  let ia = 0;
  let ib = 0;
  let maxD = 0;
  const na = a.length;
  const nb = b.length;
  while (ia < na && ib < nb) {
    const v = Math.min(a[ia]!, b[ib]!);
    while (ia < na && a[ia]! <= v) ia += 1;
    while (ib < nb && b[ib]! <= v) ib += 1;
    const d = Math.abs(ia / na - ib / nb);
    if (d > maxD) maxD = d;
  }
  return maxD;
}

/**
 * Evaluates thermal stochastic ensemble statistics (`ensemble_summary.json`):
 * sample size, Kolmogorov-Smirnov distance against Boltzmann distribution,
 * ensemble mean, and ensemble variance at the specified confidence level.
 */
export function evaluateStochasticEnsemble(
  payload: EnsembleArtifact,
  rule: StochasticEnsembleAssertion,
): AssertionOutcome {
  if (!payload || typeof payload !== "object") {
    return {
      passed: false,
      reason: "INVALID_ENSEMBLE_PAYLOAD",
      reasons: ["INVALID_ENSEMBLE_PAYLOAD"],
      observed: {},
      expected: {},
      deviation: { reason: "INVALID_ENSEMBLE_PAYLOAD" },
      toleranceBudgetPct: null,
    };
  }

  const reasons: string[] = [];
  if (
    !isFiniteNumber(rule.confidence_level) ||
    rule.confidence_level <= 0 ||
    rule.confidence_level >= 1
  ) {
    reasons.push("INVALID_CONFIDENCE_LEVEL");
  }

  const rawSamples =
    Array.isArray(payload.samples) && payload.samples.every(Number.isFinite)
      ? payload.samples
      : null;
  const sampleCount = isFiniteNumber(payload.sample_count)
    ? Math.trunc(payload.sample_count)
    : isFiniteNumber(payload.n_samples)
      ? Math.trunc(payload.n_samples)
      : rawSamples
        ? rawSamples.length
        : null;

  if (rule.min_samples !== undefined && rule.min_samples !== null) {
    if (sampleCount === null || sampleCount < rule.min_samples) {
      reasons.push("INSUFFICIENT_ENSEMBLE_SAMPLES");
    }
  } else if (sampleCount !== null && sampleCount < 2) {
    reasons.push("INSUFFICIENT_ENSEMBLE_SAMPLES");
  }

  let obsMean: number | null = isFiniteNumber(payload.mean)
    ? payload.mean
    : isFiniteNumber(payload.sample_mean)
      ? payload.sample_mean
      : null;
  let obsVariance: number | null = isFiniteNumber(payload.variance)
    ? payload.variance
    : isFiniteNumber(payload.sample_variance)
      ? payload.sample_variance
      : null;

  if (rawSamples && rawSamples.length > 0) {
    if (obsMean === null) {
      obsMean = rawSamples.reduce((acc, v) => acc + v, 0) / rawSamples.length;
    }
    if (obsVariance === null && rawSamples.length >= 2) {
      const m = obsMean;
      obsVariance =
        rawSamples.reduce((acc, v) => acc + (v - m) * (v - m), 0) / (rawSamples.length - 1);
    }
  }

  const refSamples =
    Array.isArray(payload.reference_samples) && payload.reference_samples.every(Number.isFinite)
      ? payload.reference_samples
      : null;
  const refSampleCount = isFiniteNumber(payload.reference_sample_count)
    ? Math.trunc(payload.reference_sample_count)
    : refSamples
      ? refSamples.length
      : null;

  let ksStat: number | null = isFiniteNumber(payload.ks_stat)
    ? payload.ks_stat
    : isFiniteNumber(payload.ks_statistic)
      ? payload.ks_statistic
      : isFiniteNumber(payload.d_ks)
        ? payload.d_ks
        : null;
  if (ksStat === null && rawSamples && refSamples) {
    ksStat = computeTwoSampleKsStatistic(rawSamples, refSamples);
  }

  const alpha = isFiniteNumber(rule.confidence_level) ? 1 - rule.confidence_level : 0.01;
  const sampleScaleFactor =
    sampleCount && sampleCount > 0
      ? refSampleCount && refSampleCount > 0
        ? Math.sqrt((sampleCount + refSampleCount) / (sampleCount * refSampleCount))
        : 1 / Math.sqrt(sampleCount)
      : null;
  const ksCriticalValue =
    sampleScaleFactor !== null && alpha > 0 && alpha < 1
      ? Math.sqrt(-0.5 * Math.log(alpha / 2)) * sampleScaleFactor
      : null;

  let checksEvaluated = 0;
  let maxBudgetRatio = 0;

  if (rule.max_ks_stat !== undefined && rule.max_ks_stat !== null) {
    checksEvaluated += 1;
    if (!isFiniteNumber(rule.max_ks_stat) || rule.max_ks_stat < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (ksStat === null || !Number.isFinite(ksStat) || ksStat < 0) {
      reasons.push("MISSING_ENSEMBLE_METRIC:ks_stat");
    } else {
      if (ksStat > rule.max_ks_stat) {
        reasons.push("KS_STAT_EXCEEDED");
      }
      if (rule.max_ks_stat > 0) {
        maxBudgetRatio = Math.max(maxBudgetRatio, ksStat / rule.max_ks_stat);
      } else if (ksStat > 0) {
        maxBudgetRatio = Infinity;
      }
    }
  }

  if (ksStat !== null && Number.isFinite(ksStat) && ksStat >= 0) {
    checksEvaluated += 1;
    if (ksCriticalValue === null) {
      if (alpha > 0 && alpha < 1) {
        reasons.push("MISSING_ENSEMBLE_METRIC:sample_count");
      }
    } else {
      if (ksStat > ksCriticalValue) {
        reasons.push("KS_CRITICAL_VALUE_EXCEEDED");
      }
      if (ksCriticalValue > 0) {
        maxBudgetRatio = Math.max(maxBudgetRatio, ksStat / ksCriticalValue);
      }
    }
  }

  const obsPValue = isFiniteNumber(payload.p_value)
    ? payload.p_value
    : isFiniteNumber(payload.ks_p_value)
      ? payload.ks_p_value
      : null;
  if (obsPValue !== null) {
    checksEvaluated += 1;
    if (obsPValue < 0 || obsPValue > 1) {
      reasons.push("INVALID_ENSEMBLE_METRIC:p_value");
    } else if (alpha > 0 && alpha < 1 && obsPValue < alpha) {
      reasons.push("KS_P_VALUE_BELOW_ALPHA");
    }
  }

  const expMean = rule.mean_expected ?? (isFiniteNumber(payload.expected_mean) ? payload.expected_mean : null);
  if (
    (rule.mean_atol !== undefined && rule.mean_atol !== null) ||
    (rule.mean_expected !== undefined && rule.mean_expected !== null)
  ) {
    checksEvaluated += 1;
    const meanAtol = rule.mean_atol ?? 0;
    if (!isFiniteNumber(meanAtol) || meanAtol < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (expMean === null || obsMean === null) {
      reasons.push("MISSING_ENSEMBLE_METRIC:mean");
    } else {
      const err = Math.abs(obsMean - expMean);
      if (err > meanAtol) {
        reasons.push("MEAN_TOLERANCE_EXCEEDED");
      }
      if (meanAtol > 0) {
        maxBudgetRatio = Math.max(maxBudgetRatio, err / meanAtol);
      } else if (err > 0) {
        maxBudgetRatio = Infinity;
      }
    }
  }

  const expVar =
    rule.variance_expected ??
    (isFiniteNumber(payload.expected_variance) ? payload.expected_variance : null);
  if (
    (rule.variance_rtol !== undefined && rule.variance_rtol !== null) ||
    (rule.variance_expected !== undefined && rule.variance_expected !== null)
  ) {
    checksEvaluated += 1;
    const varRtol = rule.variance_rtol ?? 0;
    if (!isFiniteNumber(varRtol) || varRtol < 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (expVar === null || obsVariance === null || obsVariance < 0 || expVar < 0) {
      reasons.push("MISSING_ENSEMBLE_METRIC:variance");
    } else {
      const allowed = varRtol * Math.max(Math.abs(expVar), 1e-30);
      const err = Math.abs(obsVariance - expVar);
      if (err > allowed) {
        reasons.push("VARIANCE_TOLERANCE_EXCEEDED");
      }
      if (allowed > 0) {
        maxBudgetRatio = Math.max(maxBudgetRatio, err / allowed);
      } else if (err > 0) {
        maxBudgetRatio = Infinity;
      }
    }
  }

  if (checksEvaluated === 0) {
    reasons.push("NO_ENSEMBLE_CHECKS_EVALUATED");
  }

  const passed = reasons.length === 0;
  return {
    passed,
    reason: reasons[0] ?? null,
    reasons,
    observed: {
      sample_count: sampleCount,
      ks_stat: ksStat,
      ks_critical_value: ksCriticalValue,
      mean: obsMean,
      variance: obsVariance,
      confidence_level: rule.confidence_level,
    },
    expected: {
      confidence_level: rule.confidence_level,
      min_samples: rule.min_samples ?? null,
      max_ks_stat: rule.max_ks_stat ?? null,
      mean_expected: expMean,
      mean_atol: rule.mean_atol ?? null,
      variance_expected: expVar,
      variance_rtol: rule.variance_rtol ?? null,
    },
    deviation: {
      reason: reasons[0] ?? null,
      reasons,
      ks_stat: ksStat,
      ks_critical_value: ksCriticalValue,
    },
    toleranceBudgetPct: roundBudgetPct(maxBudgetRatio),
  };
}

/**
 * Evaluates solver throughput (`ms_per_step`) and peak GPU VRAM budgets (`perf.regression`).
 * Ratio regressions are strictly evaluated against baselines captured on the same `(host_node_id, gpu_uuid)`.
 */
export function evaluatePerfRegression(
  telemetry: (AttemptTelemetrySummary & {
    readonly ms_per_step?: number | null;
    readonly solver_duration_ms?: number | null;
    readonly step_count?: number | null;
  }) | null,
  baselineMsPerStep: number | null,
  baselineVramBytes: number | null,
  rule: PerfRegressionAssertion,
  options?: PerfRegressionOptions,
): AssertionOutcome {
  if (!telemetry || typeof telemetry !== "object") {
    return {
      passed: false,
      reason: "MISSING_PERF_TELEMETRY",
      reasons: ["MISSING_PERF_TELEMETRY"],
      observed: {},
      expected: {},
      deviation: { reason: "MISSING_PERF_TELEMETRY" },
      toleranceBudgetPct: null,
    };
  }

  const reasons: string[] = [];
  const requireSameGpu = rule.require_same_gpu_uuid ?? true;
  const candNode = options?.hostNodeId?.trim() || null;
  const baseNode = options?.baselineHostNodeId?.trim() || null;
  const candGpu = (options?.gpuUuid ?? telemetry.gpu_device_id)?.trim() || null;
  const baseGpu = options?.baselineGpuUuid?.trim() || null;

  if (rule.require_same_gpu_uuid === true && !candGpu) {
    reasons.push("MISSING_GPU_UUID");
  }
  if (
    options !== undefined &&
    (options.hostNodeId !== undefined || options.baselineHostNodeId !== undefined) &&
    (baselineMsPerStep !== null || baselineVramBytes !== null) &&
    (!candNode || !baseNode)
  ) {
    reasons.push("MISSING_HOST_NODE_ID");
  }
  if (
    (baselineMsPerStep !== null || baselineVramBytes !== null) &&
    candNode !== null &&
    baseNode !== null &&
    candNode !== baseNode
  ) {
    reasons.push("PERF_BASELINE_HARDWARE_MISMATCH");
  }
  if (
    requireSameGpu &&
    (baselineMsPerStep !== null || baselineVramBytes !== null) &&
    candGpu !== null &&
    baseGpu !== null &&
    candGpu.toLowerCase() !== baseGpu.toLowerCase()
  ) {
    reasons.push("PERF_BASELINE_HARDWARE_MISMATCH");
  }

  const rawDuration = options?.solverDurationMs ?? telemetry.solver_duration_ms ?? null;
  const rawSteps = options?.stepCount ?? telemetry.step_count ?? null;
  const observedMsPerStep: number | null = isFiniteNumber(options?.observedMsPerStep)
    ? options.observedMsPerStep
    : isFiniteNumber(telemetry.ms_per_step)
      ? telemetry.ms_per_step
      : isFiniteNumber(rawDuration) && isFiniteNumber(rawSteps) && rawSteps > 0
        ? rawDuration / rawSteps
        : null;
  const observedVramBytes: number | null = isFiniteNumber(telemetry.vram_peak_bytes)
    ? telemetry.vram_peak_bytes
    : null;

  let checksConfigured = 0;
  let maxBudgetRatio = 0;
  let msPerStepRatio: number | null = null;
  let vramRatio: number | null = null;
  let baselineEstablished = false;

  if (rule.max_ms_per_step !== undefined && rule.max_ms_per_step !== null) {
    checksConfigured += 1;
    if (!isFiniteNumber(rule.max_ms_per_step) || rule.max_ms_per_step <= 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (observedMsPerStep === null || observedMsPerStep <= 0) {
      reasons.push("MISSING_PERF_TELEMETRY:ms_per_step");
    } else {
      if (observedMsPerStep > rule.max_ms_per_step) {
        reasons.push("MAX_MS_PER_STEP_EXCEEDED");
      }
      maxBudgetRatio = Math.max(maxBudgetRatio, observedMsPerStep / rule.max_ms_per_step);
    }
  }

  if (rule.max_vram_bytes !== undefined && rule.max_vram_bytes !== null) {
    checksConfigured += 1;
    if (!isFiniteNumber(rule.max_vram_bytes) || rule.max_vram_bytes <= 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (observedVramBytes === null || observedVramBytes < 0) {
      reasons.push("MISSING_PERF_TELEMETRY:vram_peak_bytes");
    } else {
      if (observedVramBytes > rule.max_vram_bytes) {
        reasons.push("MAX_VRAM_BYTES_EXCEEDED");
      }
      maxBudgetRatio = Math.max(maxBudgetRatio, observedVramBytes / rule.max_vram_bytes);
    }
  }

  if (rule.ms_per_step_max_ratio !== undefined && rule.ms_per_step_max_ratio !== null) {
    checksConfigured += 1;
    if (!isFiniteNumber(rule.ms_per_step_max_ratio) || rule.ms_per_step_max_ratio <= 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (observedMsPerStep === null || observedMsPerStep <= 0) {
      reasons.push("MISSING_PERF_TELEMETRY:ms_per_step");
    } else if (baselineMsPerStep === null) {
      baselineEstablished = true;
    } else if (!isFiniteNumber(baselineMsPerStep) || baselineMsPerStep <= 0) {
      reasons.push("INVALID_PERF_BASELINE:ms_per_step");
    } else {
      msPerStepRatio = observedMsPerStep / baselineMsPerStep;
      if (msPerStepRatio > rule.ms_per_step_max_ratio) {
        reasons.push("MS_PER_STEP_REGRESSION");
      }
      maxBudgetRatio = Math.max(maxBudgetRatio, msPerStepRatio / rule.ms_per_step_max_ratio);
    }
  }

  if (rule.vram_max_ratio !== undefined && rule.vram_max_ratio !== null) {
    checksConfigured += 1;
    if (!isFiniteNumber(rule.vram_max_ratio) || rule.vram_max_ratio <= 0) {
      reasons.push("INVALID_TOLERANCE");
    } else if (observedVramBytes === null || observedVramBytes < 0) {
      reasons.push("MISSING_PERF_TELEMETRY:vram_peak_bytes");
    } else if (baselineVramBytes === null) {
      baselineEstablished = true;
    } else if (!isFiniteNumber(baselineVramBytes) || baselineVramBytes <= 0) {
      reasons.push("INVALID_PERF_BASELINE:vram_peak_bytes");
    } else {
      vramRatio = observedVramBytes / baselineVramBytes;
      if (vramRatio > rule.vram_max_ratio) {
        reasons.push("VRAM_REGRESSION");
      }
      maxBudgetRatio = Math.max(maxBudgetRatio, vramRatio / rule.vram_max_ratio);
    }
  }

  if (checksConfigured === 0) {
    reasons.push("NO_PERF_BOUNDS_CONFIGURED");
  }

  const uniqueReasons = Array.from(new Set(reasons));
  const passed = uniqueReasons.length === 0;
  return {
    passed,
    reason: uniqueReasons[0] ?? null,
    reasons: uniqueReasons,
    observed: {
      ms_per_step: observedMsPerStep,
      vram_peak_bytes: observedVramBytes,
      ms_per_step_ratio: msPerStepRatio,
      vram_ratio: vramRatio,
      host_node_id: candNode,
      gpu_uuid: candGpu,
    },
    expected: {
      baseline_ms_per_step: baselineMsPerStep,
      baseline_vram_bytes: baselineVramBytes,
      ms_per_step_max_ratio: rule.ms_per_step_max_ratio ?? null,
      vram_max_ratio: rule.vram_max_ratio ?? null,
      max_ms_per_step: rule.max_ms_per_step ?? null,
      max_vram_bytes: rule.max_vram_bytes ?? null,
      require_same_gpu_uuid: requireSameGpu,
    },
    deviation: {
      reason: uniqueReasons[0] ?? null,
      reasons: uniqueReasons,
      ms_per_step_ratio: msPerStepRatio,
      vram_ratio: vramRatio,
      ...(baselineEstablished && passed ? { note: "PERF_BASELINE_ESTABLISHED" } : {}),
    },
    toleranceBudgetPct: maxBudgetRatio > 0 ? roundBudgetPct(maxBudgetRatio) : null,
  };
}

export { resolveNumericTolerances };

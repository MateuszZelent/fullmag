/**
 * Pure TypeScript ferromagnetic resonance (FMR) & spin-wave spectroscopy fitting engine:
 *   - Complex susceptibility extraction (chi', chi'', phase, absorbed power) from gamma.v1 & magnetic sweeps
 *   - Variable-projection nonlinear peak fitting (symmetric Lorentzian & asymmetric phase-mixed Dyson)
 *   - Kittel resonance curve evaluation & fitting (in-plane, out-of-plane, anisotropy, PSSW)
 *   - Gilbert linewidth linear regression + Two-Magnon Scattering (TMS) nonlinear residual analysis
 *   - TetraX-style Virtual Microwave Antenna (Uniform, Microstrip, CPW) & mu-BLS mode coupling re-weighting
 */

import { susceptibilityTensorEntries } from "./susceptibilityTensorEntries";
import { MU0, resolveGammaGHzPerT } from "./magnonicsPhysics";

export type ResonanceFitModel = "lorentzian" | "dyson";
export type VirtualAntennaPreset = "uniform" | "microstrip" | "cpw" | "ubls";

export interface ComplexSusceptibilitySpectrum {
  freqsHz: number[];
  freqsGHz: number[];
  chiReal: number[];
  chiImag: number[];
  chiAbs: number[];
  phaseRad: number[];
  powerAbs: number[];
  sourceKind:
    | "gamma_v1"
    | "magnetic_sweep"
    | "complex_arrays"
    | "polar_response"
    | "empty";
}

export interface ResonancePeakFitResult {
  model: ResonanceFitModel;
  fResHz: number;
  fwhmHz: number;
  qFactor: number;
  phaseRad: number;
  amplitude: number;
  baseline: number;
  rSquared: number;
  rmse: number;
  /** Fitted model evaluated across all input frequencies `freqsHz`. */
  curve: number[];
  /** Pointwise residuals `values[i] - curve[i]` across all input frequencies. */
  residuals: number[];
  windowHz: readonly [number, number];
  converged: boolean;
}

export interface KittelCurveParams {
  /** Saturation magnetization M_s in A/m (used if Meff_T is not provided). */
  Ms?: number;
  /** Effective magnetization mu_0 * M_eff in Tesla (overrides MU0 * Ms when set). */
  Meff_T?: number;
  /** Uniaxial in-plane/out-of-plane anisotropy field mu_0 * H_k in Tesla (default 0). */
  Hk_T?: number;
  /** Gyromagnetic ratio gamma/(2*pi) in GHz/T (or rad/(s*T) if > 1e6). */
  gamma?: number;
  /** Field orientation geometry (default "in_plane"). */
  geometry?: "in_plane" | "oop";
  /** Optional exchange stiffness A_ex in J/m for PSSW n > 0 branches. */
  Aex?: number;
  /** Optional film thickness d in nm for PSSW n > 0 branches. */
  d_nm?: number;
  /** PSSW subband index n (default 0). */
  psswOrder?: number;
}

export interface KittelFitResult {
  Meff_T: number;
  Hk_T: number;
  gammaGHzPerT: number;
  fittedGHz: number[];
  residualsGHz: number[];
  rmseGHz: number;
  rSquared: number;
}

export interface GilbertLinewidthFitOptions {
  /** Verba-Korber ellipticity factor E_nu >= 1 (default 1.0, so slope = 2 * alpha * E). */
  ellipticity?: number;
  /** Optional onset frequency in GHz for Two-Magnon Scattering model (auto-estimated if omitted). */
  tmsOnsetGHz?: number;
}

export interface GilbertLinewidthFitResult {
  /** Intrinsic Gilbert damping alpha = slope / (2 * ellipticity). */
  alpha: number;
  /** Extrapolated inhomogeneous broadening Delta f_0 at f = 0 in GHz. */
  df0GHz: number;
  /** Linear slope d(FWHM)/df (dimensionless). */
  slope: number;
  ellipticity: number;
  rSquared: number;
  linearCurveGHz: number[];
  /** Non-Gilbert residual (fwhmGHz[i] - linearCurveGHz[i]) exposing Two-Magnon Scattering curvature. */
  tmsResidual: number[];
  tmsRmsGHz: number;
  /** Fitted Gilbert + Two-Magnon Scattering curve Delta f(f) + A_TMS * atan(max(0, f - f_0) / f_scale). */
  tmsCurveGHz: number[];
  tmsAmplitudeGHz: number;
}

export interface VirtualAntennaConfig {
  /** RF polarization for uniform/microstrip/cpw drives (default "x"). */
  polarization?: "x" | "y" | "z" | "sigma_plus" | "sigma_minus";
  /** Microstrip / CPW signal line width w_s in um (default 2.0). */
  signalWidthUm?: number;
  /** CPW signal-to-ground gap g in um (default 1.0). */
  gapUm?: number;
  /** CPW ground plane width w_g in um (default 2.0). */
  groundWidthUm?: number;
  /** Antenna-to-film standoff height h in um (default 0.25). */
  standoffUm?: number;
  /** mu-BLS Gaussian laser spot FWHM diameter in um (default 0.30). */
  spotDiameterUm?: number;
  /** mu-BLS laser spot center (x, y) in um (default [0, 0]). */
  spotCenterUm?: readonly [number, number];
  /** Explicit frequency grid (GHz) for reconstructed susceptibility chi'(f), chi''(f). */
  freqsGHz?: readonly number[];
  /** Number of points when auto-generating frequency grid (default 240). */
  frequencyPointCount?: number;
  /** Fallback Gilbert alpha used if a mode omits fwhmGHz (default 0.008). */
  fallbackAlpha?: number;
}

export interface AntennaCouplingModeInput {
  id: string | number;
  label?: string;
  frequencyGHz: number;
  /** Full-width at half-maximum linewidth in GHz (derived from alphaEff if omitted). */
  fwhmGHz?: number;
  /** Effective modal damping alpha_eff (used when fwhmGHz is omitted). */
  alphaEff?: number;
  /** Optional azimuthal index m for analytic/catalog fallback coupling. */
  azimuthalIndex?: number;
  /** Optional radial/thickness index n for analytic/catalog fallback coupling. */
  radialIndex?: number;
  /** Optional dominant in-plane wavevector magnitude |k| in rad/um for k-space antenna filtering. */
  wavevectorRadPerUm?: number;
  /** Optional mode localization ratio V_eff / V in (0, 1] (enhances local mu-BLS brightness). */
  veffRatio?: number;
  /** Optional precomputed preset weights when spatial vector is unavailable. */
  presetCoupling?: Partial<Record<VirtualAntennaPreset, number>>;
  /** Optional spatial complex mode vector for exact TetraX spatial overlap <m_nu | h_rf>. */
  spatialField?: {
    reX: ArrayLike<number>;
    imX: ArrayLike<number>;
    reY: ArrayLike<number>;
    imY: ArrayLike<number>;
    reZ: ArrayLike<number>;
    imZ: ArrayLike<number>;
    /** Interleaved [x0, y0, z0, ...] node coordinates in meters (or um if coordsUnit === "um"). */
    positions: ArrayLike<number>;
    coordsUnit?: "m" | "um";
    /** Optional mass/volume integration weights per node. */
    weights?: ArrayLike<number>;
  };
}

export interface AntennaCouplingModeWeight {
  id: string | number;
  label?: string;
  frequencyGHz: number;
  fwhmGHz: number;
  /** Normalized coupling weight eta_nu in [0, 1]. */
  eta: number;
  /** Unnormalized raw overlap squared |<m|h>|^2 / (||m||^2 ||h||^2) before max normalization. */
  rawCoupling: number;
  bright: boolean;
}

export interface AntennaCouplingResult {
  preset: VirtualAntennaPreset;
  weights: AntennaCouplingModeWeight[];
  freqsGHz: number[];
  chiReal: number[];
  chiImag: number[];
  chiAbs: number[];
  powerAbs: number[];
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function toFiniteNumber(value: unknown): number | null {
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (typeof value === "string" && value.trim() !== "") {
    const n = Number(value);
    return Number.isFinite(n) ? n : null;
  }
  return null;
}

function toNumericArray(value: unknown): number[] {
  if (!Array.isArray(value) && !ArrayBuffer.isView(value)) return [];
  const arr = value as ArrayLike<unknown>;
  const out: number[] = [];
  for (let i = 0; i < arr.length; i++) {
    const n = toFiniteNumber(arr[i]);
    out.push(n ?? 0);
  }
  return out;
}

/**
 * Extracts separated complex susceptibility spectra (`chiReal`, `chiImag`, `chiAbs`, `phaseRad`, `powerAbs`)
 * from any Fullmag spectroscopy payload:
 *   1. `SpinWaveGammaResource` (`gamma.v1`) via exact complex spectral division R(f) / S(f)
 *   2. Driven `magnetic-sweep` / `FrequencyResponsePoint[]` with complex `susceptibility_tensor` or polar `(amplitude, phaseRad)`
 *   3. Direct complex array objects `{ freqsHz, chiReal, chiImag }`
 */
export function extractComplexSusceptibility(
  gammaOrSweep: unknown,
): ComplexSusceptibilitySpectrum {
  const empty: ComplexSusceptibilitySpectrum = {
    freqsHz: [],
    freqsGHz: [],
    chiReal: [],
    chiImag: [],
    chiAbs: [],
    phaseRad: [],
    powerAbs: [],
    sourceKind: "empty",
  };

  if (gammaOrSweep == null) return empty;

  // Case A: Array of FrequencyResponsePoint-like objects directly
  if (Array.isArray(gammaOrSweep)) {
    return extractFromResponsePoints(gammaOrSweep);
  }

  const root = asRecord(gammaOrSweep);
  if (!root) return empty;

  // Unwrap resource wrapper { payload: ... } if present
  const payload = asRecord(root.payload) ?? root;

  // Case B: SpinWaveGammaResource (gamma.v1)
  if (
    Array.isArray(payload.frequency_hz) &&
    Array.isArray(payload.response_spectrum_real) &&
    Array.isArray(payload.response_spectrum_imag)
  ) {
    const freqsHz = toNumericArray(payload.frequency_hz);
    const respRe = toNumericArray(payload.response_spectrum_real);
    const respIm = toNumericArray(payload.response_spectrum_imag);
    const srcRe = Array.isArray(payload.source_spectrum_real)
      ? toNumericArray(payload.source_spectrum_real)
      : null;
    const srcIm = Array.isArray(payload.source_spectrum_imag)
      ? toNumericArray(payload.source_spectrum_imag)
      : null;

    const n = Math.min(freqsHz.length, respRe.length, respIm.length);
    const outFreqsHz: number[] = [];
    const outFreqsGHz: number[] = [];
    const chiReal: number[] = [];
    const chiImag: number[] = [];
    const chiAbs: number[] = [];
    const phaseRad: number[] = [];
    const powerAbs: number[] = [];

    for (let i = 0; i < n; i++) {
      const f = freqsHz[i]!;
      const rr = respRe[i]!;
      const ri = respIm[i]!;
      let cr: number;
      let ci: number;

      if (srcRe && srcIm && i < srcRe.length && i < srcIm.length) {
        const sr = srcRe[i]!;
        const si = srcIm[i]!;
        const denom = sr * sr + si * si;
        if (denom > 1e-30) {
          // Complex division (rr + i*ri) / (sr + i*si)
          cr = (rr * sr + ri * si) / denom;
          ci = (ri * sr - rr * si) / denom;
        } else {
          cr = 0;
          ci = 0;
        }
      } else {
        cr = rr;
        ci = ri;
      }

      const absVal = Math.hypot(cr, ci);
      const ph = Math.atan2(ci, cr);
      const pAbs = Math.max(0, 2 * Math.PI * (f * 1e-9) * Math.abs(ci));

      outFreqsHz.push(f);
      outFreqsGHz.push(f * 1e-9);
      chiReal.push(cr);
      chiImag.push(ci);
      chiAbs.push(absVal);
      phaseRad.push(ph);
      powerAbs.push(pAbs);
    }

    return {
      freqsHz: outFreqsHz,
      freqsGHz: outFreqsGHz,
      chiReal,
      chiImag,
      chiAbs,
      phaseRad,
      powerAbs,
      sourceKind: "gamma_v1",
    };
  }

  // Case C: Direct complex arrays { freqsHz / frequencies_hz, chiReal / chi_real, chiImag / chi_imag }
  const directFreqs = payload.freqsHz ?? payload.frequencies_hz ?? payload.frequency_hz;
  const directRe = payload.chiReal ?? payload.chi_real;
  const directIm = payload.chiImag ?? payload.chi_imag;
  if (
    (Array.isArray(directFreqs) || ArrayBuffer.isView(directFreqs)) &&
    (Array.isArray(directRe) || ArrayBuffer.isView(directRe)) &&
    (Array.isArray(directIm) || ArrayBuffer.isView(directIm))
  ) {
    const freqsHz = toNumericArray(directFreqs);
    const reArr = toNumericArray(directRe);
    const imArr = toNumericArray(directIm);
    const n = Math.min(freqsHz.length, reArr.length, imArr.length);
    const freqsGHz: number[] = [];
    const chiReal: number[] = [];
    const chiImag: number[] = [];
    const chiAbs: number[] = [];
    const phaseRad: number[] = [];
    const powerAbs: number[] = [];

    for (let i = 0; i < n; i++) {
      const f = freqsHz[i]!;
      const cr = reArr[i]!;
      const ci = imArr[i]!;
      freqsGHz.push(f * 1e-9);
      chiReal.push(cr);
      chiImag.push(ci);
      chiAbs.push(Math.hypot(cr, ci));
      phaseRad.push(Math.atan2(ci, cr));
      powerAbs.push(Math.max(0, 2 * Math.PI * (f * 1e-9) * ci));
    }

    return {
      freqsHz: freqsHz.slice(0, n),
      freqsGHz,
      chiReal,
      chiImag,
      chiAbs,
      phaseRad,
      powerAbs,
      sourceKind: "complex_arrays",
    };
  }

  // Case D: Magnetic sweep / FrequencyResponseChartBuildResult with `points` / `frequencies` / `rows`
  const pointsCandidate =
    payload.points ?? payload.frequencies ?? payload.frequency_points ?? payload.rows;
  if (Array.isArray(pointsCandidate)) {
    return extractFromResponsePoints(pointsCandidate);
  }

  return empty;
}

function extractPrimaryComplexFromSusceptibilityField(
  raw: unknown,
): { re: number; im: number } | null {
  if (raw == null) return null;
  const rec = asRecord(raw);
  if (rec) {
    const re = toFiniteNumber(rec.real ?? rec.re);
    const im = toFiniteNumber(rec.imag ?? rec.im);
    if (re != null && im != null) return { re, im };
  }
  if (!Array.isArray(raw) || raw.length === 0) return null;

  // Nested pairs [[re, im], ...] -> pick dominant component by magnitude
  if (Array.isArray(raw[0]) || asRecord(raw[0])) {
    let bestRe = 0;
    let bestIm = 0;
    let bestMag = -1;
    for (const entry of susceptibilityTensorEntries(raw)) {
      let re: number | null = null;
      let im: number | null = null;
      if (Array.isArray(entry) && entry.length >= 2) {
        re = toFiniteNumber(entry[0]);
        im = toFiniteNumber(entry[1]);
      } else {
        const entryRec = asRecord(entry);
        if (entryRec) {
          re = toFiniteNumber(entryRec.real ?? entryRec.re);
          im = toFiniteNumber(entryRec.imag ?? entryRec.im);
        }
      }
      if (re != null && im != null) {
        const mag = Math.hypot(re, im);
        if (mag > bestMag) {
          bestMag = mag;
          bestRe = re;
          bestIm = im;
        }
      }
    }
    return bestMag >= 0 ? { re: bestRe, im: bestIm } : null;
  }

  // Flat pair [re, im] when exactly 2 numbers
  if (raw.length === 2) {
    const re = toFiniteNumber(raw[0]);
    const im = toFiniteNumber(raw[1]);
    if (re != null && im != null) return { re, im };
  }
  return null;
}

function extractFromResponsePoints(points: readonly unknown[]): ComplexSusceptibilitySpectrum {
  const freqsHz: number[] = [];
  const freqsGHz: number[] = [];
  const chiReal: number[] = [];
  const chiImag: number[] = [];
  const chiAbs: number[] = [];
  const phaseRad: number[] = [];
  const powerAbs: number[] = [];
  let sawComplex = false;

  for (const entry of points) {
    const item = asRecord(entry);
    if (!item) continue;
    const f = toFiniteNumber(item.frequencyHz ?? item.frequency_hz);
    if (f == null) continue;

    // 1. Check explicit separated fields first (from upgraded FrequencyResponsePoint)
    const expReArr = item.susceptibilityReal ?? item.susceptibility_real;
    const expImArr = item.susceptibilityImag ?? item.susceptibility_imag;
    let cr: number | null = null;
    let ci: number | null = null;

    if (Array.isArray(expReArr) && Array.isArray(expImArr) && expReArr.length > 0 && expImArr.length > 0) {
      let bestMag = -1;
      const len = Math.min(expReArr.length, expImArr.length);
      for (let k = 0; k < len; k++) {
        const re = toFiniteNumber(expReArr[k]);
        const im = toFiniteNumber(expImArr[k]);
        if (re != null && im != null) {
          const mag = Math.hypot(re, im);
          if (mag > bestMag) {
            bestMag = mag;
            cr = re;
            ci = im;
          }
        }
      }
      if (cr != null && ci != null) sawComplex = true;
    }

    // 2. Check scalar chi_real / chi_imag on point
    if (cr == null || ci == null) {
      const sr = toFiniteNumber(item.chiReal ?? item.chi_real);
      const si = toFiniteNumber(item.chiImag ?? item.chi_imag);
      if (sr != null && si != null) {
        cr = sr;
        ci = si;
        sawComplex = true;
      }
    }

    // 3. Check raw susceptibility_tensor / susceptibility complex pairs
    if (cr == null || ci == null) {
      const fromTensor = extractPrimaryComplexFromSusceptibilityField(
        item.susceptibility_tensor ?? item.susceptibilityTensor ?? item.susceptibility,
      );
      if (fromTensor) {
        cr = fromTensor.re;
        ci = fromTensor.im;
        sawComplex = true;
      }
    }

    // 4. Fallback to polar amplitude & phase reconstruction
    const amp = toFiniteNumber(
      item.amplitude ?? item.response_amplitude ?? item.max_response_amplitude,
    );
    const ph = toFiniteNumber(item.phaseRad ?? item.phase_rad ?? item.response_phase);
    if (cr == null || ci == null) {
      const a = amp ?? 0;
      const p = ph ?? 0;
      cr = a * Math.cos(p);
      ci = a * Math.sin(p);
    }

    const absVal = Math.hypot(cr, ci);
    const resolvedPhase = ph ?? Math.atan2(ci, cr);
    const publishedPower = toFiniteNumber(
      item.absorbedPowerDensity ?? item.absorbed_power_density,
    );
    const pAbs = publishedPower ?? Math.max(0, 2 * Math.PI * (f * 1e-9) * Math.abs(ci));

    freqsHz.push(f);
    freqsGHz.push(f * 1e-9);
    chiReal.push(cr);
    chiImag.push(ci);
    chiAbs.push(absVal);
    phaseRad.push(resolvedPhase);
    powerAbs.push(pAbs);
  }

  return {
    freqsHz,
    freqsGHz,
    chiReal,
    chiImag,
    chiAbs,
    phaseRad,
    powerAbs,
    sourceKind: freqsHz.length === 0 ? "empty" : sawComplex ? "magnetic_sweep" : "polar_response",
  };
}

/** Solves a small linear system Ax = b via Gaussian elimination with partial pivoting. */
function solveSmallLinearSystem(A: number[][], b: number[]): number[] | null {
  const n = b.length;
  const M = A.map((row, i) => [...row, b[i]!]);

  for (let col = 0; col < n; col++) {
    let pivotRow = col;
    let maxAbs = Math.abs(M[col]![col]!);
    for (let r = col + 1; r < n; r++) {
      const v = Math.abs(M[r]![col]!);
      if (v > maxAbs) {
        maxAbs = v;
        pivotRow = r;
      }
    }
    if (maxAbs < 1e-18) return null;
    if (pivotRow !== col) {
      const tmp = M[col]!;
      M[col] = M[pivotRow]!;
      M[pivotRow] = tmp;
    }
    const pivot = M[col]![col]!;
    for (let r = col + 1; r < n; r++) {
      const factor = M[r]![col]! / pivot;
      for (let c = col; c <= n; c++) {
        M[r]![c]! -= factor * M[col]![c]!;
      }
    }
  }

  const x = new Array<number>(n).fill(0);
  for (let r = n - 1; r >= 0; r--) {
    let sum = M[r]![n]!;
    for (let c = r + 1; c < n; c++) {
      sum -= M[r]![c]! * x[c]!;
    }
    x[r] = sum / M[r]![r]!;
  }
  return x;
}

/**
 * Fits a symmetric Lorentzian or asymmetric phase-mixed Dyson lineshape within `windowHz`
 * using Variable Projection (exact linear least squares for baseline, amplitude, and phase,
 * coupled with coarse grid seeding + Nelder-Mead simplex optimization in (f_r, log(FWHM))).
 *
 * Model equations:
 *   - Lorentzian: y(f) = b + A * g^2 / ((f - f_r)^2 + g^2),  where g = FWHM / 2
 *   - Dyson:      y(f) = b + A * (g^2 * cos(phi) + g * (f - f_r) * sin(phi)) / ((f - f_r)^2 + g^2)
 */
export function fitResonancePeak(
  freqsHz: ArrayLike<number>,
  values: ArrayLike<number>,
  windowHz?: readonly [number, number] | null,
  model: ResonanceFitModel = "lorentzian",
): ResonancePeakFitResult {
  const nTotal = Math.min(freqsHz.length, values.length);
  if (nTotal === 0) {
    return {
      model,
      fResHz: 0,
      fwhmHz: 0,
      qFactor: 0,
      phaseRad: 0,
      amplitude: 0,
      baseline: 0,
      rSquared: 0,
      rmse: 0,
      curve: [],
      residuals: [],
      windowHz: [0, 0],
      converged: false,
    };
  }

  let globalMinF = Number.POSITIVE_INFINITY;
  let globalMaxF = Number.NEGATIVE_INFINITY;
  for (let i = 0; i < nTotal; i++) {
    const f = freqsHz[i]!;
    if (!Number.isFinite(f)) continue;
    if (f < globalMinF) globalMinF = f;
    if (f > globalMaxF) globalMaxF = f;
  }

  const wLo = windowHz ? Math.min(windowHz[0], windowHz[1]) : globalMinF;
  const wHi = windowHz ? Math.max(windowHz[0], windowHz[1]) : globalMaxF;

  // Collect finite points inside the fit window
  const xFit: number[] = [];
  const yFit: number[] = [];
  for (let i = 0; i < nTotal; i++) {
    const f = freqsHz[i]!;
    const y = values[i]!;
    if (!Number.isFinite(f) || !Number.isFinite(y)) continue;
    if (f >= wLo && f <= wHi) {
      xFit.push(f);
      yFit.push(y);
    }
  }

  if (xFit.length < 3) {
    const fallbackCurve = new Array<number>(nTotal).fill(yFit[0] ?? 0);
    const fallbackRes = new Array<number>(nTotal);
    for (let i = 0; i < nTotal; i++) fallbackRes[i] = values[i]! - fallbackCurve[i]!;
    return {
      model,
      fResHz: xFit[0] ?? globalMinF,
      fwhmHz: 0,
      qFactor: 0,
      phaseRad: 0,
      amplitude: 0,
      baseline: yFit[0] ?? 0,
      rSquared: 0,
      rmse: 0,
      curve: fallbackCurve,
      residuals: fallbackRes,
      windowHz: [wLo, wHi],
      converged: false,
    };
  }

  // Normalize frequencies to [-1, 1] for crisp numerical conditioning (especially at GHz ~ 1e10!)
  const fCenter = 0.5 * (wLo + wHi);
  const fHalfSpan = Math.max(1e-6, 0.5 * (wHi - wLo));
  const m = xFit.length;
  const uFit = new Float64Array(m);
  for (let i = 0; i < m; i++) {
    uFit[i] = (xFit[i]! - fCenter) / fHalfSpan;
  }

  // Variable-projection linear least-squares evaluator for candidate (u0, gNorm)
  interface LinearSolution {
    sse: number;
    baseline: number;
    cL: number;
    cD: number;
    amplitude: number;
    phaseRad: number;
  }

  const solveLinear = (u0: number, gNorm: number): LinearSolution => {
    const g = Math.max(1e-5, gNorm);
    const g2 = g * g;
    if (model === "lorentzian") {
      const s00 = m;
      let s01 = 0;
      let s11 = 0;
      let b0 = 0;
      let b1 = 0;
      for (let i = 0; i < m; i++) {
        const du = uFit[i]! - u0;
        const L = g2 / (du * du + g2);
        const y = yFit[i]!;
        s01 += L;
        s11 += L * L;
        b0 += y;
        b1 += L * y;
      }
      const det = s00 * s11 - s01 * s01;
      const baseline = Math.abs(det) > 1e-18 ? (s11 * b0 - s01 * b1) / det : b0 / m;
      const cL = Math.abs(det) > 1e-18 ? (s00 * b1 - s01 * b0) / det : 0;
      let sse = 0;
      for (let i = 0; i < m; i++) {
        const du = uFit[i]! - u0;
        const pred = baseline + cL * (g2 / (du * du + g2));
        const r = yFit[i]! - pred;
        sse += r * r;
      }
      return { sse, baseline, cL, cD: 0, amplitude: cL, phaseRad: 0 };
    }

    // Dyson: y = baseline + cL * L(u) + cD * D(u)
    let s01 = 0;
    let s02 = 0;
    let s11 = 0;
    let s12 = 0;
    let s22 = 0;
    let b0 = 0;
    let b1 = 0;
    let b2 = 0;
    for (let i = 0; i < m; i++) {
      const du = uFit[i]! - u0;
      const denom = du * du + g2;
      const L = g2 / denom;
      const D = (g * du) / denom;
      const y = yFit[i]!;
      s01 += L;
      s02 += D;
      s11 += L * L;
      s12 += L * D;
      s22 += D * D;
      b0 += y;
      b1 += L * y;
      b2 += D * y;
    }
    const sol = solveSmallLinearSystem(
      [
        [m, s01, s02],
        [s01, s11 + 1e-14, s12],
        [s02, s12, s22 + 1e-14],
      ],
      [b0, b1, b2],
    );
    const baseline = sol ? sol[0]! : b0 / m;
    const cL = sol ? sol[1]! : 0;
    const cD = sol ? sol[2]! : 0;
    let sse = 0;
    for (let i = 0; i < m; i++) {
      const du = uFit[i]! - u0;
      const denom = du * du + g2;
      const pred = baseline + (cL * g2 + cD * g * du) / denom;
      const r = yFit[i]! - pred;
      sse += r * r;
    }
    const amplitude = Math.hypot(cL, cD);
    const phaseRad = Math.atan2(cD, cL);
    return { sse, baseline, cL, cD, amplitude, phaseRad };
  };

  // Step 1: Robust coarse grid search to avoid local minima (especially for dispersive Dyson shapes!)
  const minStepNorm = Math.max(1e-4, 2 / Math.max(4, m));
  let bestU0 = 0;
  let bestLogG = Math.log(0.15);
  let bestSse = Number.POSITIVE_INFINITY;

  // Include extremum index seed + uniform grid over u0 in [-0.95, 0.95] and log(g)
  const uSeeds: number[] = [];
  let maxAbsDevIdx = 0;
  const edgeBase = 0.5 * (yFit[0]! + yFit[m - 1]!);
  let maxDev = -1;
  for (let i = 0; i < m; i++) {
    const dev = Math.abs(yFit[i]! - edgeBase);
    if (dev > maxDev) {
      maxDev = dev;
      maxAbsDevIdx = i;
    }
  }
  uSeeds.push(uFit[maxAbsDevIdx]!);
  const nGridU = 17;
  for (let k = 0; k < nGridU; k++) {
    uSeeds.push(-0.9 + (1.8 * k) / (nGridU - 1));
  }
  const gSeeds = [0.02, 0.05, 0.12, 0.25, 0.5, 1.0];
  for (const uCand of uSeeds) {
    for (const gCand of gSeeds) {
      const res = solveLinear(uCand, gCand);
      if (res.sse < bestSse) {
        bestSse = res.sse;
        bestU0 = uCand;
        bestLogG = Math.log(gCand);
      }
    }
  }

  // Step 2: Nelder-Mead simplex refinement in 2D (u0, log(g))
  const objective = (u0: number, logG: number): number => {
    if (u0 < -1.35 || u0 > 1.35 || logG < Math.log(minStepNorm * 0.1) || logG > Math.log(8.0)) {
      return Number.POSITIVE_INFINITY;
    }
    return solveLinear(u0, Math.exp(logG)).sse;
  };

  interface SimplexVertex {
    u: number;
    lg: number;
    f: number;
  }

  let simplex: SimplexVertex[] = [
    { u: bestU0, lg: bestLogG, f: objective(bestU0, bestLogG) },
    { u: bestU0 + 0.08, lg: bestLogG, f: objective(bestU0 + 0.08, bestLogG) },
    { u: bestU0, lg: bestLogG + 0.25, f: objective(bestU0, bestLogG + 0.25) },
  ];

  let converged = false;
  const maxIter = 160;
  for (let iter = 0; iter < maxIter; iter++) {
    simplex.sort((a, b) => a.f - b.f);
    const s0 = simplex[0]!;
    const s1 = simplex[1]!;
    const s2 = simplex[2]!;
    const diam = Math.max(
      Math.hypot(s1.u - s0.u, s1.lg - s0.lg),
      Math.hypot(s2.u - s0.u, s2.lg - s0.lg),
    );
    if (diam < 1e-7) {
      converged = true;
      break;
    }

    const cu = 0.5 * (s0.u + s1.u);
    const clg = 0.5 * (s0.lg + s1.lg);

    // Reflection
    const ru = cu + (cu - s2.u);
    const rlg = clg + (clg - s2.lg);
    const rf = objective(ru, rlg);

    if (rf < s0.f) {
      // Expansion
      const eu = cu + 2 * (ru - cu);
      const elg = clg + 2 * (rlg - clg);
      const ef = objective(eu, elg);
      simplex[2] = ef < rf ? { u: eu, lg: elg, f: ef } : { u: ru, lg: rlg, f: rf };
    } else if (rf < s1.f) {
      simplex[2] = { u: ru, lg: rlg, f: rf };
    } else {
      // Contraction
      const ku = rf < s2.f ? cu + 0.5 * (ru - cu) : cu + 0.5 * (s2.u - cu);
      const klg = rf < s2.f ? clg + 0.5 * (rlg - clg) : clg + 0.5 * (s2.lg - clg);
      const kf = objective(ku, klg);
      if (kf < Math.min(rf, s2.f)) {
        simplex[2] = { u: ku, lg: klg, f: kf };
      } else {
        // Shrink
        const n1u = s0.u + 0.5 * (s1.u - s0.u);
        const n1lg = s0.lg + 0.5 * (s1.lg - s0.lg);
        const n2u = s0.u + 0.5 * (s2.u - s0.u);
        const n2lg = s0.lg + 0.5 * (s2.lg - s0.lg);
        simplex = [
          s0,
          { u: n1u, lg: n1lg, f: objective(n1u, n1lg) },
          { u: n2u, lg: n2lg, f: objective(n2u, n2lg) },
        ];
      }
    }
  }

  simplex.sort((a, b) => a.f - b.f);
  const opt = simplex[0]!;
  const optG = Math.exp(opt.lg);
  const finalLin = solveLinear(opt.u, optG);

  const fResHz = fCenter + opt.u * fHalfSpan;
  const halfWidthHz = optG * fHalfSpan;
  const fwhmHz = 2 * halfWidthHz;
  const qFactor = fwhmHz > 0 ? Math.abs(fResHz) / fwhmHz : 0;

  // Evaluate fitted curve and residuals over the full input array
  const curve = new Array<number>(nTotal);
  const residuals = new Array<number>(nTotal);
  const g2 = halfWidthHz * halfWidthHz;
  for (let i = 0; i < nTotal; i++) {
    const df = freqsHz[i]! - fResHz;
    const denom = df * df + g2;
    const val =
      model === "lorentzian"
        ? finalLin.baseline + (finalLin.amplitude * g2) / denom
        : finalLin.baseline +
          (finalLin.amplitude * (g2 * Math.cos(finalLin.phaseRad) + halfWidthHz * df * Math.sin(finalLin.phaseRad))) /
            denom;
    curve[i] = val;
    residuals[i] = values[i]! - val;
  }

  let meanY = 0;
  for (let i = 0; i < m; i++) meanY += yFit[i]!;
  meanY /= m;
  let sst = 0;
  for (let i = 0; i < m; i++) {
    const dy = yFit[i]! - meanY;
    sst += dy * dy;
  }
  const rSquared = sst > 1e-24 ? Math.max(0, 1 - finalLin.sse / sst) : 1;
  const rmse = Math.sqrt(finalLin.sse / m);

  return {
    model,
    fResHz,
    fwhmHz,
    qFactor,
    phaseRad: finalLin.phaseRad,
    amplitude: finalLin.amplitude,
    baseline: finalLin.baseline,
    rSquared,
    rmse,
    curve,
    residuals,
    windowHz: [wLo, wHi],
    converged: converged || rSquared > 0.999,
  };
}

/**
 * Evaluates the Kittel resonance curve f_r(H) in GHz over an array of applied fields `fieldsT` (in Tesla).
 */
export function evalKittelCurveGHz(
  fieldsT: ArrayLike<number>,
  params: KittelCurveParams,
): number[] {
  const gammaGHzPerT = resolveGammaGHzPerT(params.gamma);
  const Meff_T =
    params.Meff_T != null && Number.isFinite(params.Meff_T)
      ? params.Meff_T
      : MU0 * (params.Ms ?? 800e3);
  const Hk_T = params.Hk_T ?? 0;
  const geometry = params.geometry ?? "in_plane";
  const n = Math.max(0, Math.round(params.psswOrder ?? 0));

  let hExT = 0;
  if (n > 0 && params.Aex != null && params.d_nm != null && params.d_nm > 0) {
    const Ms = params.Ms ?? Meff_T / MU0;
    const dM = params.d_nm * 1e-9;
    const kPerp = (n * Math.PI) / dM;
    hExT = Ms > 0 ? ((2 * params.Aex) / Ms) * kPerp * kPerp : 0;
  }

  const out = new Array<number>(fieldsT.length);
  for (let i = 0; i < fieldsT.length; i++) {
    const H = fieldsT[i]!;
    if (geometry === "oop") {
      out[i] = gammaGHzPerT * Math.max(0, H + Hk_T + hExT - Meff_T);
    } else {
      const hEff = Math.max(0, H + Hk_T + hExT);
      out[i] = gammaGHzPerT * Math.sqrt(Math.max(0, hEff * (hEff + Meff_T)));
    }
  }
  return out;
}

/**
 * Fits in-plane Kittel parameters (Meff_T, Hk_T) with fixed or free gyromagnetic ratio
 * using exact linearized quadratic regression on f^2(H) = gamma^2 * (H + Hk) * (H + Hk + Meff).
 */
export function fitKittelCurve(
  fieldsT: ArrayLike<number>,
  freqsGHz: ArrayLike<number>,
  initial: Partial<KittelCurveParams> = {},
): KittelFitResult {
  const n = Math.min(fieldsT.length, freqsGHz.length);
  const fixedGamma = resolveGammaGHzPerT(initial.gamma);
  if (n < 2) {
    const Meff_T = initial.Meff_T ?? MU0 * (initial.Ms ?? 800e3);
    const Hk_T = initial.Hk_T ?? 0;
    const fittedGHz = evalKittelCurveGHz(fieldsT, { Meff_T, Hk_T, gamma: fixedGamma });
    return {
      Meff_T,
      Hk_T,
      gammaGHzPerT: fixedGamma,
      fittedGHz,
      residualsGHz: fittedGHz.map((f, i) => (freqsGHz[i] ?? 0) - f),
      rmseGHz: 0,
      rSquared: 1,
    };
  }

  // With gamma fixed: y_i = (f_i / gamma)^2 - H_i^2 = (Meff + 2*Hk) * H_i + Hk*(Hk + Meff) = p1 * H_i + p0
  let sH = 0;
  let sH2 = 0;
  let sY = 0;
  let sHY = 0;
  for (let i = 0; i < n; i++) {
    const H = fieldsT[i]!;
    const f = freqsGHz[i]!;
    const y = (f / fixedGamma) * (f / fixedGamma) - H * H;
    sH += H;
    sH2 += H * H;
    sY += y;
    sHY += H * y;
  }
  const denom = n * sH2 - sH * sH;
  const p1 = Math.abs(denom) > 1e-18 ? (n * sHY - sH * sY) / denom : MU0 * (initial.Ms ?? 800e3);
  const p0 = Math.abs(denom) > 1e-18 ? (sY - p1 * sH) / n : 0;

  // Solve Hk^2 - p1*Hk + p0 = 0 => Hk = (p1 - sqrt(p1^2 - 4*p0)) / 2 (physical smaller root near 0)
  // Wait: p1 = Meff + 2*Hk, p0 = Hk*(Hk + Meff) = Hk*(p1 - Hk) => Hk^2 - p1*Hk + p0 = 0!
  const disc = Math.max(0, p1 * p1 - 4 * p0);
  const Hk_T = 0.5 * (p1 - Math.sqrt(disc));
  const Meff_T = Math.max(0, p1 - 2 * Hk_T);

  const fittedGHz = evalKittelCurveGHz(fieldsT, { Meff_T, Hk_T, gamma: fixedGamma });
  let sse = 0;
  let meanF = 0;
  for (let i = 0; i < n; i++) meanF += freqsGHz[i]!;
  meanF /= n;
  let sst = 0;
  const residualsGHz = new Array<number>(n);
  for (let i = 0; i < n; i++) {
    const r = freqsGHz[i]! - fittedGHz[i]!;
    residualsGHz[i] = r;
    sse += r * r;
    const df = freqsGHz[i]! - meanF;
    sst += df * df;
  }

  return {
    Meff_T,
    Hk_T,
    gammaGHzPerT: fixedGamma,
    fittedGHz,
    residualsGHz,
    rmseGHz: Math.sqrt(sse / n),
    rSquared: sst > 1e-24 ? Math.max(0, 1 - sse / sst) : 1,
  };
}

/**
 * Performs linear Gilbert linewidth regression Delta f(f) = Delta f_0 + (2 * alpha * E) * f
 * and isolates the non-Gilbert Two-Magnon Scattering (TMS) residual and nonlinear curve.
 */
export function fitGilbertLinewidth(
  freqsGHz: ArrayLike<number>,
  fwhmGHz: ArrayLike<number>,
  options: GilbertLinewidthFitOptions = {},
): GilbertLinewidthFitResult {
  const n = Math.min(freqsGHz.length, fwhmGHz.length);
  const ellipticity = Math.max(1.0, options.ellipticity ?? 1.0);

  if (n < 2) {
    const val = n === 1 ? fwhmGHz[0]! : 0;
    return {
      alpha: 0,
      df0GHz: val,
      slope: 0,
      ellipticity,
      rSquared: 1,
      linearCurveGHz: n === 1 ? [val] : [],
      tmsResidual: n === 1 ? [0] : [],
      tmsRmsGHz: 0,
      tmsCurveGHz: n === 1 ? [val] : [],
      tmsAmplitudeGHz: 0,
    };
  }

  let sx = 0;
  let sy = 0;
  let sxx = 0;
  let sxy = 0;
  let fMin = Number.POSITIVE_INFINITY;
  let fMax = Number.NEGATIVE_INFINITY;
  for (let i = 0; i < n; i++) {
    const x = freqsGHz[i]!;
    const y = fwhmGHz[i]!;
    sx += x;
    sy += y;
    sxx += x * x;
    sxy += x * y;
    if (x < fMin) fMin = x;
    if (x > fMax) fMax = x;
  }

  const denom = n * sxx - sx * sx;
  const slope = Math.abs(denom) > 1e-18 ? (n * sxy - sx * sy) / denom : 0;
  const df0GHz = (sy - slope * sx) / n;
  const alpha = Math.max(0, slope / (2 * ellipticity));

  const meanY = sy / n;
  let sst = 0;
  let sse = 0;
  const linearCurveGHz = new Array<number>(n);
  const tmsResidual = new Array<number>(n);
  for (let i = 0; i < n; i++) {
    const lin = df0GHz + slope * freqsGHz[i]!;
    const res = fwhmGHz[i]! - lin;
    linearCurveGHz[i] = lin;
    tmsResidual[i] = res;
    sse += res * res;
    const dy = fwhmGHz[i]! - meanY;
    sst += dy * dy;
  }

  const rSquared = sst > 1e-24 ? Math.max(0, 1 - sse / sst) : 1;
  const tmsRmsGHz = Math.sqrt(sse / n);

  // Fit 1-parameter Two-Magnon Scattering correction atop the linear trend:
  // Delta f_TMS(f) = c0 + c1 * f + A_tms * atan(max(0, f - f_onset) / f_scale)
  const fOnset = options.tmsOnsetGHz ?? fMin;
  const fScale = Math.max(1.0, (fMax - fMin) * 0.35);
  let t01 = 0;
  let t02 = 0;
  let t11 = 0;
  let t12 = 0;
  let t22 = 0;
  let tb0 = 0;
  let tb1 = 0;
  let tb2 = 0;
  for (let i = 0; i < n; i++) {
    const f = freqsGHz[i]!;
    const y = fwhmGHz[i]!;
    const phi = Math.atan(Math.max(0, f - fOnset) / fScale);
    t01 += f;
    t02 += phi;
    t11 += f * f;
    t12 += f * phi;
    t22 += phi * phi;
    tb0 += y;
    tb1 += f * y;
    tb2 += phi * y;
  }
  const tmsSol = solveSmallLinearSystem(
    [
      [n, t01, t02],
      [t01, t11 + 1e-12, t12],
      [t02, t12, t22 + 1e-12],
    ],
    [tb0, tb1, tb2],
  );
  const tmsAmplitudeGHz = tmsSol ? Math.max(0, tmsSol[2]!) : 0;
  const tmsCurveGHz = new Array<number>(n);
  if (tmsSol && tmsSol[2]! > 0) {
    for (let i = 0; i < n; i++) {
      const f = freqsGHz[i]!;
      const phi = Math.atan(Math.max(0, f - fOnset) / fScale);
      tmsCurveGHz[i] = tmsSol[0]! + tmsSol[1]! * f + tmsSol[2]! * phi;
    }
  } else {
    for (let i = 0; i < n; i++) tmsCurveGHz[i] = linearCurveGHz[i]!;
  }

  return {
    alpha,
    df0GHz,
    slope,
    ellipticity,
    rSquared,
    linearCurveGHz,
    tmsResidual,
    tmsRmsGHz,
    tmsCurveGHz,
    tmsAmplitudeGHz,
  };
}

/** Evaluates Biot-Savart Karlqvist strip field (hx, hz) for a flat conductor centered at x0 of width w at standoff h. */
function stripField2D(x: number, x0: number, w: number, h: number): readonly [number, number] {
  const dx = x - x0;
  const halfW = 0.5 * w;
  const hSafe = Math.max(1e-4, h);
  const hx = Math.atan((dx + halfW) / hSafe) - Math.atan((dx - halfW) / hSafe);
  const r1Sq = (dx + halfW) * (dx + halfW) + hSafe * hSafe;
  const r2Sq = (dx - halfW) * (dx - halfW) + hSafe * hSafe;
  const hz = 0.5 * Math.log(r1Sq / Math.max(1e-18, r2Sq));
  return [hx, hz];
}

/** Evaluates complex spatial antenna drive field h_rf(x, y, z) at coordinates in um. */
function evalVirtualAntennaFieldAtPoint(
  xUm: number,
  yUm: number,
  preset: VirtualAntennaPreset,
  config: VirtualAntennaConfig,
): readonly [number, number, number, number, number, number] {
  const pol = config.polarization ?? "x";
  if (preset === "uniform") {
    if (pol === "y") return [0, 0, 1, 0, 0, 0];
    if (pol === "z") return [0, 0, 0, 0, 1, 0];
    if (pol === "sigma_plus") return [Math.SQRT1_2, 0, 0, Math.SQRT1_2, 0, 0];
    if (pol === "sigma_minus") return [Math.SQRT1_2, 0, 0, -Math.SQRT1_2, 0, 0];
    return [1, 0, 0, 0, 0, 0];
  }

  const wSig = Math.max(0.05, config.signalWidthUm ?? 2.0);
  const h = Math.max(0.02, config.standoffUm ?? 0.25);

  if (preset === "microstrip") {
    const [hx, hz] = stripField2D(xUm, 0, wSig, h);
    return [hx, 0, 0, 0, hz, 0];
  }

  if (preset === "cpw") {
    const gap = Math.max(0.05, config.gapUm ?? 1.0);
    const wGnd = Math.max(0.05, config.groundWidthUm ?? wSig);
    const gndOffset = 0.5 * wSig + gap + 0.5 * wGnd;
    const [hxS, hzS] = stripField2D(xUm, 0, wSig, h);
    const [hxL, hzL] = stripField2D(xUm, -gndOffset, wGnd, h);
    const [hxR, hzR] = stripField2D(xUm, gndOffset, wGnd, h);
    // Return current splits -0.5 on each ground plane
    const hx = hxS - 0.5 * (hxL + hxR);
    const hz = hzS - 0.5 * (hzL + hzR);
    return [hx, 0, 0, 0, hz, 0];
  }

  // mu-BLS: localized Gaussian optical detection spot sensitive primarily to out-of-plane m_z
  const fwhm = Math.max(0.05, config.spotDiameterUm ?? 0.3);
  const sigma = fwhm / (2 * Math.sqrt(2 * Math.LN2));
  const cx = config.spotCenterUm?.[0] ?? 0;
  const cy = config.spotCenterUm?.[1] ?? 0;
  const r2 = (xUm - cx) * (xUm - cx) + (yUm - cy) * (yUm - cy);
  const g = Math.exp(-r2 / (2 * sigma * sigma));
  return [0, 0, 0, 0, g, 0];
}

function sinc(x: number): number {
  return Math.abs(x) < 1e-8 ? 1 : Math.sin(x) / x;
}

/**
 * Computes TetraX-style virtual microwave antenna / mu-BLS modal coupling weights eta_nu
 * and reconstructs the antenna-weighted complex dynamic susceptibility chi'(f), chi''(f).
 *
 * Uses exact spatial inner product |<m_nu | h_rf>|^2 / (||m_nu||^2 ||h_rf||^2) when
 * spatial eigenvectors are provided, and analytic k-space / symmetry form factors otherwise.
 */
export function computeAntennaCouplingWeights(
  modes: readonly AntennaCouplingModeInput[],
  preset: VirtualAntennaPreset,
  config: VirtualAntennaConfig = {},
): AntennaCouplingResult {
  const fallbackAlpha = Math.max(1e-5, config.fallbackAlpha ?? 0.008);
  const rawWeights: number[] = new Array(modes.length);
  const resolvedFwhm: number[] = new Array(modes.length);

  for (let idx = 0; idx < modes.length; idx++) {
    const mode = modes[idx]!;
    const fwhm =
      mode.fwhmGHz != null && Number.isFinite(mode.fwhmGHz) && mode.fwhmGHz > 0
        ? mode.fwhmGHz
        : Math.max(0.02, 2 * (mode.alphaEff ?? fallbackAlpha) * Math.max(0.2, mode.frequencyGHz));
    resolvedFwhm[idx] = fwhm;

    if (mode.spatialField) {
      const sf = mode.spatialField;
      const nPts = Math.min(
        sf.reX.length,
        sf.imX.length,
        sf.reY.length,
        sf.imY.length,
        sf.reZ.length,
        sf.imZ.length,
        Math.floor(sf.positions.length / 3),
      );
      const coordScale = sf.coordsUnit === "um" ? 1 : 1e6;
      let dotRe = 0;
      let dotIm = 0;
      let normMSq = 0;
      let normHSq = 0;

      for (let p = 0; p < nPts; p++) {
        const w = sf.weights && p < sf.weights.length ? sf.weights[p]! : 1;
        const xUm = sf.positions[3 * p]! * coordScale;
        const yUm = sf.positions[3 * p + 1]! * coordScale;
        const [hrx, hix, hry, hiy, hrz, hiz] = evalVirtualAntennaFieldAtPoint(
          xUm,
          yUm,
          preset,
          config,
        );

        const mrx = sf.reX[p]!;
        const mix = sf.imX[p]!;
        const mry = sf.reY[p]!;
        const miy = sf.imY[p]!;
        const mrz = sf.reZ[p]!;
        const miz = sf.imZ[p]!;

        // Hermitian inner product <m | h> = sum m^* . h
        dotRe += w * (mrx * hrx + mix * hix + mry * hry + miy * hiy + mrz * hrz + miz * hiz);
        dotIm += w * (mrx * hix - mix * hrx + mry * hiy - miy * hry + mrz * hiz - miz * hrz);
        normMSq += w * (mrx * mrx + mix * mix + mry * mry + miy * miy + mrz * mrz + miz * miz);
        normHSq += w * (hrx * hrx + hix * hix + hry * hry + hiy * hiy + hrz * hrz + hiz * hiz);
      }

      rawWeights[idx] =
        normMSq > 1e-30 && normHSq > 1e-30
          ? (dotRe * dotRe + dotIm * dotIm) / (normMSq * normHSq)
          : 0;
    } else if (mode.presetCoupling?.[preset] != null) {
      rawWeights[idx] = Math.max(0, mode.presetCoupling[preset]!);
    } else {
      // Analytic k-space / symmetry coupling form factor
      const mAz = Math.abs(mode.azimuthalIndex ?? 0);
      const nRad = Math.abs(mode.radialIndex ?? 0);
      const k = Math.abs(mode.wavevectorRadPerUm ?? (mAz * 1.4 + nRad * 2.0));
      const wSig = Math.max(0.05, config.signalWidthUm ?? 2.0);
      const gap = Math.max(0.05, config.gapUm ?? 1.0);
      const h = Math.max(0.02, config.standoffUm ?? 0.25);

      if (preset === "uniform") {
        // Uniform RF excites only symmetric (m = 0) modes strongly; higher radial orders drop ~ 1/(2n+1)^2
        const symFactor = mAz === 0 ? 1 / Math.pow(2 * nRad + 1, 2) : 0.04 / (1 + mAz * mAz);
        rawWeights[idx] = symFactor * Math.exp(-0.2 * k * k);
      } else if (preset === "microstrip") {
        const env = Math.exp(-k * h) * Math.pow(sinc(0.5 * k * wSig), 2);
        const asymBoost = mAz === 1 ? 0.55 : mAz === 0 ? 0.85 : 0.35 / mAz;
        rawWeights[idx] = Math.max(0.02, env * asymBoost);
      } else if (preset === "cpw") {
        // CPW suppresses k = 0 and peaks near k_cpw ~ pi / (w_s + g)
        const pitch = wSig + gap;
        const cpwFilter = Math.pow(Math.sin(0.5 * k * pitch), 2) * Math.pow(sinc(0.5 * k * wSig), 2) * Math.exp(-k * h);
        const symBoost = mAz > 0 ? 0.85 : 0.38;
        rawWeights[idx] = Math.max(0.02, (0.25 + 1.4 * cpwFilter) * symBoost);
      } else {
        // mu-BLS: Gaussian optical spot detects localized & high-k modes up to k_max ~ 4 / d_BLS
        const dSpot = Math.max(0.05, config.spotDiameterUm ?? 0.3);
        const kFilter = Math.exp(-0.125 * k * k * dSpot * dSpot);
        const localBoost = mode.veffRatio != null ? 0.55 + 0.45 * (1 - Math.min(1, mode.veffRatio)) : 0.75;
        rawWeights[idx] = Math.max(0.05, kFilter * localBoost);
      }
    }
  }

  let maxRaw = 0;
  for (let i = 0; i < rawWeights.length; i++) {
    if (rawWeights[i]! > maxRaw) maxRaw = rawWeights[i]!;
  }

  const weights: AntennaCouplingModeWeight[] = modes.map((mode, i) => {
    const raw = rawWeights[i]!;
    const eta = maxRaw > 1e-30 ? raw / maxRaw : 0;
    return {
      id: mode.id,
      ...(mode.label ? { label: mode.label } : {}),
      frequencyGHz: mode.frequencyGHz,
      fwhmGHz: resolvedFwhm[i]!,
      eta,
      rawCoupling: raw,
      bright: eta >= 0.15,
    };
  });

  // Build frequency grid for susceptibility reconstruction
  let freqsGHz: number[];
  if (config.freqsGHz && config.freqsGHz.length > 0) {
    freqsGHz = Array.from(config.freqsGHz);
  } else if (modes.length === 0) {
    freqsGHz = [];
  } else {
    let minF = Number.POSITIVE_INFINITY;
    let maxF = Number.NEGATIVE_INFINITY;
    for (const m of modes) {
      if (m.frequencyGHz < minF) minF = m.frequencyGHz;
      if (m.frequencyGHz > maxF) maxF = m.frequencyGHz;
    }
    const lo = Math.max(0.1, minF - 2.5);
    const hi = Math.max(lo + 4.0, maxF + 3.0);
    const nPts = Math.max(32, Math.round(config.frequencyPointCount ?? 240));
    freqsGHz = new Array<number>(nPts);
    for (let i = 0; i < nPts; i++) {
      freqsGHz[i] = lo + (i / (nPts - 1)) * (hi - lo);
    }
  }

  const chiReal = new Array<number>(freqsGHz.length);
  const chiImag = new Array<number>(freqsGHz.length);
  const chiAbs = new Array<number>(freqsGHz.length);
  const powerAbs = new Array<number>(freqsGHz.length);

  for (let i = 0; i < freqsGHz.length; i++) {
    const f = freqsGHz[i]!;
    let re = 0;
    let im = 0;
    for (let k = 0; k < weights.length; k++) {
      const w = weights[k]!;
      const g = 0.5 * w.fwhmGHz;
      const df = w.frequencyGHz - f;
      const denom = df * df + g * g;
      re += (w.eta * g * df) / denom;
      im += (w.eta * g * g) / denom;
    }
    chiReal[i] = re;
    chiImag[i] = im;
    chiAbs[i] = Math.hypot(re, im);
    powerAbs[i] = Math.max(0, 2 * Math.PI * f * im);
  }

  return {
    preset,
    weights,
    freqsGHz,
    chiReal,
    chiImag,
    chiAbs,
    powerAbs,
  };
}

/**
 * Pure TypeScript ferromagnetic resonance (FMR) & spin-wave spectroscopy fitting engine:
 *   - Complex susceptibility extraction (chi', chi'', phase, absorbed power) from gamma.v1 & magnetic sweeps
 *   - Variable-projection nonlinear peak fitting (symmetric Lorentzian & asymmetric phase-mixed Dyson)
 *   - Kittel resonance curve evaluation & fitting (in-plane, out-of-plane, anisotropy, PSSW)
 *   - Gilbert linewidth linear regression + Two-Magnon Scattering (TMS) nonlinear residual analysis
 *   - TetraX-style Virtual Microwave Antenna (Uniform, Microstrip, CPW) & mu-BLS mode coupling re-weighting
 */

import { susceptibilityTensorEntries } from "./susceptibilityTensorEntries";
import { MU0, resolveGammaGHzPerT, solveSmitBeljersEquilibrium } from "./magnonicsPhysics";

export type ResonanceFitModel = "lorentzian" | "dyson" | "fano";
export type VirtualAntennaPreset = "uniform" | "microstrip" | "cpw" | "ubls";
export type HarmonicTimeConvention = "exp_plus_i_omega_t" | "exp_minus_i_omega_t";
export type SusceptibilityChannelKey =
  | "xx"
  | "xy"
  | "xz"
  | "yx"
  | "yy"
  | "yz"
  | "zx"
  | "zy"
  | "zz";

export interface ExtractSusceptibilityOptions {
  /** Explicit tensor channel (e.g. "xx", "yy", or numeric component index) held fixed across all frequencies. */
  readonly channel?: SusceptibilityChannelKey | number;
  /** Explicit drive polarization vector e_rf for e_det^H * chi * e_rf projection on 3x3 tensors. */
  readonly driveVector?: readonly [number, number, number];
  /** Explicit detection polarization vector e_det for e_det^H * chi * e_rf projection on 3x3 tensors. */
  readonly detectVector?: readonly [number, number, number];
  /** Override calibration flag (e.g. false for raw temporal FFT without h_rf deconvolution). */
  readonly isCalibratedSusceptibility?: boolean;
  /** Optional explicit quantity label for axis/legend honesty. */
  readonly quantityLabel?: string;
  /** Harmonic time convention governing the sign of Im(chi) in P_abs ~ +/- omega * Im(chi). */
  readonly timeConvention?: HarmonicTimeConvention;
}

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
  /** True when the spectrum represents calibrated susceptibility R/S or drive-projected SI chi; false for uncalibrated FFT. */
  isCalibratedSusceptibility?: boolean;
  /** Human-readable physical quantity & unit label for the primary ordinate axis. */
  quantityLabel?: string;
  /** Distinguishes calibrated physical W/m^3 absorbed power density from drive-projected proxy or relative omega*chi''. */
  powerAbsKind?: "physical_w_per_m3" | "drive_projected_proxy" | "relative_omega_chi_imag";
  /** Physical unit for powerAbs ("W/m³" only when solver publishes physical_power_density === true). */
  powerAbsUnit?: string;
  /** Selected tensor / projection channel held fixed across the entire spectrum. */
  selectedChannelLabel?: string;
  /** Resolved harmonic time convention used to compute relative absorbed power. */
  timeConvention?: HarmonicTimeConvention;
}

export interface ResonancePeakFitResult {
  model: ResonanceFitModel;
  fResHz: number;
  fwhmHz: number;
  qFactor: number;
  phaseRad: number;
  /** Fano asymmetry parameter q = cot(phi / 2) when model === "fano". */
  fanoQ?: number | null;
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
  /** Optional explicit polar field angle theta_H from film plane in degrees [0, 90] (overrides geometry when set). */
  theta_H_deg?: number;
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
  /** True when gamma was fitted as a free parameter; false when held fixed. */
  gammaFitted?: boolean;
  /** True when H_k was fitted as a free parameter; false when held fixed (e.g. single OOP sweep). */
  hkFitted?: boolean;
  fittedGHz: number[];
  residualsGHz: number[];
  rmseGHz: number;
  rSquared: number;
}

export interface GilbertLinewidthFitOptions {
  /** Verba-Korber ellipticity factor E_nu >= 1 (default 1.0, so slope = 2 * alpha * E). */
  ellipticity?: number;
  /** Optional per-point exact field-dependent Kittel ellipticity epsilon(H_i) >= 1. */
  fieldEllipticities?: readonly number[];
  /** Optional effective magnetization mu_0 * M_eff in Tesla for Arias–Mills TMS kernel. */
  Meff_T?: number;
  /** Optional gyromagnetic ratio gamma/(2*pi) in GHz/T for Arias–Mills f_M = gamma * Meff_T. */
  gamma?: number;
  /** Field geometry: Arias–Mills TMS vanishes for out-of-plane saturation (theta_M > 45 deg). */
  geometry?: "in_plane" | "oop";
  /** Optional onset frequency in GHz for Two-Magnon Scattering model (auto-estimated if omitted). */
  tmsOnsetGHz?: number;
}

export interface GilbertLinewidthFitResult {
  /** Linear Gilbert-only damping alpha = slope / (2 * ellipticity). */
  alpha: number;
  /** Linear Gilbert-only inhomogeneous broadening Delta f_0 at f = 0 in GHz. */
  df0GHz: number;
  /** Linear slope d(FWHM)/df (dimensionless). */
  slope: number;
  ellipticity: number;
  /** R^2 of the linear Gilbert-only model. */
  rSquared: number;
  linearCurveGHz: number[];
  /** Non-Gilbert residual (fwhmGHz[i] - linearCurveGHz[i]) exposing Two-Magnon Scattering curvature. */
  tmsResidual: number[];
  /** RMS residual of the linear Gilbert-only fit in GHz (kept for backward compatibility). */
  tmsRmsGHz: number;
  /** Fitted Gilbert + Arias–Mills Two-Magnon Scattering curve in GHz. */
  tmsCurveGHz: number[];
  /** Fitted Arias–Mills TMS amplitude Gamma_TMS in GHz. */
  tmsAmplitudeGHz: number;
  /** Complete combined Gilbert+TMS model damping alpha (distinct from linear-only alpha!). */
  tmsAlpha: number;
  /** Complete combined Gilbert+TMS model inhomogeneous broadening Delta f_0 in GHz. */
  tmsDf0GHz: number;
  /** RMS residual of the combined Gilbert+TMS curve in GHz. */
  tmsFitRmsGHz: number;
  /** R^2 of the combined Gilbert+TMS model. */
  tmsRSquared: number;
  /** True when the combined Gilbert+TMS fit yielded a positive TMS amplitude (tmsAmplitudeGHz > 1e-6). */
  tmsActive: boolean;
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
  /** Harmonic time convention for synthetic susceptibility reconstruction (default "exp_minus_i_omega_t" for positive Im(chi)). */
  timeConvention?: HarmonicTimeConvention;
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

const CHANNEL_KEY_TO_INDEX: Readonly<Record<SusceptibilityChannelKey, number>> = {
  xx: 0,
  xy: 1,
  xz: 2,
  yx: 3,
  yy: 4,
  yz: 5,
  zx: 6,
  zy: 7,
  zz: 8,
};

function parseAxisVector(raw: unknown): readonly [number, number, number] | null {
  if (typeof raw === "string") {
    const k = raw.trim().toLowerCase();
    if (k === "x") return [1, 0, 0];
    if (k === "y") return [0, 1, 0];
    if (k === "z") return [0, 0, 1];
    return null;
  }
  if (Array.isArray(raw) && raw.length >= 3) {
    const x = toFiniteNumber(raw[0]);
    const y = toFiniteNumber(raw[1]);
    const z = toFiniteNumber(raw[2]);
    if (x != null && y != null && z != null) {
      const mag = Math.hypot(x, y, z);
      if (mag > 1e-12) return [x / mag, y / mag, z / mag];
    }
  }
  return null;
}

function extractComplexEntriesFromRaw(raw: unknown): { re: number; im: number }[] | null {
  if (raw == null) return null;
  const rec = asRecord(raw);
  if (rec) {
    const re = toFiniteNumber(rec.real ?? rec.re);
    const im = toFiniteNumber(rec.imag ?? rec.im);
    if (re != null && im != null) return [{ re, im }];
    return null;
  }
  if (!Array.isArray(raw) || raw.length === 0) return null;

  // Nested 3x3 matrix of [re, im] pairs -> flatten to 9 entries
  if (
    raw.length === 3 &&
    Array.isArray(raw[0]) &&
    raw[0].length === 3 &&
    (Array.isArray((raw[0] as unknown[])[0]) || asRecord((raw[0] as unknown[])[0]))
  ) {
    const flat: { re: number; im: number }[] = [];
    for (let r = 0; r < 3; r++) {
      const row = raw[r] as unknown[];
      for (let c = 0; c < 3; c++) {
        const cell = row[c];
        if (Array.isArray(cell) && cell.length >= 2) {
          const re = toFiniteNumber(cell[0]);
          const im = toFiniteNumber(cell[1]);
          if (re != null && im != null) flat.push({ re, im });
        } else {
          const cellRec = asRecord(cell);
          const re = cellRec ? toFiniteNumber(cellRec.real ?? cellRec.re) : null;
          const im = cellRec ? toFiniteNumber(cellRec.imag ?? cellRec.im) : null;
          if (re != null && im != null) flat.push({ re, im });
        }
      }
    }
    return flat.length === 9 ? flat : null;
  }

  // Array of pairs [[re, im], ...] or [{ re, im }, ...] (or rectangular matrix of pairs)
  if (Array.isArray(raw[0]) || asRecord(raw[0])) {
    const out: { re: number; im: number }[] = [];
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
        out.push({ re, im });
      }
    }
    return out.length > 0 ? out : null;
  }

  // Flat pair [re, im] when exactly 2 numbers
  if (raw.length === 2) {
    const re = toFiniteNumber(raw[0]);
    const im = toFiniteNumber(raw[1]);
    if (re != null && im != null) return [{ re, im }];
  }
  return null;
}

function projectTensorEntries(
  entries: readonly { re: number; im: number }[],
  driveVec: readonly [number, number, number],
  detectVec: readonly [number, number, number],
): { re: number; im: number } | null {
  if (entries.length === 9) {
    let re = 0;
    let im = 0;
    for (let i = 0; i < 3; i++) {
      for (let j = 0; j < 3; j++) {
        const w = detectVec[i]! * driveVec[j]!;
        const cell = entries[i * 3 + j]!;
        re += w * cell.re;
        im += w * cell.im;
      }
    }
    return { re, im };
  }
  if (entries.length === 3) {
    // Diagonal [chi_xx, chi_yy, chi_zz]
    const re =
      detectVec[0]! * driveVec[0]! * entries[0]!.re +
      detectVec[1]! * driveVec[1]! * entries[1]!.re +
      detectVec[2]! * driveVec[2]! * entries[2]!.re;
    const im =
      detectVec[0]! * driveVec[0]! * entries[0]!.im +
      detectVec[1]! * driveVec[1]! * entries[1]!.im +
      detectVec[2]! * driveVec[2]! * entries[2]!.im;
    return { re, im };
  }
  return null;
}

/**
 * Extracts separated complex susceptibility spectra (`chiReal`, `chiImag`, `chiAbs`, `phaseRad`, `powerAbs`)
 * from any Fullmag spectroscopy payload while holding a SINGLE consistent tensor projection / channel
 * across the entire frequency sweep and preserving solver provenance & power calibration semantics.
 */
export function extractComplexSusceptibility(
  gammaOrSweep: unknown,
  options: ExtractSusceptibilityOptions = {},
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
    isCalibratedSusceptibility: false,
    powerAbsKind: "relative_omega_chi_imag",
    powerAbsUnit: "arb.",
  };

  if (gammaOrSweep == null) return empty;

  // Case A: Array of FrequencyResponsePoint-like objects directly
  if (Array.isArray(gammaOrSweep)) {
    return extractFromResponsePoints(gammaOrSweep, options);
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
    const hasSourceDeconv = Boolean(srcRe && srcIm && srcRe.length > 0 && srcIm.length > 0);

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

      outFreqsHz.push(f);
      outFreqsGHz.push(f * 1e-9);
      chiReal.push(cr);
      chiImag.push(ci);
      chiAbs.push(absVal);
      phaseRad.push(ph);
    }

    const resolvedConv = resolveSpectrumTimeConvention(
      [options.timeConvention, payload.phase_convention, payload.time_convention],
      chiImag,
    );
    const absSign = resolvedConv === "exp_plus_i_omega_t" ? -1 : 1;
    for (let i = 0; i < outFreqsGHz.length; i++) {
      powerAbs.push(Math.max(0, absSign * 2 * Math.PI * outFreqsGHz[i]! * chiImag[i]!));
    }

    const isCalibrated = options.isCalibratedSusceptibility ?? hasSourceDeconv;
    return {
      freqsHz: outFreqsHz,
      freqsGHz: outFreqsGHz,
      chiReal,
      chiImag,
      chiAbs,
      phaseRad,
      powerAbs,
      sourceKind: "gamma_v1",
      isCalibratedSusceptibility: isCalibrated,
      quantityLabel:
        options.quantityLabel ??
        (isCalibrated ? "χ(f) = R(f)/S(f)" : "m̃(f) (uncalibrated arb.)"),
      powerAbsKind: "relative_omega_chi_imag",
      powerAbsUnit: "arb.",
      timeConvention: resolvedConv,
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
    }

    const resolvedConv = resolveSpectrumTimeConvention(
      [options.timeConvention, payload.phase_convention, payload.time_convention],
      chiImag,
    );
    const absSign = resolvedConv === "exp_plus_i_omega_t" ? -1 : 1;
    for (let i = 0; i < n; i++) {
      powerAbs.push(Math.max(0, absSign * 2 * Math.PI * freqsGHz[i]! * chiImag[i]!));
    }

    // Raw TrajectoryPostprocessResult carries `operation: "temporal_fft"` without drive deconvolution -> uncalibrated!
    const isRawTemporalFft =
      payload.operation === "temporal_fft" ||
      payload.isCalibratedSusceptibility === false ||
      payload.is_calibrated_susceptibility === false;
    const isCalibrated =
      options.isCalibratedSusceptibility ?? !isRawTemporalFft;

    return {
      freqsHz: freqsHz.slice(0, n),
      freqsGHz,
      chiReal,
      chiImag,
      chiAbs,
      phaseRad,
      powerAbs,
      sourceKind: "complex_arrays",
      isCalibratedSusceptibility: isCalibrated,
      quantityLabel:
        options.quantityLabel ??
        (isCalibrated
          ? "χ′, χ″ (arb.)"
          : "m̃(f) FFT spectrum (uncalibrated, no h_rf deconvolution)"),
      powerAbsKind: "relative_omega_chi_imag",
      powerAbsUnit: "arb.",
      timeConvention: resolvedConv,
    };
  }

  // Case D: Magnetic sweep / FrequencyResponseChartBuildResult with `points` / `frequencies` / `rows`
  const pointsCandidate =
    payload.points ?? payload.frequencies ?? payload.frequency_points ?? payload.rows;
  if (Array.isArray(pointsCandidate)) {
    return extractFromResponsePoints(pointsCandidate, options, payload);
  }

  return empty;
}

function parseExplicitHarmonicTimeConvention(raw: unknown): HarmonicTimeConvention | null {
  if (typeof raw !== "string") return null;
  const normalized = raw.trim().toLowerCase().replace(/\s+/g, "");
  if (
    normalized === "exp_plus_i_omega_t" ||
    normalized === "exp_i_omega_t" ||
    normalized === "exp(+i*omega*t)" ||
    normalized === "exp(+iwt)" ||
    normalized === "+iwt"
  ) {
    return "exp_plus_i_omega_t";
  }
  if (
    normalized === "exp_minus_i_omega_t" ||
    normalized === "exp(-i*omega*t)" ||
    normalized === "exp(-iwt)" ||
    normalized === "-iwt"
  ) {
    return "exp_minus_i_omega_t";
  }
  return null;
}

function resolveSpectrumTimeConvention(
  candidates: readonly unknown[],
  chiImag: readonly number[],
): HarmonicTimeConvention {
  for (const candidate of candidates) {
    const parsed = parseExplicitHarmonicTimeConvention(candidate);
    if (parsed !== null) return parsed;
  }
  // When no explicit convention is published, infer absorption polarity from the sweep:
  // Fullmag's exp(+i*omega*t) convention yields negative Im(chi) at passive resonance.
  let minIm = 0;
  let maxIm = 0;
  for (let i = 0; i < chiImag.length; i++) {
    const ci = chiImag[i]!;
    if (!Number.isFinite(ci)) continue;
    if (ci < minIm) minIm = ci;
    if (ci > maxIm) maxIm = ci;
  }
  if (minIm < 0 && -minIm > maxIm) {
    return "exp_plus_i_omega_t";
  }
  return "exp_minus_i_omega_t";
}

function extractFromResponsePoints(
  points: readonly unknown[],
  options: ExtractSusceptibilityOptions = {},
  parentMetadata?: Record<string, unknown>,
): ComplexSusceptibilitySpectrum {
  const freqsHz: number[] = [];
  const freqsGHz: number[] = [];
  const chiReal: number[] = [];
  const chiImag: number[] = [];
  const chiAbs: number[] = [];
  const phaseRad: number[] = [];
  const powerAbs: number[] = [];
  let sawComplex = false;

  // First pass: inspect provenance and multi-entry tensor shapes ONCE so ONE fixed channel
  // is held consistently across ALL frequency points (never switching components per frequency!).
  const firstPointRec = points.map((p) => asRecord(p)).find((r) => r != null) ?? null;
  const tensorProv = asRecord(
    firstPointRec?.susceptibility_tensor_provenance ??
      firstPointRec?.susceptibilityTensorProvenance ??
      parentMetadata?.susceptibility_tensor_provenance,
  );
  const powerProv = asRecord(
    firstPointRec?.absorbed_power_density_provenance ??
      firstPointRec?.absorbedPowerDensityProvenance ??
      parentMetadata?.absorbed_power_density_provenance,
  );

  const provKind = typeof tensorProv?.kind === "string" ? tensorProv.kind : "";
  const isDriveProjectedScalar =
    provKind === "drive_projected_si_susceptibility" || provKind === "drive_projected_scalar";
  const isCalibratedSi =
    options.isCalibratedSusceptibility ??
    (provKind === "drive_projected_si_susceptibility" ||
      tensorProv?.dimensionless_si_susceptibility === true ||
      provKind === "");

  const driveVec =
    options.driveVector ??
    parseAxisVector(
      firstPointRec?.drive_axis ??
        firstPointRec?.driveAxis ??
        tensorProv?.drive_axis ??
        parentMetadata?.drive_axis,
    );
  const detectVec =
    options.detectVector ??
    parseAxisVector(
      firstPointRec?.detect_axis ??
        firstPointRec?.detectAxis ??
        tensorProv?.detect_axis ??
        parentMetadata?.detect_axis,
    ) ??
    driveVec;

  let fixedChannelIndex: number | null = null;
  let selectedChannelLabel = "projected";
  if (typeof options.channel === "number" && Number.isInteger(options.channel) && options.channel >= 0) {
    fixedChannelIndex = options.channel;
    selectedChannelLabel = `ch[${options.channel}]`;
  } else if (typeof options.channel === "string" && options.channel in CHANNEL_KEY_TO_INDEX) {
    fixedChannelIndex = CHANNEL_KEY_TO_INDEX[options.channel];
    selectedChannelLabel = `χ_${options.channel}`;
  } else if (isDriveProjectedScalar) {
    fixedChannelIndex = 0;
    selectedChannelLabel = provKind;
  } else if (driveVec && detectVec) {
    selectedChannelLabel = `e_det† χ e_rf`;
  } else {
    // No explicit channel or drive vector: pick ONE fixed dominant channel index by total spectral
    // energy across the ENTIRE sweep so channel selection NEVER jumps between frequencies!
    const energyByIndex: number[] = [];
    for (const entry of points) {
      const item = asRecord(entry);
      if (!item) continue;
      const expReArr = item.susceptibilityReal ?? item.susceptibility_real;
      const expImArr = item.susceptibilityImag ?? item.susceptibility_imag;
      let pairs: { re: number; im: number }[] | null = null;
      if (Array.isArray(expReArr) && Array.isArray(expImArr) && expReArr.length > 0 && expImArr.length > 0) {
        pairs = [];
        const len = Math.min(expReArr.length, expImArr.length);
        for (let k = 0; k < len; k++) {
          const re = toFiniteNumber(expReArr[k]);
          const im = toFiniteNumber(expImArr[k]);
          if (re != null && im != null) pairs.push({ re, im });
        }
      } else {
        pairs = extractComplexEntriesFromRaw(
          item.susceptibility_tensor ?? item.susceptibilityTensor ?? item.susceptibility,
        );
      }
      if (!pairs) continue;
      for (let k = 0; k < pairs.length; k++) {
        const p = pairs[k]!;
        energyByIndex[k] = (energyByIndex[k] ?? 0) + p.re * p.re + p.im * p.im;
      }
    }
    if (energyByIndex.length > 0) {
      let bestIdx = 0;
      let bestEnergy = -1;
      for (let k = 0; k < energyByIndex.length; k++) {
        if ((energyByIndex[k] ?? 0) > bestEnergy) {
          bestEnergy = energyByIndex[k] ?? 0;
          bestIdx = k;
        }
      }
      fixedChannelIndex = bestIdx;
      selectedChannelLabel = energyByIndex.length === 1 ? "projected" : `ch[${bestIdx}]`;
    }
  }

  let sawPublishedPower = false;
  const publishedPowerByPoint: (number | null)[] = [];
  for (const entry of points) {
    const item = asRecord(entry);
    if (!item) continue;
    const f = toFiniteNumber(item.frequencyHz ?? item.frequency_hz);
    if (f == null) continue;

    // Gather multi-component complex susceptibility entries on this point
    const expReArr = item.susceptibilityReal ?? item.susceptibility_real;
    const expImArr = item.susceptibilityImag ?? item.susceptibility_imag;
    let cr: number | null = null;
    let ci: number | null = null;

    let pairs: { re: number; im: number }[] | null = null;
    if (Array.isArray(expReArr) && Array.isArray(expImArr) && expReArr.length > 0 && expImArr.length > 0) {
      pairs = [];
      const len = Math.min(expReArr.length, expImArr.length);
      for (let k = 0; k < len; k++) {
        const re = toFiniteNumber(expReArr[k]);
        const im = toFiniteNumber(expImArr[k]);
        if (re != null && im != null) pairs.push({ re, im });
      }
      if (pairs.length === 0) pairs = null;
    }

    if (!pairs) {
      // Check scalar chi_real / chi_imag on point
      const sr = toFiniteNumber(item.chiReal ?? item.chi_real);
      const si = toFiniteNumber(item.chiImag ?? item.chi_imag);
      if (sr != null && si != null) {
        cr = sr;
        ci = si;
        sawComplex = true;
      } else {
        pairs = extractComplexEntriesFromRaw(
          item.susceptibility_tensor ?? item.susceptibilityTensor ?? item.susceptibility,
        );
      }
    }

    if ((cr == null || ci == null) && pairs && pairs.length > 0) {
      if (fixedChannelIndex != null && fixedChannelIndex < pairs.length) {
        cr = pairs[fixedChannelIndex]!.re;
        ci = pairs[fixedChannelIndex]!.im;
        sawComplex = true;
      } else if (driveVec && detectVec) {
        const projected = projectTensorEntries(pairs, driveVec, detectVec);
        if (projected) {
          cr = projected.re;
          ci = projected.im;
          sawComplex = true;
        }
      }
      if (cr == null || ci == null) {
        // Fallback to index 0 consistently (never switching indices per frequency!)
        cr = pairs[0]!.re;
        ci = pairs[0]!.im;
        sawComplex = true;
      }
    }

    // 4. Fallback to polar amplitude & phase reconstruction
    const amp = toFiniteNumber(
      item.amplitude ?? item.response_amplitude ?? item.max_response_amplitude,
    );
    let polarPhase: number | null = null;
    if (cr == null || ci == null) {
      polarPhase = toFiniteNumber(item.phaseRad ?? item.phase_rad ?? item.response_phase);
      const a = amp ?? 0;
      const p = polarPhase ?? 0;
      cr = a * Math.cos(p);
      ci = a * Math.sin(p);
    }

    const absVal = Math.hypot(cr, ci);
    // response_phase can refer to a peak Cartesian component elsewhere in
    // the sample. A complex susceptibility has its own detector phase.
    const resolvedPhase = polarPhase ?? Math.atan2(ci, cr);
    const publishedPower = toFiniteNumber(
      item.absorbedPowerDensity ?? item.absorbed_power_density,
    );
    if (publishedPower != null) sawPublishedPower = true;
    publishedPowerByPoint.push(publishedPower);

    freqsHz.push(f);
    freqsGHz.push(f * 1e-9);
    chiReal.push(cr);
    chiImag.push(ci);
    chiAbs.push(absVal);
    phaseRad.push(resolvedPhase);
  }

  const resolvedConv = resolveSpectrumTimeConvention(
    [
      options.timeConvention,
      tensorProv?.basis === "applied_field_a_per_m" ? "exp_plus_i_omega_t" : null,
      powerProv?.phase_convention,
      powerProv?.time_convention,
      tensorProv?.phase_convention,
      tensorProv?.time_convention,
      firstPointRec?.phase_convention,
      firstPointRec?.time_convention,
      parentMetadata?.phase_convention,
      parentMetadata?.time_convention,
    ],
    chiImag,
  );
  const absSign = resolvedConv === "exp_plus_i_omega_t" ? -1 : 1;
  for (let i = 0; i < freqsGHz.length; i++) {
    const pub = publishedPowerByPoint[i];
    const relativeLoss = absSign * 2 * Math.PI * freqsGHz[i]! * chiImag[i]!;
    powerAbs.push(pub ?? (tensorProv?.basis === "applied_field_a_per_m"
      ? relativeLoss
      : Math.max(0, relativeLoss)));
  }

  const isPhysicalPowerDensity =
    sawPublishedPower &&
    (powerProv?.physical_power_density === true ||
      powerProv?.full_power_density === true ||
      powerProv?.units === "W/m^3");
  const powerAbsKind: ComplexSusceptibilitySpectrum["powerAbsKind"] = isPhysicalPowerDensity
    ? "physical_w_per_m3"
    : sawPublishedPower
      ? "drive_projected_proxy"
      : "relative_omega_chi_imag";
  const powerAbsUnit = isPhysicalPowerDensity ? "W/m³" : "arb.";

  const responseUnits =
    typeof tensorProv?.response_units === "string" ? tensorProv.response_units : null;
  const quantityLabel =
    options.quantityLabel ??
    (provKind === "drive_projected_si_susceptibility"
      ? "χ′, χ″ (SI, dimensionless)"
      : provKind === "drive_projected_scalar"
        ? `δm/h (${responseUnits ?? "m/A"})`
        : "χ′, χ″ (arb.)");

  return {
    freqsHz,
    freqsGHz,
    chiReal,
    chiImag,
    chiAbs,
    phaseRad,
    powerAbs,
    sourceKind: freqsHz.length === 0 ? "empty" : sawComplex ? "magnetic_sweep" : "polar_response",
    isCalibratedSusceptibility: isCalibratedSi,
    quantityLabel,
    powerAbsKind,
    powerAbsUnit,
    selectedChannelLabel,
    timeConvention: resolvedConv,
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

  const fanoSign =
    finalLin.cL < -1e-18 || (Math.abs(finalLin.cL) <= 1e-18 && finalLin.cD < 0)
      ? -1
      : 1;
  const canonicalFanoPhase = Math.atan2(
    fanoSign * finalLin.cD,
    fanoSign * finalLin.cL,
  );
  const fanoQ =
    model === "fano"
      ? Math.abs(Math.sin(canonicalFanoPhase * 0.5)) > 1e-6
        ? Math.cos(canonicalFanoPhase * 0.5) / Math.sin(canonicalFanoPhase * 0.5)
        : Math.cos(canonicalFanoPhase) >= 0
          ? Number.POSITIVE_INFINITY
          : 0
      : null;

  return {
    model,
    fResHz,
    fwhmHz,
    qFactor,
    phaseRad: finalLin.phaseRad,
    ...(model === "fano" ? { fanoQ } : {}),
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
 * Solves exact Smit–Beljers static equilibrium and tangent Hessian curvatures (h_theta, h_phi)
 * for FMR frequency & LLG ellipticity at arbitrary applied field magnitude `fieldT`, polar
 * angle `thetaHDeg` (0 = in-plane, 90 = out-of-plane), effective demagnetization `Meff_T`
 * (negative for PMA), and uniaxial in-plane anisotropy `Hk_T` (Baselgia et al., PRB 38, 2237).
 */
export function evalSmitBeljersFmrAtField(
  fieldT: number,
  params: KittelCurveParams,
): {
  readonly freqGHz: number;
  readonly ellipticity: number;
  readonly thetaMDeg: number;
  readonly hTheta_T: number;
  readonly hPhi_T: number;
  readonly isSaturated: boolean;
} {
  const gammaGHzPerT = resolveGammaGHzPerT(params.gamma);
  const Meff_T =
    params.Meff_T != null && Number.isFinite(params.Meff_T)
      ? params.Meff_T
      : MU0 * (params.Ms ?? 800e3);
  const Hk_T = params.Hk_T ?? 0;
  const geometry = params.geometry ?? "in_plane";
  const thetaHDeg =
    params.theta_H_deg != null && Number.isFinite(params.theta_H_deg)
      ? Math.max(0, Math.min(90, params.theta_H_deg))
      : geometry === "oop"
        ? 90
        : 0;
  const n = Math.max(0, Math.round(params.psswOrder ?? 0));

  let hExT = 0;
  if (n > 0 && params.Aex != null && params.d_nm != null && params.d_nm > 0) {
    const Ms = params.Ms ?? Math.max(1e3, Math.abs(Meff_T) / MU0);
    const dM = params.d_nm * 1e-9;
    const kPerp = (n * Math.PI) / dM;
    hExT = Ms > 0 ? ((2 * params.Aex) / Ms) * kPerp * kPerp : 0;
  }

  const B0 = Math.max(0, fieldT);
  const B_eff = Meff_T + Hk_T;

  // Special in-plane hard-axis case (Hk_T < 0, easy-plane Meff_T >= 0, B0 < |Hk_T|):
  // magnetization cants in-plane with cos(phi_M) = B0 / (-Hk_T).
  if (thetaHDeg <= 1e-6 && Hk_T < -1e-12 && B0 < -Hk_T && Meff_T >= 0) {
    const cosPhiM = Math.max(0, Math.min(1, B0 / -Hk_T));
    const sin2PhiM = Math.max(0, 1 - cosPhiM * cosPhiM);
    const hTheta_T = Meff_T + hExT;
    const hPhi_T = -Hk_T * sin2PhiM + hExT;
    const prod = Math.max(0, hTheta_T * hPhi_T);
    const freqGHz = gammaGHzPerT * Math.sqrt(prod);
    const ellipticity =
      prod > 1e-12 ? Math.max(1.0, (hTheta_T + hPhi_T) / (2 * Math.sqrt(prod))) : 1.0;
    return {
      freqGHz,
      ellipticity,
      thetaMDeg: 0,
      hTheta_T,
      hPhi_T,
      isSaturated: false,
    };
  }

  // Use the single shared Smit–Beljers equilibrium solver (reconstructing Ku from Meff_T = mu0*Ms - 2*Ku/Ms)
  const MsRef = params.Ms && params.Ms > 0 ? params.Ms : 800e3;
  const KuRef_kJpm3 = ((MU0 * MsRef - Meff_T) * MsRef) / 2e3;
  const eq = solveSmitBeljersEquilibrium(B0 * 1e3, thetaHDeg, MsRef, KuRef_kJpm3, Hk_T * 1e3);

  const rawHTheta = eq.hTheta_T + hExT;
  const rawHPhi = eq.hPhi_T + hExT;
  const hTheta_T = rawHTheta > 1e-10 ? rawHTheta : 0;
  const hPhi_T = rawHPhi > 1e-10 ? rawHPhi : 0;
  const prod = hTheta_T > 0 && hPhi_T > 0 ? hTheta_T * hPhi_T : 0;
  const freqGHz = gammaGHzPerT * Math.sqrt(prod);
  const ellipticity =
    prod > 1e-12 ? Math.max(1.0, (hTheta_T + hPhi_T) / (2 * Math.sqrt(prod))) : 1.0;

  return {
    freqGHz,
    ellipticity,
    thetaMDeg: eq.thetaMDeg,
    hTheta_T,
    hPhi_T,
    isSaturated: eq.isSaturated && B_eff === Meff_T + Hk_T,
  };
}

/**
 * Evaluates the Kittel / Smit–Beljers resonance curve f_r(H) in GHz over an array of applied fields
 * `fieldsT` (in Tesla), using exact tangent Hessian curvatures at the true equilibrium minimum
 * (including sub-saturation canted PMA & OOP states and arbitrary polar angle `theta_H_deg`).
 */
export function evalKittelCurveGHz(
  fieldsT: ArrayLike<number>,
  params: KittelCurveParams,
): number[] {
  const out = new Array<number>(fieldsT.length);
  for (let i = 0; i < fieldsT.length; i++) {
    out[i] = evalSmitBeljersFmrAtField(fieldsT[i]!, params).freqGHz;
  }
  return out;
}

/**
 * Evaluates the exact LLG Smit–Beljers / Kittel precession ellipticity factor epsilon(H) >= 1
 * from the two tangent energy Hessian curvatures `(h_theta, h_phi)` at equilibrium:
 *   epsilon(H) = (h_theta + h_phi) / (2 * sqrt(h_theta * h_phi))
 */
export function evalKittelEllipticity(
  fieldT: number,
  params: KittelCurveParams,
): number {
  return evalSmitBeljersFmrAtField(fieldT, params).ellipticity;
}

/**
 * Evaluates the Arias–Mills (1999) / Lenz et al. (2006) Two-Magnon Scattering (TMS)
 * dimensionless frequency kernel for an in-plane magnetized thin film:
 *   phi_TMS(f) = arcsin( sqrt( (sqrt(f^2 + (f_M/2)^2) - f_M/2) / (sqrt(f^2 + (f_M/2)^2) + f_M/2) ) )
 * Vanishes strictly for out-of-plane magnetization (theta_M > 45 deg).
 */
export function evalAriasMillsTmsKernel(
  freqGHz: number,
  fM_GHz: number,
  geometry: "in_plane" | "oop" = "in_plane",
): number {
  if (geometry === "oop" || freqGHz <= 0 || fM_GHz <= 1e-6) return 0;
  const halfFm = 0.5 * Math.abs(fM_GHz);
  const rad = Math.hypot(freqGHz, halfFm);
  const ratio = Math.max(0, Math.min(1, (rad - halfFm) / Math.max(1e-12, rad + halfFm)));
  return Math.asin(Math.sqrt(ratio));
}

/**
 * Fits Kittel parameters (Meff_T, Hk_T, and optionally gamma) for BOTH in-plane and OOP
 * geometries, preserving negative Meff_T < 0 for perpendicular magnetic anisotropy (PMA) films.
 */
export function fitKittelCurve(
  fieldsT: ArrayLike<number>,
  freqsGHz: ArrayLike<number>,
  initial: Partial<KittelCurveParams> & { readonly fitGamma?: boolean } = {},
): KittelFitResult {
  const n = Math.min(fieldsT.length, freqsGHz.length);
  const geometry = initial.geometry ?? "in_plane";
  const fixedGamma = resolveGammaGHzPerT(initial.gamma);
  const wantFitGamma = Boolean(initial.fitGamma) && n >= 3;

  if (n < 2) {
    const Meff_T = initial.Meff_T ?? MU0 * (initial.Ms ?? 800e3);
    const Hk_T = initial.Hk_T ?? 0;
    const fittedGHz = evalKittelCurveGHz(fieldsT, { Meff_T, Hk_T, gamma: fixedGamma, geometry });
    return {
      Meff_T,
      Hk_T,
      gammaGHzPerT: fixedGamma,
      gammaFitted: false,
      hkFitted: false,
      fittedGHz,
      residualsGHz: fittedGHz.map((f, i) => (freqsGHz[i] ?? 0) - f),
      rmseGHz: 0,
      rSquared: 1,
    };
  }

  let Meff_T: number;
  let Hk_T = initial.Hk_T ?? 0;
  let gammaGHzPerT = fixedGamma;
  let gammaFitted = false;
  const hkFitted = geometry !== "oop";

  if (geometry === "oop") {
    // Out-of-plane saturated Kittel: f(H) = gamma * sqrt((H - Meff - Hk)*(H - Meff)) ~ gamma * (H - (Meff + 0.5*Hk))
    // In a single OOP sweep H_k is non-identifiable independently from M_eff, so H_k is held fixed (hkFitted = false).
    const satFields: number[] = [];
    const satFreqs: number[] = [];
    for (let i = 0; i < n; i++) {
      const f = freqsGHz[i]!;
      const h = fieldsT[i]!;
      if (Number.isFinite(f) && Number.isFinite(h) && f > 1e-4) {
        satFields.push(h);
        satFreqs.push(f);
      }
    }
    const m = satFields.length;
    if (m >= 2 && wantFitGamma) {
      let sH = 0;
      let sF = 0;
      let sHH = 0;
      let sHF = 0;
      for (let i = 0; i < m; i++) {
        sH += satFields[i]!;
        sF += satFreqs[i]!;
        sHH += satFields[i]! * satFields[i]!;
        sHF += satFields[i]! * satFreqs[i]!;
      }
      const det = m * sHH - sH * sH;
      if (Math.abs(det) > 1e-18) {
        const slope = (m * sHF - sH * sF) / det;
        const intercept = (sF - slope * sH) / m;
        if (slope > 1 && slope < 100) {
          gammaGHzPerT = slope;
          gammaFitted = true;
          Meff_T = -intercept / gammaGHzPerT - 0.5 * Hk_T;
        } else {
          Meff_T = (sH - sF / fixedGamma) / m - 0.5 * Hk_T;
        }
      } else {
        Meff_T = initial.Meff_T ?? MU0 * (initial.Ms ?? 800e3);
      }
    } else if (m >= 1) {
      let sumOffset = 0;
      for (let i = 0; i < m; i++) {
        sumOffset += satFields[i]! - satFreqs[i]! / fixedGamma;
      }
      Meff_T = sumOffset / m - 0.5 * Hk_T;
    } else {
      Meff_T = initial.Meff_T ?? MU0 * (initial.Ms ?? 800e3);
    }
  } else if (wantFitGamma) {
    // 3-parameter quadratic fit: f^2(H) = c2 * H^2 + c1 * H + c0
    // where c2 = gamma^2, c1 = gamma^2 * (Meff + 2*Hk), c0 = gamma^2 * Hk * (Hk + Meff)
    let s0 = 0;
    let s1 = 0;
    let s2 = 0;
    let s3 = 0;
    let s4 = 0;
    let b0 = 0;
    let b1 = 0;
    let b2 = 0;
    for (let i = 0; i < n; i++) {
      const H = fieldsT[i]!;
      const y = freqsGHz[i]! * freqsGHz[i]!;
      const H2 = H * H;
      s0 += 1;
      s1 += H;
      s2 += H2;
      s3 += H2 * H;
      s4 += H2 * H2;
      b0 += y;
      b1 += H * y;
      b2 += H2 * y;
    }
    const sol = solveSmallLinearSystem(
      [
        [s0, s1, s2],
        [s1, s2, s3],
        [s2, s3, s4 + 1e-18],
      ],
      [b0, b1, b2],
    );
    if (sol && sol[2]! > 100 && sol[2]! < 4000) {
      gammaGHzPerT = Math.sqrt(sol[2]!);
      gammaFitted = true;
      const p1 = sol[1]! / sol[2]!;
      const p0 = sol[0]! / sol[2]!;
      const disc = Math.max(0, p1 * p1 - 4 * p0);
      // Choose physical root closest to initial Hk_T
      const r1 = 0.5 * (p1 - Math.sqrt(disc));
      const r2 = 0.5 * (p1 + Math.sqrt(disc));
      Hk_T = Math.abs(r1 - (initial.Hk_T ?? 0)) <= Math.abs(r2 - (initial.Hk_T ?? 0)) ? r1 : r2;
      Meff_T = p1 - 2 * Hk_T;
    } else {
      // Fall back to fixed-gamma fit if 3-parameter Hessian is poorly conditioned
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
      const disc = Math.max(0, p1 * p1 - 4 * p0);
      const r1 = 0.5 * (p1 - Math.sqrt(disc));
      const r2 = 0.5 * (p1 + Math.sqrt(disc));
      Hk_T = Math.abs(r1 - (initial.Hk_T ?? 0)) <= Math.abs(r2 - (initial.Hk_T ?? 0)) ? r1 : r2;
      Meff_T = p1 - 2 * Hk_T;
    }
  } else {
    // Fixed-gamma in-plane regression: y_i = (f_i / gamma)^2 - H_i^2 = (Meff + 2*Hk)*H_i + Hk*(Hk + Meff)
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
    const disc = Math.max(0, p1 * p1 - 4 * p0);
    // Allow negative Meff_T < 0 for PMA films: pick root closest to initial Hk_T (typically near 0)
    const r1 = 0.5 * (p1 - Math.sqrt(disc));
    const r2 = 0.5 * (p1 + Math.sqrt(disc));
    Hk_T = Math.abs(r1 - (initial.Hk_T ?? 0)) <= Math.abs(r2 - (initial.Hk_T ?? 0)) ? r1 : r2;
    Meff_T = p1 - 2 * Hk_T;
  }

  const fittedGHz = evalKittelCurveGHz(fieldsT, { Meff_T, Hk_T, gamma: gammaGHzPerT, geometry });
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
    gammaGHzPerT,
    gammaFitted,
    hkFitted,
    fittedGHz,
    residualsGHz,
    rmseGHz: Math.sqrt(sse / n),
    rSquared: sst > 1e-24 ? Math.max(0, 1 - sse / sst) : 1,
  };
}

/**
 * Performs Gilbert linewidth regression accounting for either exact per-field Kittel ellipticity
 * `epsilon(H_i)` (Delta f_i = Delta f_0 + 2 * alpha * epsilon_i * f_i) or constant ellipticity,
 * and returns TWO complete self-consistent model results:
 *   1. Linear Gilbert-only (`alpha`, `df0GHz`, `linearCurveGHz`, `rSquared`, `tmsRmsGHz`)
 *   2. Combined Gilbert + Arias–Mills TMS (`tmsAlpha`, `tmsDf0GHz`, `tmsAmplitudeGHz`,
 *      `tmsCurveGHz`, `tmsFitRmsGHz`, `tmsRSquared`, `tmsActive`)
 */
export function fitGilbertLinewidth(
  freqsGHz: ArrayLike<number>,
  fwhmGHz: ArrayLike<number>,
  options: GilbertLinewidthFitOptions = {},
): GilbertLinewidthFitResult {
  const n = Math.min(freqsGHz.length, fwhmGHz.length);
  const perPointEllip =
    options.fieldEllipticities && options.fieldEllipticities.length >= n
      ? options.fieldEllipticities
      : null;
  const constEllip = Math.max(1.0, options.ellipticity ?? 1.0);
  const meanEllip = perPointEllip
    ? Array.from({ length: n }, (_, i) => Math.max(1.0, perPointEllip[i]!)).reduce((a, b) => a + b, 0) /
      Math.max(1, n)
    : constEllip;

  if (n < 2) {
    const val = n === 1 ? fwhmGHz[0]! : 0;
    return {
      alpha: 0,
      df0GHz: val,
      slope: 0,
      ellipticity: meanEllip,
      rSquared: 1,
      linearCurveGHz: n === 1 ? [val] : [],
      tmsResidual: n === 1 ? [0] : [],
      tmsRmsGHz: 0,
      tmsCurveGHz: n === 1 ? [val] : [],
      tmsAmplitudeGHz: 0,
      tmsAlpha: 0,
      tmsDf0GHz: val,
      tmsFitRmsGHz: 0,
      tmsRSquared: 1,
      tmsActive: false,
    };
  }

  // 1. Linear Gilbert-only model: Delta f_i = df0 + (2 * alpha) * (epsilon_i * f_i)
  let sx = 0;
  let sy = 0;
  let sxx = 0;
  let sxy = 0;
  let fMin = Number.POSITIVE_INFINITY;
  let fMax = Number.NEGATIVE_INFINITY;
  const effX = new Array<number>(n);
  for (let i = 0; i < n; i++) {
    const f = freqsGHz[i]!;
    const eps = perPointEllip ? Math.max(1.0, perPointEllip[i]!) : constEllip;
    const x = eps * f;
    effX[i] = x;
    const y = fwhmGHz[i]!;
    sx += x;
    sy += y;
    sxx += x * x;
    sxy += x * y;
    if (f < fMin) fMin = f;
    if (f > fMax) fMax = f;
  }

  const denom = n * sxx - sx * sx;
  const twoAlpha = Math.abs(denom) > 1e-18 ? (n * sxy - sx * sy) / denom : 0;
  const df0GHz = (sy - twoAlpha * sx) / n;
  const alpha = Math.max(0, 0.5 * twoAlpha);
  const slope = twoAlpha * meanEllip;

  const meanY = sy / n;
  let sst = 0;
  let sse = 0;
  const linearCurveGHz = new Array<number>(n);
  const tmsResidual = new Array<number>(n);
  for (let i = 0; i < n; i++) {
    const lin = df0GHz + twoAlpha * effX[i]!;
    const res = fwhmGHz[i]! - lin;
    linearCurveGHz[i] = lin;
    tmsResidual[i] = res;
    sse += res * res;
    const dy = fwhmGHz[i]! - meanY;
    sst += dy * dy;
  }

  const rSquared = sst > 1e-24 ? Math.max(0, 1 - sse / sst) : 1;
  const tmsRmsGHz = Math.sqrt(sse / n);

  // 2. Complete combined Gilbert + Arias–Mills (1999) TMS model:
  //    Delta f_i = tmsDf0 + (2 * tmsAlpha) * (eps_i * f_i) + tmsAmplitude * Phi_AM(max(f_i - f_onset, 0))
  const geometry = options.geometry ?? "in_plane";
  const gamma = resolveGammaGHzPerT(options.gamma);
  const fMGHz =
    options.Meff_T != null && Number.isFinite(options.Meff_T)
      ? gamma * Math.abs(options.Meff_T)
      : Math.max(4.0, (fMax - fMin) * 1.4);
  const onsetGHz = Math.max(0, options.tmsOnsetGHz ?? 0);

  const tmsCurveGHz = new Array<number>(n);
  let tmsAmplitudeGHz = 0;
  let tmsAlpha = alpha;
  let tmsDf0GHz = df0GHz;
  let tmsFitRmsGHz = tmsRmsGHz;
  let tmsRSquared = rSquared;
  let tmsActive = false;

  if (geometry === "oop") {
    for (let i = 0; i < n; i++) tmsCurveGHz[i] = linearCurveGHz[i]!;
  } else {
    let t01 = 0;
    let t02 = 0;
    let t11 = 0;
    let t12 = 0;
    let t22 = 0;
    let tb0 = 0;
    let tb1 = 0;
    let tb2 = 0;
    const phiArr = new Array<number>(n);
    for (let i = 0; i < n; i++) {
      const f = freqsGHz[i]!;
      const x = effX[i]!;
      const y = fwhmGHz[i]!;
      // Exact onset shift max(f - f_onset, 0) (zero at and below onset, strictly positive above)
      const phi = evalAriasMillsTmsKernel(Math.max(0, f - onsetGHz), fMGHz, "in_plane");
      phiArr[i] = phi;
      t01 += x;
      t02 += phi;
      t11 += x * x;
      t12 += x * phi;
      t22 += phi * phi;
      tb0 += y;
      tb1 += x * y;
      tb2 += phi * y;
    }
    const tmsSol = solveSmallLinearSystem(
      [
        [n, t01, t02],
        [t01, t11 + 1e-15, t12],
        [t02, t12, t22 + 1e-15],
      ],
      [tb0, tb1, tb2],
    );

    // Non-negative least-squares (twoAlpha >= 0, gammaTms >= 0) on the combined Gilbert+TMS model
    let bestCand: { df0: number; twoAlpha: number; amp: number; sse: number } | null = null;
    const evalTmsCand = (candDf0: number, candTwoAlpha: number, candAmp: number) => {
      if (candAmp <= 1e-6 || candTwoAlpha < 0) return;
      let candSse = 0;
      for (let i = 0; i < n; i++) {
        const pred = candDf0 + candTwoAlpha * effX[i]! + candAmp * phiArr[i]!;
        const diff = fwhmGHz[i]! - pred;
        candSse += diff * diff;
      }
      if (!bestCand || candSse < bestCand.sse) {
        bestCand = { df0: candDf0, twoAlpha: candTwoAlpha, amp: candAmp, sse: candSse };
      }
    };

    if (tmsSol && tmsSol[2]! > 1e-6 && tmsSol[1]! >= -1e-9) {
      evalTmsCand(tmsSol[0]!, Math.max(0, tmsSol[1]!), tmsSol[2]!);
    } else if (tmsSol && tmsSol[2]! > 1e-6 && tmsSol[1]! < -1e-9) {
      // Active constraint boundary: twoAlpha = 0, fit (df0, gammaTms) by exact 2x2 OLS
      const detBoundary = n * t22 - t02 * t02;
      if (Math.abs(detBoundary) > 1e-18) {
        const bAmp = (n * tb2 - t02 * tb0) / detBoundary;
        const bDf0 = (tb0 - bAmp * t02) / n;
        evalTmsCand(bDf0, 0, bAmp);
      }
    }

    if (bestCand !== null && (bestCand as { sse: number }).sse < sse - 1e-15) {
      const accepted = bestCand as { df0: number; twoAlpha: number; amp: number; sse: number };
      tmsDf0GHz = accepted.df0;
      tmsAlpha = 0.5 * accepted.twoAlpha;
      tmsAmplitudeGHz = accepted.amp;
      tmsActive = true;
      for (let i = 0; i < n; i++) {
        tmsCurveGHz[i] = tmsDf0GHz + 2 * tmsAlpha * effX[i]! + tmsAmplitudeGHz * phiArr[i]!;
      }
      tmsFitRmsGHz = Math.sqrt(accepted.sse / n);
      tmsRSquared = sst > 1e-24 ? Math.max(0, 1 - accepted.sse / sst) : 1;
    } else {
      for (let i = 0; i < n; i++) tmsCurveGHz[i] = linearCurveGHz[i]!;
    }
  }

  return {
    alpha,
    df0GHz,
    slope,
    ellipticity: meanEllip,
    rSquared,
    linearCurveGHz,
    tmsResidual,
    tmsRmsGHz,
    tmsCurveGHz,
    tmsAmplitudeGHz,
    tmsAlpha,
    tmsDf0GHz,
    tmsFitRmsGHz,
    tmsRSquared,
    tmsActive,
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
        // Uniform RF couples strictly to k -> 0 symmetric (m = 0) modes; finite-k & odd-m modes are dark
        const symFactor = mAz === 0 ? 1 / Math.pow(2 * nRad + 1, 2) : 0.02 / (1 + mAz * mAz);
        const kEnvelope = k < 1e-6 ? 1.0 : Math.exp(-0.6 * k * k);
        rawWeights[idx] = symFactor * kEnvelope;
      } else if (preset === "microstrip") {
        // Exact Karlqvist microstrip Fourier power |h_rf(k)|^2 ~ exp(-2*k*h) * sinc^2(k * w_s / 2)
        const env = Math.exp(-2 * k * h) * Math.pow(sinc(0.5 * k * wSig), 2);
        const asymBoost = mAz === 1 ? 0.65 : mAz === 0 ? 0.85 : 0.35 / mAz;
        rawWeights[idx] = Math.max(1e-4, env * asymBoost);
      } else if (preset === "cpw") {
        // Exact GSG CPW Fourier power |h_rf(k)|^2 ~ sin^4(k * (w_s + g) / 2) * sinc^2(k * w_s / 2) * exp(-2*k*h)
        // Physically suppresses k = 0 uniform mode and peaks near k_cpw = pi / (w_s + g)
        const pitch = wSig + gap;
        const cpwFilter =
          Math.pow(Math.sin(0.5 * k * pitch), 4) *
          Math.pow(sinc(0.5 * k * wSig), 2) *
          Math.exp(-2 * k * h);
        const symBoost = mAz > 0 ? 1.0 : 0.65;
        rawWeights[idx] = Math.max(1e-4, cpwFilter * symBoost);
      } else {
        // mu-BLS: Gaussian optical spot detects localized & finite-k modes up to k_max ~ 4 / d_BLS
        const dSpot = Math.max(0.05, config.spotDiameterUm ?? 0.3);
        const kFilter = Math.exp(-0.125 * k * k * dSpot * dSpot);
        const localBoost = mode.veffRatio != null ? 0.55 + 0.45 * (1 - Math.min(1, mode.veffRatio)) : 0.75;
        rawWeights[idx] = Math.max(0.02, kFilter * localBoost);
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

  // Physical Lorentzian susceptibility normalization:
  // Under exp(-i*omega*t): chi(f) = sum_nu (eta_nu * g_ref) / ((f_nu - f) - i * g_nu), Im(chi) > 0, P_abs ~ +omega * Im(chi).
  // Under exp(+i*omega*t): chi(f) = sum_nu (eta_nu * g_ref) / ((f_nu - f) + i * g_nu), Im(chi) < 0, P_abs ~ -omega * Im(chi).
  // Peak |chi''(f_nu)| = eta_nu * (g_ref / g_nu) scales physically as 1 / alpha!
  const gRefGHz = 0.25;
  const imagSign = config.timeConvention === "exp_plus_i_omega_t" ? -1 : 1;
  for (let i = 0; i < freqsGHz.length; i++) {
    const f = freqsGHz[i]!;
    let re = 0;
    let im = 0;
    for (let k = 0; k < weights.length; k++) {
      const w = weights[k]!;
      const g = Math.max(1e-4, 0.5 * w.fwhmGHz);
      const df = w.frequencyGHz - f;
      const denom = df * df + g * g;
      re += (w.eta * gRefGHz * df) / denom;
      im += imagSign * (w.eta * gRefGHz * g) / denom;
    }
    chiReal[i] = re;
    chiImag[i] = im;
    chiAbs[i] = Math.hypot(re, im);
    powerAbs[i] = Math.max(0, imagSign * 2 * Math.PI * f * im);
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

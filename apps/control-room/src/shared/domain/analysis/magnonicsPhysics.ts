/**
 * Pure TypeScript magnonics dipole-exchange dispersion, iso-frequency contour (IFC),
 * magnon-optics group velocity, caustic detection, DMI non-reciprocity, and 1D path engine.
 *
 * Implements the Kalinikos-Slavin (1986) dipole-exchange theory for thin ferromagnetic films
 * with interfacial Dzyaloshinskii-Moriya interaction (DMI), perpendicular standing spin-wave
 * (PSSW) subbands, and out-of-plane forward volume magnetostatic spin waves (FVMSW).
 *
 * Wavevector convention throughout this module:
 *   - `kzRadPerUm`: wavevector component parallel to in-plane static field H_0 || z (BV axis), in rad/um (10^6 m^-1).
 *   - `kyRadPerUm`: wavevector component perpendicular to in-plane H_0 (DE axis), in rad/um (10^6 m^-1).
 *   - Frequencies in GHz, group velocity in km/s (note: 1 GHz / (rad/um) = 1 km/s), decay length in um.
 */

export const MU0 = 4e-7 * Math.PI;
/** Standard free-electron gyromagnetic ratio gamma / (2 * pi) in GHz/T. */
export const DEFAULT_GAMMA_GHZ_PER_T = 28.02495;

export type DispersionRegime = "dipolar_saddle" | "exchange_wide" | "oop_fvmsw";
export type DispersionPathKind = "de" | "bv" | "angle" | "bz";

export interface MagnonicsMaterialParams {
  /** Saturation magnetization M_s in A/m (e.g. 800e3 for Permalloy). */
  Ms: number;
  /** Exchange stiffness A_ex in J/m (e.g. 13e-12 for Permalloy). */
  Aex: number;
  /**
   * Gyromagnetic ratio.
   * Values <= 1e6 are interpreted as gamma/(2*pi) in GHz/T (default 28.02495).
   * Values > 1e6 are auto-converted from angular gamma in rad/(s*T).
   */
  gamma?: number;
  /** External static magnetic bias field mu_0 * H_0 in mT. */
  H0_mT: number;
  /** Film thickness d in nm. */
  d_nm: number;
  /** Interfacial DMI constant D_int in mJ/m^2. */
  D_int_mJpm2: number;
  /** Gilbert damping parameter alpha. */
  alpha: number;
  /** Optional explicit internal field for OOP FVMSW in mT. */
  Hint_oop_mT?: number;
  /** Optional default dispersion regime when caller omits explicit regime argument. */
  regime?: DispersionRegime;
}

export const DEFAULT_PERMALLOY_PARAMS: Readonly<MagnonicsMaterialParams> = Object.freeze({
  Ms: 800e3,
  Aex: 13e-12,
  gamma: DEFAULT_GAMMA_GHZ_PER_T,
  H0_mT: 220,
  d_nm: 50,
  D_int_mJpm2: 0.0,
  alpha: 0.008,
});

export interface DispersionRegimeConfig {
  id: DispersionRegime;
  label: string;
  kzMaxRadPerUm: number;
  kyMaxRadPerUm: number;
  roiKzRadPerUm: number;
  roiKyRadPerUm: number;
  oop: boolean;
}

export interface DispersionGridOptions {
  /** Use zoomed ROI bounds (for 2D IFC saddle inspection) instead of full 3D bounds. */
  useRoiBounds?: boolean;
  /** Also compute n = 1 PSSW subband grid alongside n = 0 fundamental. */
  includePssw?: boolean;
  /** Explicit override for kz range [min, max] in rad/um. */
  kzRangeRadPerUm?: readonly [number, number];
  /** Explicit override for ky range [min, max] in rad/um. */
  kyRangeRadPerUm?: readonly [number, number];
  /** Optional separate ny grid count (defaults to nGrid). */
  nKy?: number;
}

export interface DispersionGrid2D {
  regime: DispersionRegime;
  params: MagnonicsMaterialParams;
  nKz: number;
  nKy: number;
  kzMinRadPerUm: number;
  kzMaxRadPerUm: number;
  kyMinRadPerUm: number;
  kyMaxRadPerUm: number;
  roiKzRadPerUm: number;
  roiKyRadPerUm: number;
  kzAxisRadPerUm: Float64Array;
  kyAxisRadPerUm: Float64Array;
  /** Row-major [j * nKz + i] where j indexes ky (0..nKy-1) and i indexes kz (0..nKz-1). */
  freqGHz: Float64Array;
  /** Optional PSSW n=1 subband grid in row-major order. */
  psswFreqGHz?: Float64Array;
  fMinGHz: number;
  fMaxGHz: number;
  /** True when generated from analytic Kalinikos-Slavin params; false for imported numeric grids. */
  isAnalytic: boolean;
}

export interface DispersionGradAndVg {
  freqGHz: number;
  dfDkzGHzPerRadPerUm: number;
  dfDkyGHzPerRadPerUm: number;
  vgZKmPerS: number;
  vgYKmPerS: number;
  vgMagKmPerS: number;
  vpKmPerS: number;
  /** Walk-off angle psi = atan2((k_hat x vg_hat)_z, k_hat . vg_hat) in radians. */
  walkoffRad: number;
  /** Walk-off angle psi in degrees. |psi| < 90 deg for forward waves, |psi| > 90 deg for backward volume waves. */
  walkoffDeg: number;
  /** Signed iso-frequency contour curvature kappa_IFC in (rad/um)^-1. */
  kappaIfc: number;
}

export interface IsoContourSegment {
  a: readonly [number, number];
  b: readonly [number, number];
}

export interface IsoFrequencyContourLevel {
  levelGHz: number;
  segments: IsoContourSegment[];
}

export interface CausticInflectionPoint {
  kzRadPerUm: number;
  kyRadPerUm: number;
  vgZKmPerS: number;
  vgYKmPerS: number;
  vgMagKmPerS: number;
  /** Propagation ray angle of v_g relative to +z (H_0 axis) in degrees [-180, 180]. */
  rayAngleDeg: number;
  /** Symmetric caustic ray-cone half-angle folded into [0, 90] degrees. */
  causticConeHalfAngleDeg: number;
  /** Walk-off angle psi between wavevector k and group velocity v_g in degrees. */
  walkoffAngleDeg: number;
  /** Dimensionless caustic beam focusing gain (>= 1, scales as |d kappa / d s|^(-1/2)). */
  focusingGain: number;
}

export interface CausticDetectionResult {
  f0GHz: number;
  inflections: CausticInflectionPoint[];
  /** Symmetric caustic ray-cone angles [-theta_c, +theta_c] in degrees, or null when isotropic / no caustics. */
  causticConeAnglesDeg: readonly [number, number] | null;
  meanConeHalfAngleDeg: number | null;
  maxFocusingGain: number;
  isIsotropic: boolean;
}

export interface NonReciprocityShiftResult {
  /** Row-major [j * nKz + i] array of Delta f(kz, ky) = f(+kz, +ky) - f(-kz, -ky) in GHz. */
  deltaFreqGHz: Float64Array;
  maxAbsShiftGHz: number;
  maxShiftAtKzRadPerUm: number;
  maxShiftAtKyRadPerUm: number;
  /** Estimated interfacial DMI constant D_int in mJ/m^2 fitted from d(Delta f)/dk_y at k_z = 0. */
  estimatedDintMJpm2: number | null;
}

export interface DispersionPathHighSymmetryMark {
  index: number;
  k: number;
  label: string;
}

export interface DispersionPath1DResult {
  pathKind: DispersionPathKind;
  angleDeg: number;
  /** Path coordinate s in rad/um (signed for de/bv/angle, cumulative for bz). */
  k: number[];
  kzRadPerUm: number[];
  kyRadPerUm: number[];
  fGHz: number[];
  psswFGHz: number[] | null;
  /** Directional group velocity |v_g| along the path tangent in km/s (one-sided near k=0). */
  vgKmPerS: number[];
  /** Magnon propagation decay length L_dec = |v_g| * tau in um. */
  lDecUm: number[];
  highSymmetryLabels: DispersionPathHighSymmetryMark[];
}

/** Resolves gyromagnetic ratio gamma / (2*pi) in GHz/T from either GHz/T or rad/(s*T). */
export function resolveGammaGHzPerT(gamma?: number): number {
  if (gamma == null || !Number.isFinite(gamma) || gamma <= 0) {
    return DEFAULT_GAMMA_GHZ_PER_T;
  }
  return gamma > 1e6 ? gamma / (2 * Math.PI * 1e9) : gamma;
}

/** Returns canonical wavevector box & ROI bounds (in rad/um) for each dispersion regime. */
export function getDispersionRegimeConfig(regime: DispersionRegime): DispersionRegimeConfig {
  if (regime === "exchange_wide") {
    return {
      id: "exchange_wide",
      label: "In-Plane Exchange Wide",
      kzMaxRadPerUm: 240.0,
      kyMaxRadPerUm: 240.0,
      roiKzRadPerUm: 220.0,
      roiKyRadPerUm: 220.0,
      oop: false,
    };
  }
  if (regime === "oop_fvmsw") {
    return {
      id: "oop_fvmsw",
      label: "Out-of-Plane FVMSW",
      kzMaxRadPerUm: 48.0,
      kyMaxRadPerUm: 48.0,
      roiKzRadPerUm: 46.0,
      roiKyRadPerUm: 46.0,
      oop: true,
    };
  }
  return {
    id: "dipolar_saddle",
    label: "In-Plane Dipolar Saddle (DE/BV)",
    kzMaxRadPerUm: 30.0,
    kyMaxRadPerUm: 4.5,
    roiKzRadPerUm: 4.2,
    roiKyRadPerUm: 4.2,
    oop: false,
  };
}

/**
 * Evaluates Kalinikos-Slavin (1986) dipole-exchange spin-wave frequency f_n(k_z, k_y) in GHz,
 * including PSSW subband index `subband` (n = 0, 1, ...) and interfacial DMI shift along k_y.
 *
 * Wavevectors `kzRadPerUm` and `kyRadPerUm` are in rad/um (10^6 m^-1).
 */
export function evalKalinikosSlavinFreqGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  subband = 0,
  regime?: DispersionRegime,
): number {
  const effectiveRegime = regime ?? params.regime ?? "dipolar_saddle";
  const gammaGHzPerT = resolveGammaGHzPerT(params.gamma);
  const Ms = Math.max(1e-3, params.Ms);
  const Aex = Math.max(0, params.Aex);
  const H0_T = Math.max(0, params.H0_mT) * 1e-3;
  const d_m = Math.max(0.5, params.d_nm) * 1e-9;
  const Dint_Jm2 = (params.D_int_mJpm2 || 0) * 1e-3;
  const n = Math.max(0, Math.round(subband));

  const mu0Ms = MU0 * Ms;
  const alphaEx = (2 * Aex) / (MU0 * Ms * Ms); // m^2

  const kz = kzRadPerUm * 1e6;
  const ky = kyRadPerUm * 1e6;
  const k2 = kz * kz + ky * ky;
  const k = Math.sqrt(k2);
  const kd = k * d_m;
  const kPerp = (n * Math.PI) / d_m;
  const kTot2 = k2 + kPerp * kPerp;

  // Kalinikos-Slavin unpinned dipolar form factor P_nn(kd)
  let Pnn: number;
  if (n === 0) {
    Pnn = kd < 1e-5 ? 0.5 * kd : 1 - (1 - Math.exp(-kd)) / kd;
  } else {
    const sign = n % 2 === 0 ? 1 : -1;
    const frac = k2 / Math.max(1e-30, kTot2);
    const surf = kd < 1e-5 ? 0 : ((2 * frac) / kd) * (1 - sign * Math.exp(-kd));
    Pnn = Math.max(0, Math.min(1, frac * (1 - surf)));
  }

  const wM = gammaGHzPerT * mu0Ms;
  const exTerm = wM * alphaEx * kTot2;

  if (effectiveRegime === "oop_fvmsw") {
    // Out-of-plane FVMSW: use explicit Hint_oop_mT, exact H0 - Ms above saturation,
    // or smooth effective internal bias scaled from H0_mT below saturation for sandbox continuity.
    const Hint_T =
      params.Hint_oop_mT != null && Number.isFinite(params.Hint_oop_mT)
        ? Math.max(0.001, params.Hint_oop_mT * 1e-3)
        : H0_T > mu0Ms
          ? H0_T - mu0Ms
          : Math.max(0.025, 0.07 * (H0_T / 0.22));
    const Om = gammaGHzPerT * Hint_T + exTerm;
    const f2 = Om * (Om + wM * Pnn);
    return Math.sqrt(Math.max(1e-4, f2));
  }

  // In-plane magnetized along z: cos(theta_k) = kz/k (BV), sin(theta_k) = ky/k (DE)
  const cos2 = k2 > 1e-18 ? (kz * kz) / k2 : 0;
  const sin2 = k2 > 1e-18 ? (ky * ky) / k2 : 0;
  const Om = gammaGHzPerT * H0_T + exTerm;

  // Exact Damon-Eshbach surface localization factor for n = 0
  const deSurf = n === 0 ? 0.25 * (1 - Math.exp(-2 * kd)) : Pnn * (1 - Pnn);
  const f2 = Om * (Om + wM * (1 - Pnn * cos2)) + wM * wM * deSurf * sin2;
  let freqGHz = Math.sqrt(Math.max(1e-4, f2));

  // Interfacial DMI linear non-reciprocity along k_y (perpendicular to in-plane M_0 || z)
  if (Math.abs(Dint_Jm2) > 1e-15) {
    const dfDmiGHz = ((gammaGHzPerT * 2 * Dint_Jm2) / Ms) * ky;
    freqGHz = Math.max(0.05, freqGHz + dfDmiGHz);
  }

  return freqGHz;
}

/**
 * Evaluates signed iso-frequency contour curvature
 * kappa_IFC = (f_zz * f_y^2 - 2 * f_zy * f_z * f_y + f_yy * f_z^2) / (f_z^2 + f_y^2)^(3/2)
 * in units of (rad/um)^-1.
 */
export function evalIfcCurvature(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  regime?: DispersionRegime,
  subband = 0,
): number {
  const effectiveRegime = regime ?? params.regime ?? "dipolar_saddle";
  const cfg = getDispersionRegimeConfig(effectiveRegime);
  const h = Math.max(0.08, Math.min(cfg.roiKzRadPerUm, cfg.roiKyRadPerUm) * 0.025);
  const f00 = evalKalinikosSlavinFreqGHz(kzRadPerUm, kyRadPerUm, params, subband, effectiveRegime);
  const fp0 = evalKalinikosSlavinFreqGHz(kzRadPerUm + h, kyRadPerUm, params, subband, effectiveRegime);
  const fm0 = evalKalinikosSlavinFreqGHz(kzRadPerUm - h, kyRadPerUm, params, subband, effectiveRegime);
  const f0p = evalKalinikosSlavinFreqGHz(kzRadPerUm, kyRadPerUm + h, params, subband, effectiveRegime);
  const f0m = evalKalinikosSlavinFreqGHz(kzRadPerUm, kyRadPerUm - h, params, subband, effectiveRegime);
  const fpp = evalKalinikosSlavinFreqGHz(kzRadPerUm + h, kyRadPerUm + h, params, subband, effectiveRegime);
  const fpm = evalKalinikosSlavinFreqGHz(kzRadPerUm + h, kyRadPerUm - h, params, subband, effectiveRegime);
  const fmp = evalKalinikosSlavinFreqGHz(kzRadPerUm - h, kyRadPerUm + h, params, subband, effectiveRegime);
  const fmm = evalKalinikosSlavinFreqGHz(kzRadPerUm - h, kyRadPerUm - h, params, subband, effectiveRegime);

  const fz = (fp0 - fm0) / (2 * h);
  const fy = (f0p - f0m) / (2 * h);
  const fzz = (fp0 - 2 * f00 + fm0) / (h * h);
  const fyy = (f0p - 2 * f00 + f0m) / (h * h);
  const fzy = (fpp - fpm - fmp + fmm) / (4 * h * h);
  const g2 = fz * fz + fy * fy;
  if (g2 < 1e-12) return 0;
  return (fzz * fy * fy - 2 * fzy * fz * fy + fyy * fz * fz) / Math.pow(g2, 1.5);
}

/**
 * Evaluates frequency gradient, group velocity v_g = 2*pi * grad_k(f) (in km/s),
 * phase velocity v_p, walk-off angle psi, and IFC curvature kappa_IFC.
 *
 * Uses one-sided directional derivatives near k = 0 so the symmetric Damon-Eshbach |k| cusp
 * never causes an artificial central-difference cancellation to |v_g| = 0.
 */
export function evalDispersionGradAndVg(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  regime?: DispersionRegime,
  subband = 0,
): DispersionGradAndVg {
  const effectiveRegime = regime ?? params.regime ?? "dipolar_saddle";
  const cfg = getDispersionRegimeConfig(effectiveRegime);
  const h = Math.max(0.05, Math.min(cfg.roiKzRadPerUm, cfg.roiKyRadPerUm) * 0.012);
  const f0 = evalKalinikosSlavinFreqGHz(kzRadPerUm, kyRadPerUm, params, subband, effectiveRegime);

  const dfDkz =
    Math.abs(kzRadPerUm) < h
      ? kzRadPerUm >= 0
        ? (evalKalinikosSlavinFreqGHz(kzRadPerUm + h, kyRadPerUm, params, subband, effectiveRegime) - f0) / h
        : (f0 - evalKalinikosSlavinFreqGHz(kzRadPerUm - h, kyRadPerUm, params, subband, effectiveRegime)) / h
      : (evalKalinikosSlavinFreqGHz(kzRadPerUm + h, kyRadPerUm, params, subband, effectiveRegime) -
          evalKalinikosSlavinFreqGHz(kzRadPerUm - h, kyRadPerUm, params, subband, effectiveRegime)) /
        (2 * h);

  const dfDky =
    Math.abs(kyRadPerUm) < h
      ? kyRadPerUm >= 0
        ? (evalKalinikosSlavinFreqGHz(kzRadPerUm, kyRadPerUm + h, params, subband, effectiveRegime) - f0) / h
        : (f0 - evalKalinikosSlavinFreqGHz(kzRadPerUm, kyRadPerUm - h, params, subband, effectiveRegime)) / h
      : (evalKalinikosSlavinFreqGHz(kzRadPerUm, kyRadPerUm + h, params, subband, effectiveRegime) -
          evalKalinikosSlavinFreqGHz(kzRadPerUm, kyRadPerUm - h, params, subband, effectiveRegime)) /
        (2 * h);

  // 1 GHz / (rad/um) = 10^9 s^-1 / 10^6 m^-1 = 1000 m/s = 1 km/s
  const vgZKmPerS = 2 * Math.PI * dfDkz;
  const vgYKmPerS = 2 * Math.PI * dfDky;
  const vgMagKmPerS = Math.hypot(vgZKmPerS, vgYKmPerS);

  const kMag = Math.hypot(kzRadPerUm, kyRadPerUm);
  const vpKmPerS = kMag > 1e-9 ? (2 * Math.PI * f0) / kMag : Number.POSITIVE_INFINITY;

  let walkoffRad = 0;
  if (kMag > 1e-9 && vgMagKmPerS > 1e-9) {
    const kHatZ = kzRadPerUm / kMag;
    const kHatY = kyRadPerUm / kMag;
    const vgHatZ = vgZKmPerS / vgMagKmPerS;
    const vgHatY = vgYKmPerS / vgMagKmPerS;
    const dot = kHatZ * vgHatZ + kHatY * vgHatY;
    const cross = kHatZ * vgHatY - kHatY * vgHatZ;
    walkoffRad = Math.atan2(cross, dot);
  }

  const kappaIfc = evalIfcCurvature(kzRadPerUm, kyRadPerUm, params, effectiveRegime, subband);

  return {
    freqGHz: f0,
    dfDkzGHzPerRadPerUm: dfDkz,
    dfDkyGHzPerRadPerUm: dfDky,
    vgZKmPerS,
    vgYKmPerS,
    vgMagKmPerS,
    vpKmPerS,
    walkoffRad,
    walkoffDeg: (walkoffRad * 180) / Math.PI,
    kappaIfc,
  };
}

/**
 * Builds a 2D dispersion grid f(k_z, k_y) over the requested regime and resolution.
 */
export function buildDispersionGrid2D(
  params: MagnonicsMaterialParams,
  regime: DispersionRegime = "dipolar_saddle",
  nGrid = 44,
  options: DispersionGridOptions = {},
): DispersionGrid2D {
  const cfg = getDispersionRegimeConfig(regime);
  const nKz = Math.max(4, Math.round(nGrid));
  const nKy = Math.max(4, Math.round(options.nKy ?? nGrid));

  const defaultKzMax = options.useRoiBounds ? cfg.roiKzRadPerUm : cfg.kzMaxRadPerUm;
  const defaultKyMax = options.useRoiBounds ? cfg.roiKyRadPerUm : cfg.kyMaxRadPerUm;

  const kzMin = options.kzRangeRadPerUm ? options.kzRangeRadPerUm[0] : -defaultKzMax;
  const kzMax = options.kzRangeRadPerUm ? options.kzRangeRadPerUm[1] : defaultKzMax;
  const kyMin = options.kyRangeRadPerUm ? options.kyRangeRadPerUm[0] : -defaultKyMax;
  const kyMax = options.kyRangeRadPerUm ? options.kyRangeRadPerUm[1] : defaultKyMax;

  const kzAxis = new Float64Array(nKz);
  const kyAxis = new Float64Array(nKy);
  for (let i = 0; i < nKz; i++) {
    kzAxis[i] = kzMin + (i / (nKz - 1)) * (kzMax - kzMin);
  }
  for (let j = 0; j < nKy; j++) {
    kyAxis[j] = kyMin + (j / (nKy - 1)) * (kyMax - kyMin);
  }

  const freqGHz = new Float64Array(nKz * nKy);
  const psswFreqGHz = options.includePssw ? new Float64Array(nKz * nKy) : undefined;
  let fMin = Number.POSITIVE_INFINITY;
  let fMax = Number.NEGATIVE_INFINITY;

  for (let j = 0; j < nKy; j++) {
    const ky = kyAxis[j]!;
    const rowOffset = j * nKz;
    for (let i = 0; i < nKz; i++) {
      const kz = kzAxis[i]!;
      const f0 = evalKalinikosSlavinFreqGHz(kz, ky, params, 0, regime);
      freqGHz[rowOffset + i] = f0;
      if (f0 < fMin) fMin = f0;
      if (f0 > fMax) fMax = f0;
      if (psswFreqGHz) {
        const f1 = evalKalinikosSlavinFreqGHz(kz, ky, params, 1, regime);
        psswFreqGHz[rowOffset + i] = f1;
        if (f1 > fMax) fMax = f1;
      }
    }
  }

  return {
    regime,
    params: { ...params, regime },
    nKz,
    nKy,
    kzMinRadPerUm: kzMin,
    kzMaxRadPerUm: kzMax,
    kyMinRadPerUm: kyMin,
    kyMaxRadPerUm: kyMax,
    roiKzRadPerUm: Math.min(Math.abs(kzMax), cfg.roiKzRadPerUm),
    roiKyRadPerUm: Math.min(Math.abs(kyMax), cfg.roiKyRadPerUm),
    kzAxisRadPerUm: kzAxis,
    kyAxisRadPerUm: kyAxis,
    freqGHz,
    ...(psswFreqGHz ? { psswFreqGHz } : {}),
    fMinGHz: Number.isFinite(fMin) ? fMin : 0,
    fMaxGHz: Number.isFinite(fMax) ? fMax : 0,
    isAnalytic: true,
  };
}

/**
 * Wraps an externally computed 2D dispersion grid (e.g. from 3D Space-Time FFT ridge extraction
 * or FEM 2D k-grid eigenmodes) into a canonical `DispersionGrid2D` usable by IFC, caustics,
 * non-reciprocity, and 1D path tools.
 */
export function createDispersionGrid2DFromData(
  kzAxisRadPerUm: ArrayLike<number>,
  kyAxisRadPerUm: ArrayLike<number>,
  freqGHz: ArrayLike<number>,
  params: Partial<MagnonicsMaterialParams> = {},
  regime: DispersionRegime = "dipolar_saddle",
): DispersionGrid2D {
  const nKz = kzAxisRadPerUm.length;
  const nKy = kyAxisRadPerUm.length;
  const kzAxis = Float64Array.from(kzAxisRadPerUm);
  const kyAxis = Float64Array.from(kyAxisRadPerUm);
  const freq = Float64Array.from(freqGHz);

  let fMin = Number.POSITIVE_INFINITY;
  let fMax = Number.NEGATIVE_INFINITY;
  for (let idx = 0; idx < freq.length; idx++) {
    const v = freq[idx]!;
    if (!Number.isFinite(v)) continue;
    if (v < fMin) fMin = v;
    if (v > fMax) fMax = v;
  }

  const kzMin = nKz > 0 ? kzAxis[0]! : 0;
  const kzMax = nKz > 0 ? kzAxis[nKz - 1]! : 0;
  const kyMin = nKy > 0 ? kyAxis[0]! : 0;
  const kyMax = nKy > 0 ? kyAxis[nKy - 1]! : 0;

  return {
    regime,
    params: { ...DEFAULT_PERMALLOY_PARAMS, ...params, regime },
    nKz,
    nKy,
    kzMinRadPerUm: kzMin,
    kzMaxRadPerUm: kzMax,
    kyMinRadPerUm: kyMin,
    kyMaxRadPerUm: kyMax,
    roiKzRadPerUm: Math.max(Math.abs(kzMin), Math.abs(kzMax)),
    roiKyRadPerUm: Math.max(Math.abs(kyMin), Math.abs(kyMax)),
    kzAxisRadPerUm: kzAxis,
    kyAxisRadPerUm: kyAxis,
    freqGHz: freq,
    fMinGHz: Number.isFinite(fMin) ? fMin : 0,
    fMaxGHz: Number.isFinite(fMax) ? fMax : 0,
    isAnalytic: false,
  };
}

/**
 * Clean Marching Squares contour extractor with asymptotic decider (saddle disambiguation)
 * for cases 5 and 10. Reusable for 3D base IFC, 2D IFC, and mode nodal lines.
 */
export function marchingSquaresSegments(
  grid: ArrayLike<number>,
  nx: number,
  ny: number,
  level: number,
  x0: number,
  x1: number,
  y0: number,
  y1: number,
): IsoContourSegment[] {
  if (nx < 2 || ny < 2 || !Number.isFinite(level)) return [];
  const segs: IsoContourSegment[] = [];
  const dx = (x1 - x0) / (nx - 1);
  const dy = (y1 - y0) / (ny - 1);

  const interp = (va: number, vb: number): number => {
    const d = vb - va;
    if (Math.abs(d) < 1e-12) return 0.5;
    return Math.max(0, Math.min(1, (level - va) / d));
  };

  for (let j = 0; j < ny - 1; j++) {
    const yA = y0 + j * dy;
    const yB = yA + dy;
    const row0 = j * nx;
    const row1 = (j + 1) * nx;
    for (let i = 0; i < nx - 1; i++) {
      const v0 = grid[row0 + i]!;
      const v1 = grid[row0 + i + 1]!;
      const v2 = grid[row1 + i + 1]!;
      const v3 = grid[row1 + i]!;
      if (
        !Number.isFinite(v0) ||
        !Number.isFinite(v1) ||
        !Number.isFinite(v2) ||
        !Number.isFinite(v3)
      ) {
        continue;
      }

      let idx = 0;
      if (v0 >= level) idx |= 1;
      if (v1 >= level) idx |= 2;
      if (v2 >= level) idx |= 4;
      if (v3 >= level) idx |= 8;
      if (idx === 0 || idx === 15) continue;

      const xA = x0 + i * dx;
      const xB = xA + dx;
      const e0: readonly [number, number] = [xA + interp(v0, v1) * dx, yA];
      const e1: readonly [number, number] = [xB, yA + interp(v1, v2) * dy];
      const e2: readonly [number, number] = [xA + interp(v3, v2) * dx, yB];
      const e3: readonly [number, number] = [xA, yA + interp(v0, v3) * dy];

      switch (idx) {
        case 1:
        case 14:
          segs.push({ a: e3, b: e0 });
          break;
        case 2:
        case 13:
          segs.push({ a: e0, b: e1 });
          break;
        case 3:
        case 12:
          segs.push({ a: e3, b: e1 });
          break;
        case 4:
        case 11:
          segs.push({ a: e1, b: e2 });
          break;
        case 5: {
          const avg = 0.25 * (v0 + v1 + v2 + v3);
          if (avg >= level) {
            segs.push({ a: e3, b: e2 }, { a: e0, b: e1 });
          } else {
            segs.push({ a: e3, b: e0 }, { a: e1, b: e2 });
          }
          break;
        }
        case 6:
        case 9:
          segs.push({ a: e0, b: e2 });
          break;
        case 7:
        case 8:
          segs.push({ a: e3, b: e2 });
          break;
        case 10: {
          const avg = 0.25 * (v0 + v1 + v2 + v3);
          if (avg >= level) {
            segs.push({ a: e3, b: e0 }, { a: e1, b: e2 });
          } else {
            segs.push({ a: e3, b: e2 }, { a: e0, b: e1 });
          }
          break;
        }
      }
    }
  }
  return segs;
}

/**
 * Extracts iso-frequency contours (IFCs) across one or more frequency levels (in GHz)
 * on a 2D dispersion grid.
 */
export function extractIsoFrequencyContours(
  grid: DispersionGrid2D,
  levels: readonly number[],
): IsoFrequencyContourLevel[] {
  return levels.map((levelGHz) => ({
    levelGHz,
    segments: marchingSquaresSegments(
      grid.freqGHz,
      grid.nKz,
      grid.nKy,
      levelGHz,
      grid.kzMinRadPerUm,
      grid.kzMaxRadPerUm,
      grid.kyMinRadPerUm,
      grid.kyMaxRadPerUm,
    ),
  }));
}

/** Bilinearly samples a 2D dispersion grid at arbitrary (kz, ky) in rad/um. */
function sampleGridBilinear(
  grid: DispersionGrid2D,
  kzRadPerUm: number,
  kyRadPerUm: number,
  usePssw = false,
): number {
  const data = usePssw ? grid.psswFreqGHz : grid.freqGHz;
  if (!data || grid.nKz < 2 || grid.nKy < 2) return Number.NaN;

  const u =
    ((kzRadPerUm - grid.kzMinRadPerUm) /
      Math.max(1e-12, grid.kzMaxRadPerUm - grid.kzMinRadPerUm)) *
    (grid.nKz - 1);
  const v =
    ((kyRadPerUm - grid.kyMinRadPerUm) /
      Math.max(1e-12, grid.kyMaxRadPerUm - grid.kyMinRadPerUm)) *
    (grid.nKy - 1);

  const uc = Math.max(0, Math.min(grid.nKz - 1, u));
  const vc = Math.max(0, Math.min(grid.nKy - 1, v));
  const i0 = Math.min(grid.nKz - 2, Math.floor(uc));
  const j0 = Math.min(grid.nKy - 2, Math.floor(vc));
  const tx = uc - i0;
  const ty = vc - j0;

  const f00 = data[j0 * grid.nKz + i0]!;
  const f10 = data[j0 * grid.nKz + i0 + 1]!;
  const f01 = data[(j0 + 1) * grid.nKz + i0]!;
  const f11 = data[(j0 + 1) * grid.nKz + i0 + 1]!;

  return (
    f00 * (1 - tx) * (1 - ty) +
    f10 * tx * (1 - ty) +
    f01 * (1 - tx) * ty +
    f11 * tx * ty
  );
}

function evalGridGradAndCurvature(
  grid: DispersionGrid2D,
  kz: number,
  ky: number,
): { dfDkz: number; dfDky: number; kappa: number } {
  if (grid.isAnalytic) {
    const g = evalDispersionGradAndVg(kz, ky, grid.params, grid.regime, 0);
    return {
      dfDkz: g.dfDkzGHzPerRadPerUm,
      dfDky: g.dfDkyGHzPerRadPerUm,
      kappa: g.kappaIfc,
    };
  }

  const dkz = (grid.kzMaxRadPerUm - grid.kzMinRadPerUm) / Math.max(1, grid.nKz - 1);
  const dky = (grid.kyMaxRadPerUm - grid.kyMinRadPerUm) / Math.max(1, grid.nKy - 1);
  const hz = Math.max(1e-4, dkz);
  const hy = Math.max(1e-4, dky);

  const f00 = sampleGridBilinear(grid, kz, ky);
  const fp0 = sampleGridBilinear(grid, kz + hz, ky);
  const fm0 = sampleGridBilinear(grid, kz - hz, ky);
  const f0p = sampleGridBilinear(grid, kz, ky + hy);
  const f0m = sampleGridBilinear(grid, kz, ky - hy);
  const fpp = sampleGridBilinear(grid, kz + hz, ky + hy);
  const fpm = sampleGridBilinear(grid, kz + hz, ky - hy);
  const fmp = sampleGridBilinear(grid, kz - hz, ky + hy);
  const fmm = sampleGridBilinear(grid, kz - hz, ky - hy);

  const fz = (fp0 - fm0) / (2 * hz);
  const fy = (f0p - f0m) / (2 * hy);
  const fzz = (fp0 - 2 * f00 + fm0) / (hz * hz);
  const fyy = (f0p - 2 * f00 + f0m) / (hy * hy);
  const fzy = (fpp - fpm - fmp + fmm) / (4 * hz * hy);
  const g2 = fz * fz + fy * fy;
  const kappa = g2 < 1e-12 ? 0 : (fzz * fy * fy - 2 * fzy * fz * fy + fyy * fz * fz) / Math.pow(g2, 1.5);
  return { dfDkz: fz, dfDky: fy, kappa };
}

/**
 * Automatically detects caustic beam inflection loci (kappa_IFC = 0) on the iso-frequency
 * contour at `f0GHz`, returning inflection coordinates, ray-cone angles (+/- theta_c),
 * focusing gain, and walk-off angle psi.
 */
export function detectCaustics(
  grid: DispersionGrid2D,
  f0GHz: number,
): CausticDetectionResult {
  const segs = marchingSquaresSegments(
    grid.freqGHz,
    grid.nKz,
    grid.nKy,
    f0GHz,
    grid.kzMinRadPerUm,
    grid.kzMaxRadPerUm,
    grid.kyMinRadPerUm,
    grid.kyMaxRadPerUm,
  );

  if (segs.length === 0) {
    return {
      f0GHz,
      inflections: [],
      causticConeAnglesDeg: null,
      meanConeHalfAngleDeg: null,
      maxFocusingGain: 1,
      isIsotropic: true,
    };
  }

  const rawCandidates: CausticInflectionPoint[] = [];
  const spanK = Math.max(
    1e-6,
    Math.min(
      grid.kzMaxRadPerUm - grid.kzMinRadPerUm,
      grid.kyMaxRadPerUm - grid.kyMinRadPerUm,
    ),
  );

  for (const seg of segs) {
    const [az, ay] = seg.a;
    const [bz, by] = seg.b;
    const ga = evalGridGradAndCurvature(grid, az, ay);
    const gb = evalGridGradAndCurvature(grid, bz, by);
    const ka = ga.kappa;
    const kb = gb.kappa;

    if (!Number.isFinite(ka) || !Number.isFinite(kb)) continue;
    // Detect strict sign crossing of IFC curvature kappa_IFC = 0
    if (ka * kb <= 0 && Math.abs(ka - kb) > 1e-4) {
      const t = Math.abs(kb - ka) > 1e-12 ? Math.max(0, Math.min(1, -ka / (kb - ka))) : 0.5;
      const kz = az + t * (bz - az);
      const ky = ay + t * (by - ay);
      // Exclude k=0 singular saddle origin where gradient direction is ill-defined
      if (Math.hypot(kz, ky) < spanK * 0.02) continue;

      const grad = evalGridGradAndCurvature(grid, kz, ky);
      const vgZ = 2 * Math.PI * grad.dfDkz;
      const vgY = 2 * Math.PI * grad.dfDky;
      const vgMag = Math.hypot(vgZ, vgY);
      if (vgMag < 0.02) continue;

      const rayAngleDeg = (Math.atan2(vgY, vgZ) * 180) / Math.PI;
      let halfAngle = Math.abs(rayAngleDeg);
      if (halfAngle > 90) halfAngle = 180 - halfAngle;

      const kMag = Math.hypot(kz, ky);
      const dot = (kz * vgZ + ky * vgY) / (kMag * vgMag);
      const cross = (kz * vgY - ky * vgZ) / (kMag * vgMag);
      const walkoffAngleDeg = (Math.atan2(cross, dot) * 180) / Math.PI;

      // Focusing gain scales inversely with sqrt(|d kappa / d s|) across the inflection
      const segLen = Math.max(1e-5, Math.hypot(bz - az, by - ay));
      const dKappaDs = Math.abs(kb - ka) / segLen;
      const focusingGain = Math.max(
        1.0,
        Math.min(50.0, 1.0 / Math.sqrt(Math.max(4e-4, dKappaDs * spanK * 0.04))),
      );

      rawCandidates.push({
        kzRadPerUm: kz,
        kyRadPerUm: ky,
        vgZKmPerS: vgZ,
        vgYKmPerS: vgY,
        vgMagKmPerS: vgMag,
        rayAngleDeg,
        causticConeHalfAngleDeg: halfAngle,
        walkoffAngleDeg,
        focusingGain,
      });
    }
  }

  // Deduplicate closely spaced inflection crossings
  const dedupRadius = spanK * 0.08;
  const inflections: CausticInflectionPoint[] = [];
  for (const candidate of rawCandidates) {
    const duplicate = inflections.some(
      (existing) =>
        Math.hypot(existing.kzRadPerUm - candidate.kzRadPerUm, existing.kyRadPerUm - candidate.kyRadPerUm) <
        dedupRadius,
    );
    if (!duplicate) {
      inflections.push(candidate);
    }
  }

  if (inflections.length === 0) {
    return {
      f0GHz,
      inflections: [],
      causticConeAnglesDeg: null,
      meanConeHalfAngleDeg: null,
      maxFocusingGain: 1,
      isIsotropic: true,
    };
  }

  let sumHalfAngle = 0;
  let maxGain = 1;
  for (const pt of inflections) {
    sumHalfAngle += pt.causticConeHalfAngleDeg;
    if (pt.focusingGain > maxGain) maxGain = pt.focusingGain;
  }
  const meanHalf = sumHalfAngle / inflections.length;

  return {
    f0GHz,
    inflections,
    causticConeAnglesDeg: [-meanHalf, meanHalf],
    meanConeHalfAngleDeg: meanHalf,
    maxFocusingGain: maxGain,
    isIsotropic: false,
  };
}

/**
 * Computes the frequency non-reciprocity map Delta f(k) = f(+k) - f(-k) across a 2D
 * dispersion grid and estimates the interfacial DMI constant D_int (in mJ/m^2) from
 * the linear slope d(Delta f)/dk_y at k_z = 0.
 */
export function computeNonReciprocityShift(
  grid: DispersionGrid2D,
): NonReciprocityShiftResult {
  const { nKz, nKy, kzAxisRadPerUm, kyAxisRadPerUm, freqGHz } = grid;
  const deltaFreqGHz = new Float64Array(nKz * nKy);

  const symmetricZ = Math.abs(grid.kzMinRadPerUm + grid.kzMaxRadPerUm) < 1e-6;
  const symmetricY = Math.abs(grid.kyMinRadPerUm + grid.kyMaxRadPerUm) < 1e-6;

  let maxAbsShiftGHz = 0;
  let maxShiftAtKzRadPerUm = 0;
  let maxShiftAtKyRadPerUm = 0;

  for (let j = 0; j < nKy; j++) {
    const ky = kyAxisRadPerUm[j]!;
    const oppJ = nKy - 1 - j;
    for (let i = 0; i < nKz; i++) {
      const kz = kzAxisRadPerUm[i]!;
      const idx = j * nKz + i;
      const fPos = freqGHz[idx]!;
      const fNeg =
        symmetricZ && symmetricY
          ? freqGHz[oppJ * nKz + (nKz - 1 - i)]!
          : grid.isAnalytic
            ? evalKalinikosSlavinFreqGHz(-kz, -ky, grid.params, 0, grid.regime)
            : sampleGridBilinear(grid, -kz, -ky);

      const diff = Number.isFinite(fPos) && Number.isFinite(fNeg) ? fPos - fNeg : 0;
      deltaFreqGHz[idx] = diff;
      const absDiff = Math.abs(diff);
      if (absDiff > maxAbsShiftGHz) {
        maxAbsShiftGHz = absDiff;
        maxShiftAtKzRadPerUm = kz;
        maxShiftAtKyRadPerUm = ky;
      }
    }
  }

  // Fit D_int from Delta f(0, k_y) = 4 * gamma_GHz_T * (D_int_Jm2 / M_s) * (k_y * 1e6)
  // => slope in GHz / (rad/um) = 4 * gamma_GHz_T * D_int_mJpm2 * 1e3 / M_s
  let sKy2 = 0;
  let sKyDf = 0;
  // Find column closest to kz = 0
  let iZero = 0;
  let minAbsKz = Number.POSITIVE_INFINITY;
  for (let i = 0; i < nKz; i++) {
    const a = Math.abs(kzAxisRadPerUm[i]!);
    if (a < minAbsKz) {
      minAbsKz = a;
      iZero = i;
    }
  }
  for (let j = 0; j < nKy; j++) {
    const ky = kyAxisRadPerUm[j]!;
    const df = deltaFreqGHz[j * nKz + iZero]!;
    sKy2 += ky * ky;
    sKyDf += ky * df;
  }

  const gammaGHzPerT = resolveGammaGHzPerT(grid.params.gamma);
  const estimatedDintMJpm2 =
    sKy2 > 1e-12 && grid.params.Ms > 0
      ? ((sKyDf / sKy2) * grid.params.Ms) / (4 * gammaGHzPerT * 1e3)
      : null;

  return {
    deltaFreqGHz,
    maxAbsShiftGHz,
    maxShiftAtKzRadPerUm,
    maxShiftAtKyRadPerUm,
    estimatedDintMJpm2,
  };
}

/**
 * Extracts a 1D dispersion cut f(k), directional group velocity |v_g(k)| (km/s), and
 * propagation decay length L_dec(k) (um) along DE, BV, arbitrary angle theta_k, or
 * Brillouin zone high-symmetry path Gamma -> X -> M -> Gamma.
 */
export function extractDispersionPath1D(
  grid: DispersionGrid2D,
  pathKind: DispersionPathKind,
  angleDeg = 45,
  sampleCount = 96,
): DispersionPath1DResult {
  const M = Math.max(5, Math.round(sampleCount));
  const kzSpan = Math.max(Math.abs(grid.kzMinRadPerUm), Math.abs(grid.kzMaxRadPerUm));
  const kySpan = Math.max(Math.abs(grid.kyMinRadPerUm), Math.abs(grid.kyMaxRadPerUm));
  const kSpan =
    pathKind === "bv"
      ? kzSpan
      : pathKind === "de"
        ? kySpan
        : Math.min(kzSpan, kySpan);

  const angleRad = (angleDeg * Math.PI) / 180;
  const cosAng = Math.cos(angleRad);
  const sinAng = Math.sin(angleRad);

  const k: number[] = new Array(M);
  const kzRadPerUm: number[] = new Array(M);
  const kyRadPerUm: number[] = new Array(M);
  const fGHz: number[] = new Array(M);
  const hasPssw = Boolean(grid.psswFreqGHz);
  const psswFGHz: number[] | null = hasPssw ? new Array(M) : null;
  const vgKmPerS: number[] = new Array(M);
  const lDecUm: number[] = new Array(M);

  const evalF = (kz: number, ky: number, subband = 0): number =>
    grid.isAnalytic
      ? evalKalinikosSlavinFreqGHz(kz, ky, grid.params, subband, grid.regime)
      : sampleGridBilinear(grid, kz, ky, subband > 0);

  const hStep = Math.max(0.05, kSpan * 0.015);
  const alphaEffFactor = grid.regime === "oop_fvmsw" ? 1.0 : 1.25;
  const alpha = Math.max(1e-5, grid.params.alpha);

  for (let i = 0; i < M; i++) {
    const u = i / (M - 1);
    let kz = 0;
    let ky = 0;
    let sCoord = 0;
    let dirZ = 0;
    let dirY = 0;

    if (pathKind === "de") {
      ky = -kSpan + 2 * kSpan * u;
      sCoord = ky;
      dirY = 1;
    } else if (pathKind === "bv") {
      kz = -kSpan + 2 * kSpan * u;
      sCoord = kz;
      dirZ = 1;
    } else if (pathKind === "angle") {
      const ks = -kSpan + 2 * kSpan * u;
      kz = ks * cosAng;
      ky = ks * sinAng;
      sCoord = ks;
      dirZ = cosAng;
      dirY = sinAng;
    } else {
      // Gamma(0,0) -> X(kSpan, 0) -> M(kSpan, kSpan) -> Gamma(0, 0)
      const seg = u * 3;
      const diagLen = Math.SQRT2 * kSpan;
      if (seg <= 1) {
        kz = seg * kSpan;
        ky = 0;
        sCoord = seg * kSpan;
        dirZ = 1;
      } else if (seg <= 2) {
        const t = seg - 1;
        kz = kSpan;
        ky = t * kSpan;
        sCoord = kSpan + t * kSpan;
        dirY = 1;
      } else {
        const t = seg - 2;
        kz = (1 - t) * kSpan;
        ky = (1 - t) * kSpan;
        sCoord = 2 * kSpan + t * diagLen;
        dirZ = -Math.SQRT1_2;
        dirY = -Math.SQRT1_2;
      }
    }

    const f0 = evalF(kz, ky, 0);
    const f1 = hasPssw ? evalF(kz, ky, 1) : Number.NaN;

    // Directional derivative along the path tangent using one-sided step near k=0 cusp
    const kMag = Math.hypot(kz, ky);
    const dkz = dirZ * hStep;
    const dky = dirY * hStep;
    let dfDs: number;
    if (kMag < hStep * 1.5) {
      // Step outward from origin along the same half-ray so DE |k| cusp stays smooth
      const outwardSign =
        kz * dirZ + ky * dirY < -1e-12 ? -1 : 1;
      dfDs = Math.abs(evalF(kz + outwardSign * dkz, ky + outwardSign * dky, 0) - f0) / hStep;
    } else {
      dfDs = Math.abs(evalF(kz + dkz, ky + dky, 0) - evalF(kz - dkz, ky - dky, 0)) / (2 * hStep);
    }

    const vg = 2 * Math.PI * dfDs; // km/s
    const tauNs = 1 / Math.max(1e-4, 2 * Math.PI * alpha * alphaEffFactor * Math.max(0.05, f0));
    const lDec = vg * tauNs; // km/s * ns = um

    k[i] = sCoord;
    kzRadPerUm[i] = kz;
    kyRadPerUm[i] = ky;
    fGHz[i] = f0;
    if (psswFGHz) psswFGHz[i] = f1;
    vgKmPerS[i] = vg;
    lDecUm[i] = lDec;
  }

  const highSymmetryLabels: DispersionPathHighSymmetryMark[] =
    pathKind === "bz"
      ? [
          { index: 0, k: k[0]!, label: "Γ" },
          { index: Math.round((M - 1) / 3), k: k[Math.round((M - 1) / 3)]!, label: "X" },
          { index: Math.round(((M - 1) * 2) / 3), k: k[Math.round(((M - 1) * 2) / 3)]!, label: "M" },
          { index: M - 1, k: k[M - 1]!, label: "Γ" },
        ]
      : [{ index: Math.round((M - 1) / 2), k: 0, label: "Γ" }];

  return {
    pathKind,
    angleDeg: pathKind === "de" ? 90 : pathKind === "bv" ? 0 : angleDeg,
    k,
    kzRadPerUm,
    kyRadPerUm,
    fGHz,
    psswFGHz,
    vgKmPerS,
    lDecUm,
    highSymmetryLabels,
  };
}

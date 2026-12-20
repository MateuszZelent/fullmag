/**
 * Pure TypeScript magnonics dipole-exchange dispersion, iso-frequency contour (IFC),
 * magnon-optics group velocity, caustic detection, DMI non-reciprocity, and 1D path engine.
 *
 * Supports 6 canonical peer-reviewed analytical spin-wave (FS) dispersion models:
 *   1. `ks_diagonal`   — Kalinikos & Slavin (1986) Diagonal Dipole–Exchange with arbitrary
 *                        Smit–Beljers magnetization tilt, PMA/in-plane anisotropy, Rado–Weertman
 *                        surface pinning (unpinned / partial / pinned), and interfacial + bulk DMI.
 *   2. `ks_matrix`     — Kalinikos & Slavin (1986) Multi-Mode Hybridization Matrix (exact N-mode
 *                        Cholesky–Jacobi symplectic diagonalization with off-diagonal P_nn' & Q_nn'
 *                        producing genuine DE–PSSW avoided crossings).
 *   3. `damon_eshbach` — Damon & Eshbach (1961) Pure Magnetostatic (A_ex = 0) MSSW/BVMSW/FVMSW
 *                        exact boundary-value dispersion with critical angle sin^2(phi_c).
 *   4. `herring_kittel`— Herring & Kittel (1951) Bulk 3D Dipole–Exchange infinite-medium limit.
 *   5. `exchange_only` — Quadratic Exchange-Only Kittel dispersion f_0 + D_ex (k^2 + kappa_n^2).
 *   6. `saf_bilayer`   — Gallardo et al. (2019) / Grünberg (1985) Synthetic Antiferromagnet (SAF)
 *                        & Coupled Bilayer 4x4 symplectic solver (bilinear J_1, biquadratic J_2,
 *                        equilibrium canting, acoustic & optical branches, giant dipolar nonreciprocity).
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

export type DispersionModelId =
  | "ks_diagonal"
  | "ks_matrix"
  | "damon_eshbach"
  | "herring_kittel"
  | "exchange_only"
  | "saf_bilayer";

export type SurfacePinningMode = "unpinned" | "partial" | "pinned";
export type SafBranchSelection = "acoustic" | "optical";

export interface SafBilayerParams {
  /** Layer 2 saturation magnetization M_s2 in A/m. */
  Ms2: number;
  /** Layer 2 exchange stiffness A_ex2 in J/m. */
  Aex2: number;
  /** Layer 2 thickness d_2 in nm. */
  d2_nm: number;
  /** Non-magnetic spacer thickness t_s in nm. */
  ts_nm: number;
  /** Bilinear interlayer exchange coupling J_1 in mJ/m^2 (< 0 antiferromagnetic SAF, > 0 FM). */
  J1_mJpm2: number;
  /** Biquadratic interlayer exchange coupling J_2 in mJ/m^2. */
  J2_mJpm2: number;
  /** Layer 2 in-plane uniaxial anisotropy field mu_0 * H_k2 in mT. */
  Hk2_mT: number;
  /** Displayed SAF branch ("acoustic" lower or "optical" upper). */
  branch: SafBranchSelection;
}

export const DEFAULT_SAF_PARAMS: Readonly<SafBilayerParams> = Object.freeze({
  Ms2: 1200e3,
  Aex2: 15e-12,
  d2_nm: 15,
  ts_nm: 1.0,
  J1_mJpm2: -1.5,
  J2_mJpm2: 0.0,
  Hk2_mT: 5.0,
  branch: "acoustic",
});

export interface DispersionModelMetadata {
  readonly id: DispersionModelId;
  readonly name: string;
  readonly shortName: string;
  readonly citation: string;
  readonly year: number;
  readonly equationSummary: string;
  readonly validityRegime: string;
  readonly supportsPinning: boolean;
  readonly supportsMultiMode: boolean;
  readonly supportsDmi: boolean;
  readonly supportsSaf: boolean;
  readonly supportsObliqueTilt: boolean;
}

export const DISPERSION_MODEL_CATALOG: readonly DispersionModelMetadata[] = Object.freeze([
  {
    id: "ks_diagonal",
    name: "Kalinikos–Slavin (1986) Dipole–Exchange",
    shortName: "Kalinikos–Slavin",
    citation: "Kalinikos & Slavin, J. Phys. C 19, 7013 (1986); Moon et al., PRB 88, 184404 (2013)",
    year: 1986,
    equationSummary: "f_n = √(F_ξξ F_ηη − F_ξη²) + Δf_DMI(k_y, k_z)",
    validityRegime: "Thin films (d ≲ 100 nm) or well-separated PSSW subbands; arbitrary field tilt θ_H, PMA K_u, Rado–Weertman pinning, Néel/Bloch DMI.",
    supportsPinning: true,
    supportsMultiMode: false,
    supportsDmi: true,
    supportsSaf: false,
    supportsObliqueTilt: true,
  },
  {
    id: "ks_matrix",
    name: "Kalinikos–Slavin (1986) Multi-Mode Hybridization",
    shortName: "KS Matrix (N-mode)",
    citation: "Kalinikos & Slavin, J. Phys. C 19, 7013 (1986) Eqs. (16–30)",
    year: 1986,
    equationSummary: "det[ω I − J₂ H_2N(P_nn′, Q_nn′)] = 0",
    validityRegime: "Thick/intermediate films (d ≥ 40 nm) where DE/BV modes hybridize with PSSW (n ≥ 1), opening dipole–exchange avoided crossings.",
    supportsPinning: false,
    supportsMultiMode: true,
    supportsDmi: true,
    supportsSaf: false,
    supportsObliqueTilt: true,
  },
  {
    id: "damon_eshbach",
    name: "Damon–Eshbach (1961) Pure Magnetostatic",
    shortName: "Damon–Eshbach",
    citation: "Damon & Eshbach, J. Phys. Chem. Solids 19, 308 (1961)",
    year: 1961,
    equationSummary: "MSSW (|sin φ| > sin φ_c), BVMSW & FVMSW (A_ex = 0)",
    validityRegime: "Long-wavelength magnetostatic limit (k ≪ 1/λ_ex, thick YIG/Py slabs); exact surface/volume transition at sin²φ_c = Ω₀/(Ω₀+ω_M).",
    supportsPinning: false,
    supportsMultiMode: false,
    supportsDmi: false,
    supportsSaf: false,
    supportsObliqueTilt: false,
  },
  {
    id: "herring_kittel",
    name: "Herring–Kittel (1951) Bulk 3D Dipole–Exchange",
    shortName: "Herring–Kittel Bulk",
    citation: "Herring & Kittel, Phys. Rev. 81, 869 (1951)",
    year: 1951,
    equationSummary: "f = √(Ω(k)[Ω(k) + ω_M sin²θ_k]) + Δf_DMI",
    validityRegime: "Unconfined bulk ferromagnets or thick films (kd ≫ 1); no thickness quantization or surface localization.",
    supportsPinning: false,
    supportsMultiMode: false,
    supportsDmi: true,
    supportsSaf: false,
    supportsObliqueTilt: true,
  },
  {
    id: "exchange_only",
    name: "Exchange-Only Quadratic Kittel",
    shortName: "Exchange Quadratic",
    citation: "Kittel, Phys. Rev. 110, 1295 (1958)",
    year: 1958,
    equationSummary: "f(k) = f₀ + (γ/2π)(2A_ex/M_s)(k² + κ_n²) + Δf_DMI",
    validityRegime: "Short-wavelength / sub-100 nm exchange-dominated magnons (k ≫ 1/λ_ex) where dipolar anisotropy is negligible.",
    supportsPinning: true,
    supportsMultiMode: false,
    supportsDmi: true,
    supportsSaf: false,
    supportsObliqueTilt: true,
  },
  {
    id: "saf_bilayer",
    name: "Gallardo (2019) SAF / Coupled Bilayer",
    shortName: "SAF Bilayer",
    citation: "Gallardo et al., Phys. Rev. Applied 12, 034012 (2019); Grünberg (1985)",
    year: 2019,
    equationSummary: "4×4 symplectic H(J₁, J₂, t_s, P₁, P₂, G₁₂) → f_ac, f_op",
    validityRegime: "Exchange & dipolar coupled bilayers / synthetic antiferromagnets (CoFeB/Ru/CoFeB): acoustic/optical branches & giant dipolar nonreciprocity f(+k) ≠ f(−k).",
    supportsPinning: false,
    supportsMultiMode: false,
    supportsDmi: true,
    supportsSaf: true,
    supportsObliqueTilt: false,
  },
]);

export function getDispersionModelMetadata(model?: DispersionModelId): DispersionModelMetadata {
  const id = model ?? "ks_diagonal";
  return DISPERSION_MODEL_CATALOG.find((m) => m.id === id) ?? DISPERSION_MODEL_CATALOG[0]!;
}

export interface MagnonicsMaterialParams {
  /** Selected analytical spin-wave dispersion model (default: "ks_diagonal"). */
  model?: DispersionModelId;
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
  /** External field polar angle from film plane in degrees (0 = in-plane, 90 = out-of-plane). */
  theta_H_deg?: number;
  /** Film thickness d in nm (layer 1 thickness for SAF bilayer). */
  d_nm: number;
  /** Interfacial (Néel) DMI constant D_int in mJ/m^2. */
  D_int_mJpm2: number;
  /** Bulk (Bloch) DMI constant D_bulk in mJ/m^2 (shifts dispersion along k_z || M_0). */
  D_bulk_mJpm2?: number;
  /** In-plane uniaxial anisotropy field mu_0 * H_k|| along z in mT. */
  Hk_inplane_mT?: number;
  /** Perpendicular uniaxial anisotropy constant K_u in kJ/m^3 (reduces M_eff = M_s - 2 K_u/(mu_0 M_s)). */
  Ku_perp_kJpm3?: number;
  /** Surface spin pinning boundary condition (Rado–Weertman). */
  pinningMode?: SurfacePinningMode;
  /** Surface anisotropy K_s in mJ/m^2 for partial Rado–Weertman pinning (d_pin = K_s / A_ex). */
  Ks_surf_mJpm2?: number;
  /** Primary perpendicular standing spin-wave subband index n (0, 1, 2, ...). */
  subbandIndex?: number;
  /** Number of coupled PSSW basis modes N (2..6) for `ks_matrix` hybridization model. */
  matrixModeCount?: number;
  /** Gilbert damping parameter alpha. */
  alpha: number;
  /** Optional explicit internal field for OOP FVMSW in mT. */
  Hint_oop_mT?: number;
  /**
   * Optional FDM finite-difference lattice spacing Delta_x in nm for discrete 6-point exchange
   * dispersion k_ex^2 = (2/dx)^2 [sin^2(k_z dx/2) + sin^2(k_y dx/2)]. Omit or <= 0 for continuum k^2.
   */
  fdmCellSizeNm?: number;
  /** Optional default dispersion regime when caller omits explicit regime argument. */
  regime?: DispersionRegime;
  /** Coupled bilayer / Synthetic Antiferromagnet parameters (used when model === "saf_bilayer"). */
  saf?: Partial<SafBilayerParams>;
}

export const DEFAULT_PERMALLOY_PARAMS: Readonly<MagnonicsMaterialParams> = Object.freeze({
  model: "ks_diagonal",
  Ms: 800e3,
  Aex: 13e-12,
  gamma: DEFAULT_GAMMA_GHZ_PER_T,
  H0_mT: 220,
  theta_H_deg: 0,
  d_nm: 50,
  D_int_mJpm2: 0.0,
  D_bulk_mJpm2: 0.0,
  Hk_inplane_mT: 0.0,
  Ku_perp_kJpm3: 0.0,
  pinningMode: "unpinned",
  Ks_surf_mJpm2: 0.0,
  subbandIndex: 0,
  matrixModeCount: 4,
  alpha: 0.008,
  saf: DEFAULT_SAF_PARAMS,
});

export interface SmitBeljersEquilibrium {
  /** Equilibrium magnetization angle from film plane in radians [0, pi/2]. */
  readonly thetaMRad: number;
  /** Equilibrium magnetization angle from film plane in degrees [0, 90]. */
  readonly thetaMDeg: number;
  /** Effective demagnetization field mu_0 * M_eff = mu_0 * M_s - 2 K_u / M_s in Tesla. */
  readonly mu0Meff_T: number;
  /** Static internal restoring field along M_0 in Tesla (clamped >= 0; equals max(0, hPhi_T)). */
  readonly Hint_T: number;
  /** Exact polar tangent Hessian curvature h_theta = B_0 cos(theta_H - theta_M) + (mu_0 M_eff + B_k) cos(2 theta_M) in Tesla. */
  readonly hTheta_T: number;
  /** Exact azimuthal tangent Hessian curvature h_phi = B_0 cos(theta_H - theta_M) + B_k cos^2(theta_M) - mu_0 M_eff sin^2(theta_M) in Tesla. */
  readonly hPhi_T: number;
  /** True when both tangent Hessian curvatures are non-negative (stable local energy minimum). */
  readonly isStable: boolean;
  /** True when magnetization is aligned with the applied field axis (or saturated OOP). */
  readonly isSaturated: boolean;
}

export interface SafEquilibriumState {
  readonly phi1Rad: number;
  readonly phi2Rad: number;
  readonly phi1Deg: number;
  readonly phi2Deg: number;
  readonly stateLabel: "antiparallel" | "canted" | "parallel";
  /** Local parallel-state instability / saturation threshold derived from E_J''(0) = J_1 + 2 J_2 (in mT). */
  readonly Hsat_mT: number;
}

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
  /** Also compute secondary subband (n+1 PSSW or optical/acoustic twin) grid alongside primary. */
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
  /** Optional secondary subband (PSSW n=1, hybridized branch, or SAF twin) grid in row-major order. */
  psswFreqGHz?: Float64Array;
  fMinGHz: number;
  fMaxGHz: number;
  /** True when generated from analytic dispersion params; false for imported numeric grids. */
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
  /** Directional group velocity magnitude |v_g| along the path tangent in km/s (one-sided near k=0). */
  vgKmPerS: number[];
  /** Signed directional group velocity v_g = 2*pi * df/ds along the path in km/s (negative for BV!). */
  vgSignedKmPerS: number[];
  /** Mode-dependent LLG ellipticity factor epsilon(k) >= 1 (NaN on simulated grids without modal eigenvector/Im(f)). */
  ellipticity: number[];
  /** Magnon propagation decay length L_dec = |v_g| * tau in um (NaN when modal ellipticity is unavailable). */
  lDecUm: number[];
  /** True when ellipticity and decay length are derived from the active branch's own model/eigenvector. */
  hasExactEllipticity: boolean;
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

// ============================================================================
// Smit–Beljers Static Equilibrium & Rado–Weertman Surface Pinning Solvers
// ============================================================================

/**
 * Solves exact Smit–Beljers static magnetization equilibrium angle `theta_M` (from film plane,
 * in [0, pi/2]) for a thin film under external field `H0_mT` at polar angle `theta_H_deg`,
 * perpendicular uniaxial anisotropy `Ku_perp_kJpm3`, and in-plane uniaxial anisotropy `Hk_inplane_mT`.
 *
 * Energy per unit volume divided by (mu_0 M_s):
 *   e(theta_M) = -H_0 cos(theta_H - theta_M) + 0.5 * M_eff * sin^2(theta_M) - 0.5 * H_k|| * cos^2(theta_M)
 */
export function solveSmitBeljersEquilibrium(
  H0_mT: number,
  theta_H_deg: number,
  Ms: number,
  Ku_perp_kJpm3 = 0,
  Hk_inplane_mT = 0,
): SmitBeljersEquilibrium {
  const safeMs = Math.max(1e-3, Ms);
  const H0_T = Math.max(0, H0_mT) * 1e-3;
  const HkPar_T = (Hk_inplane_mT || 0) * 1e-3;
  const Ku_Jm3 = (Ku_perp_kJpm3 || 0) * 1e3;
  // mu_0 * M_eff = mu_0 * M_s - 2 K_u / M_s  (T)
  const mu0Meff_T = MU0 * safeMs - (2 * Ku_Jm3) / safeMs;
  // Effective out-of-plane demag barrier including in-plane easy axis along z:
  const B_eff = mu0Meff_T + HkPar_T;

  const clampedDeg = Math.max(0, Math.min(90, Number.isFinite(theta_H_deg) ? theta_H_deg : 0));
  const thetaH = (clampedDeg * Math.PI) / 180;

  let thetaM: number;
  let isSaturated = true;

  if (clampedDeg <= 1e-6) {
    // Pure in-plane field
    if (B_eff >= 0 || H0_T >= -B_eff) {
      thetaM = 0;
      isSaturated = true;
    } else {
      // PMA film in sub-saturating in-plane field: cos(theta_M) = H0 / |B_eff|
      thetaM = Math.acos(Math.max(0, Math.min(1, H0_T / Math.max(1e-12, -B_eff))));
      isSaturated = false;
    }
  } else if (clampedDeg >= 90 - 1e-6) {
    // Pure out-of-plane field
    if (B_eff <= 0 || H0_T >= B_eff) {
      thetaM = Math.PI * 0.5;
      isSaturated = true;
    } else {
      // Easy-plane film below OOP saturation: sin(theta_M) = H0 / B_eff
      thetaM = Math.asin(Math.max(0, Math.min(1, H0_T / Math.max(1e-12, B_eff))));
      isSaturated = false;
    }
  } else {
    // Arbitrary oblique angle: find global energy minimum on [0, pi/2] via coarse scan + Newton
    const energy = (tm: number) =>
      -H0_T * Math.cos(thetaH - tm) + 0.5 * B_eff * Math.sin(tm) * Math.sin(tm);
    let bestTm = thetaH;
    let bestE = energy(bestTm);
    for (let k = 0; k <= 36; k++) {
      const cand = (k / 36) * (Math.PI * 0.5);
      const e = energy(cand);
      if (e < bestE) {
        bestE = e;
        bestTm = cand;
      }
    }
    thetaM = bestTm;
    for (let iter = 0; iter < 16; iter++) {
      const g = -H0_T * Math.sin(thetaH - thetaM) + 0.5 * B_eff * Math.sin(2 * thetaM);
      const h = H0_T * Math.cos(thetaH - thetaM) + B_eff * Math.cos(2 * thetaM);
      if (Math.abs(g) < 1e-13) break;
      const step = h > 1e-9 ? g / h : Math.sign(g) * 0.05;
      thetaM = Math.max(0, Math.min(Math.PI * 0.5, thetaM - Math.max(-0.2, Math.min(0.2, step))));
    }
    isSaturated = Math.abs(thetaM - thetaH) < 0.087; // within ~5 deg
  }

  const cosM = Math.cos(thetaM);
  const sinM = Math.sin(thetaM);
  const cos2Theta = Math.cos(2 * thetaM);
  // Exact tangent-frame Hessian curvatures of e(m) = -B_0 . m + 0.5*mu0Meff*m_x^2 - 0.5*HkPar*m_z^2
  // (Baselgia et al., PRB 38, 2237 (1988)):
  //   h_theta = B_0 cos(theta_H - theta_M) + (mu_0 M_eff + B_k) cos(2 theta_M)
  //   h_phi   = B_0 cos(theta_H - theta_M) + B_k cos^2(theta_M) - mu_0 M_eff sin^2(theta_M)
  const hTheta_T = H0_T * Math.cos(thetaH - thetaM) + B_eff * cos2Theta;
  const hPhi_T =
    H0_T * Math.cos(thetaH - thetaM) + HkPar_T * cosM * cosM - mu0Meff_T * sinM * sinM;
  const Hint_T = Math.max(0, hPhi_T);
  const isStable = hTheta_T >= -1e-9 && hPhi_T >= -1e-9;

  return {
    thetaMRad: thetaM,
    thetaMDeg: (thetaM * 180) / Math.PI,
    mu0Meff_T,
    Hint_T,
    hTheta_T,
    hPhi_T,
    isStable,
    isSaturated,
  };
}

function stablePhi1(z: number): number {
  if (Math.abs(z) < 1e-5) {
    return 1 - 0.5 * z + (z * z) / 6 - (z * z * z) / 24;
  }
  return (1 - Math.exp(-z)) / z;
}

function stableJTri(cd: number): number {
  if (Math.abs(cd) < 1e-4) {
    return 0.5 - cd / 6 + (cd * cd) / 24 - (cd * cd * cd) / 120;
  }
  return (1 - stablePhi1(cd)) / cd;
}

/**
 * Solves perpendicular quantization wavenumber `kappa_n` (in m^-1), signed exchange contribution
 * `kappaSq_m2` (`+kappa^2` for bulk standing modes, `-kappa^2` for hyperbolic surface-localized
 * modes when `K_s < 0`), and exact Kalinikos–Slavin diagonal dipolar form factor `P_nn(kd)`
 * for unpinned, totally pinned, or symmetric partial Rado–Weertman surface pinning (`d_pin = K_s / A_ex`).
 */
export function evalRadoWeertmanModeAndPnn(
  k_m: number,
  d_m: number,
  n: number,
  pinningMode: SurfacePinningMode = "unpinned",
  Ks_surf_mJpm2 = 0,
  Aex = 13e-12,
): {
  readonly kappa_m: number;
  readonly kappaSq_m2: number;
  readonly Pnn: number;
  readonly isSurfaceLocalized: boolean;
} {
  const mode = Math.max(0, Math.round(n));
  const kd = k_m * d_m;

  // Unpinned limit: Phi_n(x) = sqrt((2 - delta_n0)/d) cos(n*pi*x/d)
  if (pinningMode === "unpinned" || (pinningMode === "partial" && Math.abs(Ks_surf_mJpm2) < 1e-6)) {
    const kappa = (mode * Math.PI) / d_m;
    let Pnn: number;
    if (mode === 0) {
      Pnn = kd < 1e-5 ? 0.5 * kd : 1 - (1 - Math.exp(-kd)) / kd;
    } else {
      const k2 = k_m * k_m;
      const kTot2 = k2 + kappa * kappa;
      const frac = k2 / Math.max(1e-30, kTot2);
      const sign = mode % 2 === 0 ? 1 : -1;
      const surf = kd < 1e-5 ? 0 : ((2 * frac) / kd) * (1 - sign * Math.exp(-kd));
      Pnn = Math.max(0, Math.min(1, frac * (1 - surf)));
    }
    return { kappa_m: kappa, kappaSq_m2: kappa * kappa, Pnn, isSurfaceLocalized: false };
  }

  // Totally pinned limit: Phi_n(x) = sqrt(2/d) sin((n+1)*pi*x/d)
  if (pinningMode === "pinned") {
    const m = mode + 1;
    const kappa = (m * Math.PI) / d_m;
    const k2 = k_m * k_m;
    const kTot2 = k2 + kappa * kappa;
    const sign = m % 2 === 0 ? 1 : -1;
    const term1 = k2 / Math.max(1e-30, kTot2);
    const term2 =
      kd < 1e-9
        ? 0
        : ((2 * k_m * kappa * kappa) / (d_m * kTot2 * kTot2)) * (1 - sign * Math.exp(-kd));
    return {
      kappa_m: kappa,
      kappaSq_m2: kappa * kappa,
      Pnn: Math.max(0, Math.min(1, term1 + term2)),
      isSurfaceLocalized: false,
    };
  }

  // Symmetric partial Rado–Weertman pinning: +/- dPhi/dx + d_pin * Phi = 0 at x = +/- d/2
  // Supports both positive Ks (bulk trigonometric pinning) and negative Ks (surface-localized hyperbolic modes).
  const dPin = (Ks_surf_mJpm2 * 1e-3) / Math.max(1e-15, Aex);
  const xi = 0.5 * dPin * d_m;
  const isEven = mode % 2 === 0;
  const isHyperbolic = (mode === 0 && xi < 0) || (mode === 1 && xi < -1);

  if (isHyperbolic) {
    // Even (n=0, xi<0): v * tanh(v) = -xi; Odd (n=1, xi<-1): v * coth(v) = -xi
    let lo = 1e-9;
    let hi = Math.max(20, Math.abs(xi) + 5);
    for (let iter = 0; iter < 64; iter++) {
      const mid = 0.5 * (lo + hi);
      const th = Math.tanh(mid);
      const val = isEven ? mid * th + xi : mid / Math.max(1e-15, th) + xi;
      if (val < 0) lo = mid;
      else hi = mid;
    }
    const v = 0.5 * (lo + hi);
    const kappa = (2 * v) / d_m;

    let Pnn: number;
    if (kd < 1e-7) {
      // Exact k -> 0 asymptotic: P_nn = (k/2) * (int Phi_n dx)^2
      const e2v = Math.exp(-2 * v);
      const e4v = e2v * e2v;
      const s = isEven ? 1 : -1;
      const N2 = Math.max(1e-30, 0.25 * ((1 - e4v) / kappa + 2 * s * d_m * e2v));
      const intF = isEven ? (1 - e2v) / kappa : 0;
      Pnn = Math.max(0, Math.min(1, 0.5 * k_m * ((intF * intF) / N2)));
    } else {
      // Overflow-free exact analytical integral of f(x) = 0.5*(e^{kap*(x-d/2)} + s*e^{-kap*(x+d/2)})
      const s = isEven ? 1 : -1;
      const e2v = Math.exp(-2 * v);
      const e4v = e2v * e2v;
      const N2 = Math.max(1e-30, 0.25 * ((1 - e4v) / kappa + 2 * s * d_m * e2v));
      let iSame: number;
      if (Math.abs(k_m - kappa) * d_m > 1e-4) {
        iSame =
          (k_m * d_m * (stablePhi1(2 * kappa * d_m) - stablePhi1((kappa + k_m) * d_m))) /
          (k_m - kappa);
      } else {
        const z = 2 * kappa * d_m;
        const ez = Math.exp(-z);
        const j1 = (d_m * d_m * (1 - (1 + z) * ez)) / Math.max(1e-30, z * z);
        const j2 = (d_m * d_m * d_m * (2 - (2 + 2 * z + z * z) * ez)) / Math.max(1e-30, z * z * z);
        iSame = k_m * (j1 - 0.5 * (k_m - kappa) * j2);
      }
      const iOpp =
        0.5 *
        k_m *
        d_m *
        d_m *
        Math.exp(-kappa * d_m) *
        (stableJTri((k_m + kappa) * d_m) + stableJTri((k_m - kappa) * d_m));
      Pnn = Math.max(0, Math.min(1, (0.25 * (2 * iSame + 2 * s * iOpp)) / N2));
    }

    return {
      kappa_m: kappa,
      kappaSq_m2: -kappa * kappa,
      Pnn,
      isSurfaceLocalized: true,
    };
  }

  // Trigonometric partial pinning branch:
  // For xi >= 0: u in (n*pi/2, (n+1)*pi/2); for xi < 0 (n >= 1): u shifted down into ((n-1)*pi/2, n*pi/2).
  let lo = (xi >= 0 ? mode : mode - 1) * Math.PI * 0.5 + 1e-9;
  let hi = (xi >= 0 ? mode + 1 : mode) * Math.PI * 0.5 - 1e-9;
  const fRoot = (uVal: number) => (isEven ? uVal * Math.tan(uVal) - xi : -uVal / Math.tan(uVal) - xi);
  for (let iter = 0; iter < 54; iter++) {
    const mid = 0.5 * (lo + hi);
    if (fRoot(mid) < 0) lo = mid;
    else hi = mid;
  }
  const u = 0.5 * (lo + hi);
  const kappa = (2 * u) / d_m;

  // Exact analytical P_nn for normalized Phi_n(x) on [-d/2, d/2]:
  // Even: A_n cos(kappa x), A_n^2 = 2 / (d * (1 + sinc(2u)))
  // Odd:  A_n sin(kappa x), A_n^2 = 2 / (d * (1 - sinc(2u)))
  const sinc2u = Math.abs(2 * u) < 1e-7 ? 1 : Math.sin(2 * u) / (2 * u);
  const normDen = Math.max(1e-12, 1 + (isEven ? sinc2u : -sinc2u));
  const k2 = k_m * k_m;
  const kTot2 = Math.max(1e-30, k2 + kappa * kappa);
  const frac = k2 / kTot2;

  let Pnn: number;
  if (kd < 1e-7) {
    // Exact k -> 0 asymptotic: P_nn = (k/2) * (int Phi_n dx)^2
    const meanSq = isEven
      ? (2 * d_m * Math.sin(u) * Math.sin(u)) / Math.max(1e-12, u * u * normDen)
      : 0;
    Pnn = 0.5 * k_m * meanSq;
  } else {
    const cosU = Math.cos(u);
    const sinU = Math.sin(u);
    const expM = Math.exp(-kd);
    // Exact analytical reduction for BOTH parities on [-d/2, d/2]:
    // Even (cos): cProj = k cos u - kap sin u, bProj = (k cos u + kap sin u) - cProj * e^{-kd}
    // Odd  (sin): cProj = k sin u + kap cos u, bProj = (k sin u - kap cos u) + cProj * e^{-kd}
    // P_nn = k^2/kTot^2 - (2/(d * normDen)) * (k / kTot^4) * cProj * bProj
    const cProj = isEven ? k_m * cosU - kappa * sinU : k_m * sinU + kappa * cosU;
    const bProj = isEven
      ? k_m * cosU + kappa * sinU - cProj * expM
      : k_m * sinU - kappa * cosU + cProj * expM;
    const corr = (2 * k_m * cProj * bProj) / (d_m * normDen * kTot2 * kTot2);
    Pnn = Math.max(0, Math.min(1, frac - corr));
  }

  return { kappa_m: kappa, kappaSq_m2: kappa * kappa, Pnn, isSurfaceLocalized: false };
}

// ============================================================================
// Linear Algebra Primitives (Real & Hermitian Cholesky + Jacobi Eigenpairs)
// Used by Kalinikos–Slavin Multi-Mode Matrix (2N x 2N) & Gallardo SAF Bilayer (4x4)
// ============================================================================

interface SymplecticEigenpair {
  readonly freqGHz: number;
  readonly ellipticity: number;
}

function choleskyLower(M: readonly Float64Array[]): Float64Array[] | null {
  const n = M.length;
  const L: Float64Array[] = Array.from({ length: n }, () => new Float64Array(n));
  for (let i = 0; i < n; i++) {
    const rowI = M[i]!;
    const lI = L[i]!;
    for (let j = 0; j <= i; j++) {
      let s = rowI[j]!;
      const lJ = L[j]!;
      for (let k = 0; k < j; k++) {
        s -= lI[k]! * lJ[k]!;
      }
      if (i === j) {
        if (!Number.isFinite(s) || s <= 1e-12) return null;
        lI[j] = Math.sqrt(s);
      } else {
        lI[j] = s / lJ[j]!;
      }
    }
  }
  return L;
}

function choleskyLowerHermitian(
  HR: readonly Float64Array[],
  HI: readonly Float64Array[],
): { readonly LR: Float64Array[]; readonly LI: Float64Array[] } | null {
  const n = HR.length;
  const LR: Float64Array[] = Array.from({ length: n }, () => new Float64Array(n));
  const LI: Float64Array[] = Array.from({ length: n }, () => new Float64Array(n));
  for (let i = 0; i < n; i++) {
    for (let j = 0; j <= i; j++) {
      let sR = HR[i]![j]!;
      let sI = HI[i]![j]!;
      for (let k = 0; k < j; k++) {
        // Subtract L[i,k] * conj(L[j,k])
        const likR = LR[i]![k]!;
        const likI = LI[i]![k]!;
        const ljkR = LR[j]![k]!;
        const ljkI = LI[j]![k]!;
        sR -= likR * ljkR + likI * ljkI;
        sI -= likI * ljkR - likR * ljkI;
      }
      if (i === j) {
        if (!Number.isFinite(sR) || sR <= 1e-12) return null;
        LR[i]![j] = Math.sqrt(sR);
        LI[i]![j] = 0;
      } else {
        const diag = LR[j]![j]!;
        LR[i]![j] = sR / diag;
        LI[i]![j] = sI / diag;
      }
    }
  }
  return { LR, LI };
}

function jacobiSymmetricEigenpairs(A: readonly Float64Array[]): {
  readonly values: number[];
  readonly vectors: Float64Array[];
} {
  const n = A.length;
  const M: Float64Array[] = A.map((r) => Float64Array.from(r));
  // V[row][col] stores eigenvector `col` as column `col`
  const V: Float64Array[] = Array.from({ length: n }, (_, i) => {
    const row = new Float64Array(n);
    row[i] = 1;
    return row;
  });
  const maxIter = Math.min(800, Math.max(120, n * n * 16));

  for (let iter = 0; iter < maxIter; iter++) {
    let p = 0;
    let q = 1;
    let maxOff = 0;
    for (let i = 0; i < n; i++) {
      const row = M[i]!;
      for (let j = i + 1; j < n; j++) {
        const v = Math.abs(row[j]!);
        if (v > maxOff) {
          maxOff = v;
          p = i;
          q = j;
        }
      }
    }
    if (maxOff < 1e-12) break;

    const mpq = M[p]![q]!;
    if (Math.abs(mpq) < 1e-30) break;
    const diff = M[q]![q]! - M[p]![p]!;
    const theta = diff / (2 * mpq);
    const t = (theta >= 0 ? 1 : -1) / (Math.abs(theta) + Math.hypot(1, theta));
    const c = 1 / Math.hypot(1, t);
    const s = t * c;
    const tau = s / (1 + c);

    M[p]![p]! -= t * mpq;
    M[q]![q]! += t * mpq;
    M[p]![q] = 0;
    M[q]![p] = 0;

    for (let r = 0; r < n; r++) {
      if (r !== p && r !== q) {
        const mrp = M[r]![p]!;
        const mrq = M[r]![q]!;
        const nextP = mrp - s * (mrq + tau * mrp);
        const nextQ = mrq + s * (mrp - tau * mrq);
        M[r]![p] = nextP;
        M[p]![r] = nextP;
        M[r]![q] = nextQ;
        M[q]![r] = nextQ;
      }
      const vrp = V[r]![p]!;
      const vrq = V[r]![q]!;
      V[r]![p] = vrp - s * (vrq + tau * vrp);
      V[r]![q] = vrq + s * (vrp - tau * vrq);
    }
  }

  const order = Array.from({ length: n }, (_, i) => i).sort((a, b) => M[a]![a]! - M[b]![b]!);
  const values: number[] = new Array(n);
  const vectors: Float64Array[] = new Array(n);
  for (let k = 0; k < n; k++) {
    const col = order[k]!;
    values[k] = M[col]![col]!;
    const vec = new Float64Array(n);
    for (let r = 0; r < n; r++) vec[r] = V[r]![col]!;
    vectors[k] = vec;
  }
  return { values, vectors };
}

/**
 * Solves positive eigenfrequencies & exact mode ellipticities of `M = J_2 H`,
 * where `H` is 2N x 2N real symmetric positive-definite and `J_2 = [[0, I_N], [I_N, 0]]`.
 */
function solveSymplecticEigenpairsReal(
  H: readonly Float64Array[],
  N: number,
): SymplecticEigenpair[] | null {
  const dim = 2 * N;
  const L = choleskyLower(H);
  if (!L) return null;

  const Sym: Float64Array[] = Array.from({ length: dim }, () => new Float64Array(dim));
  for (let i = 0; i < dim; i++) {
    for (let j = i; j < dim; j++) {
      let s = 0;
      for (let r = 0; r < N; r++) {
        s += L[r]![i]! * L[N + r]![j]! + L[N + r]![i]! * L[r]![j]!;
      }
      Sym[i]![j] = s;
      Sym[j]![i] = s;
    }
  }

  const { values, vectors } = jacobiSymmetricEigenpairs(Sym);
  const out: SymplecticEigenpair[] = [];
  for (let idx = 0; idx < values.length; idx++) {
    const freqGHz = values[idx]!;
    if (!(freqGHz > 0)) continue;
    // Back-solve L^T u = v for physical mode vector u = (xi, i*eta)
    const v = vectors[idx]!;
    const u = new Float64Array(dim);
    for (let i = dim - 1; i >= 0; i--) {
      let s = v[i]!;
      for (let j = i + 1; j < dim; j++) {
        s -= L[j]![i]! * u[j]!;
      }
      u[i] = s / L[i]![i]!;
    }
    let norm2 = 0;
    let symp = 0;
    for (let r = 0; r < N; r++) {
      const a = u[r]!;
      const b = u[N + r]!;
      norm2 += a * a + b * b;
      symp += 2 * a * b;
    }
    const ellipticity =
      Math.abs(symp) > 1e-18 ? Math.max(1.0, norm2 / Math.abs(symp)) : 1.0;
    out.push({ freqGHz, ellipticity });
  }
  return out;
}

/**
 * Solves positive eigenfrequencies & exact Verba-Korber ellipticities of `omega u = Sigma H u`,
 * where `H = H_R + i H_I` is 2N x 2N Hermitian positive-definite and `Sigma = [[0, -i I_N], [i I_N, 0]]`,
 * via exact Hermitian Cholesky `H = L L^H` and real-symmetric embedding of `W = L^H Sigma L`.
 */
function solveSymplecticEigenpairsHermitian(
  HR: readonly Float64Array[],
  HI: readonly Float64Array[],
  N: number,
): SymplecticEigenpair[] | null {
  const dim = 2 * N;
  const chol = choleskyLowerHermitian(HR, HI);
  if (!chol) return null;
  const { LR, LI } = chol;

  // Compute SL = Sigma * L:
  // row r < N:     -i * L[N+r] = (+LI[N+r], -LR[N+r])
  // row N+r >= N:  +i * L[r]   = (-LI[r],   +LR[r])
  const SLR: Float64Array[] = Array.from({ length: dim }, () => new Float64Array(dim));
  const SLI: Float64Array[] = Array.from({ length: dim }, () => new Float64Array(dim));
  for (let r = 0; r < N; r++) {
    for (let j = 0; j < dim; j++) {
      SLR[r]![j] = LI[N + r]![j]!;
      SLI[r]![j] = -LR[N + r]![j]!;
      SLR[N + r]![j] = -LI[r]![j]!;
      SLI[N + r]![j] = LR[r]![j]!;
    }
  }

  // W = L^H * (Sigma * L) is dim x dim Hermitian
  const WR: Float64Array[] = Array.from({ length: dim }, () => new Float64Array(dim));
  const WI: Float64Array[] = Array.from({ length: dim }, () => new Float64Array(dim));
  for (let a = 0; a < dim; a++) {
    for (let b = a; b < dim; b++) {
      let sR = 0;
      let sI = 0;
      for (let r = 0; r < dim; r++) {
        // conj(L[r,a]) * SL[r,b]
        const laR = LR[r]![a]!;
        const laI = LI[r]![a]!;
        const sbR = SLR[r]![b]!;
        const sbI = SLI[r]![b]!;
        sR += laR * sbR + laI * sbI;
        sI += laR * sbI - laI * sbR;
      }
      WR[a]![b] = sR;
      WR[b]![a] = sR;
      WI[a]![b] = sI;
      WI[b]![a] = -sI;
    }
  }

  // Real symmetric embedding [[WR, -WI], [WI, WR]] (size 2*dim = 4*N); every eigenvalue repeats twice
  const embedDim = 2 * dim;
  const WEmbed: Float64Array[] = Array.from({ length: embedDim }, () => new Float64Array(embedDim));
  for (let i = 0; i < dim; i++) {
    for (let j = 0; j < dim; j++) {
      const wr = WR[i]![j]!;
      const wi = WI[i]![j]!;
      WEmbed[i]![j] = wr;
      WEmbed[i]![dim + j] = -wi;
      WEmbed[dim + i]![j] = wi;
      WEmbed[dim + i]![dim + j] = wr;
    }
  }

  const { values, vectors } = jacobiSymmetricEigenpairs(WEmbed);
  const positiveIndices: number[] = [];
  for (let i = 0; i < values.length; i++) {
    if (values[i]! > 0) positiveIndices.push(i);
  }
  if (positiveIndices.length < 2 * N) return null;

  // Every complex eigenpair appears twice in sorted positiveIndices; take every second entry
  const out: SymplecticEigenpair[] = [];
  for (let m = 0; m < N; m++) {
    const idx = positiveIndices[2 * m]!;
    const freqGHz = values[idx]!;
    const vFull = vectors[idx]!;
    // Solve L^H u = v (back-substitution on upper triangular L^H where (L^H)[i,j] = conj(L[j,i]))
    const uR = new Float64Array(dim);
    const uI = new Float64Array(dim);
    for (let i = dim - 1; i >= 0; i--) {
      let sR = vFull[i]!;
      let sI = vFull[dim + i]!;
      for (let j = i + 1; j < dim; j++) {
        // Subtract conj(L[j,i]) * u[j] = (LR[j,i] - i*LI[j,i])*(uR[j] + i*uI[j])
        const lR = LR[j]![i]!;
        const lI = LI[j]![i]!;
        const ujR = uR[j]!;
        const ujI = uI[j]!;
        sR -= lR * ujR + lI * ujI;
        sI -= lR * ujI - lI * ujR;
      }
      const diag = LR[i]![i]!;
      uR[i] = sR / diag;
      uI[i] = sI / diag;
    }
    // Exact Verba-Korber ellipticity: ||u||^2 / |u^H Sigma u|
    let norm2 = 0;
    let symp = 0;
    for (let r = 0; r < N; r++) {
      const tR = uR[r]!;
      const tI = uI[r]!;
      const pR = uR[N + r]!;
      const pI = uI[N + r]!;
      norm2 += tR * tR + tI * tI + pR * pR + pI * pI;
      // 2 * Im(conj(m_theta) * m_phi) = 2 * (tR * pI - tI * pR)
      symp += 2 * (tR * pI - tI * pR);
    }
    const ellipticity =
      Math.abs(symp) > 1e-18 ? Math.max(1.0, norm2 / Math.abs(symp)) : 1.0;
    out.push({ freqGHz, ellipticity });
  }
  return out;
}

/**
 * Helper resolving Smit-Beljers equilibrium + tangent Hessian curvatures (hTheta_T, hPhi_T)
 * consistently across all spin-wave dispersion evaluators.
 * Only forces theta_M = 90 deg in OOP regime when the user explicitly supplies `Hint_oop_mT`
 * (or when H_0 >= mu_0 M_eff + H_k so the true equilibrium IS saturated OOP).
 */
function resolveEffectiveEquilibrium(
  params: MagnonicsMaterialParams,
  regime: DispersionRegime,
): {
  readonly eq: SmitBeljersEquilibrium;
  readonly thetaMRad: number;
  readonly hTheta_T: number;
  readonly hPhi_T: number;
} {
  const Ms = Math.max(1e-3, params.Ms);
  const thetaHDeg = regime === "oop_fvmsw" ? 90 : (params.theta_H_deg ?? 0);
  const eq = solveSmitBeljersEquilibrium(
    params.H0_mT,
    thetaHDeg,
    Ms,
    params.Ku_perp_kJpm3 ?? 0,
    params.Hk_inplane_mT ?? 0,
  );
  if (regime === "oop_fvmsw" && params.Hint_oop_mT != null && Number.isFinite(params.Hint_oop_mT)) {
    const hInt = Math.max(0, params.Hint_oop_mT * 1e-3);
    return {
      eq: {
        ...eq,
        thetaMRad: Math.PI * 0.5,
        thetaMDeg: 90,
        Hint_T: hInt,
        hTheta_T: hInt,
        hPhi_T: hInt,
        isStable: hInt >= 0,
        isSaturated: true,
      },
      thetaMRad: Math.PI * 0.5,
      hTheta_T: hInt,
      hPhi_T: hInt,
    };
  }
  return {
    eq,
    thetaMRad: eq.thetaMRad,
    hTheta_T: eq.hTheta_T,
    hPhi_T: eq.hPhi_T,
  };
}

// ============================================================================
// Kalinikos–Slavin (1986) Multi-Mode Hybridization Matrix Solver
// ============================================================================

export interface KalinikosSlavinMatrixBranch {
  readonly freqGHz: number;
  readonly ellipticity: number;
}

/**
 * Computes all N hybridized spin-wave branch frequencies (GHz) and exact Verba–Körber
 * modal ellipticities (sorted ascending in frequency) using the FULL Kalinikos–Slavin (1986)
 * coupled dipole–exchange dynamic matrix in the tangent frame `(e_theta, e_phi)` for
 * ARBITRARY equilibrium magnetization tilt `theta_M` (retaining all off-diagonal `P_nn'`
 * and `Q_nn'` couplings without dropping hybridization at nonzero tilt).
 */
export function evalKalinikosSlavinMatrixBranchesWithEllipticity(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  regime?: DispersionRegime,
): KalinikosSlavinMatrixBranch[] {
  const N = Math.max(2, Math.min(16, Math.round(params.matrixModeCount ?? 4)));
  const effectiveRegime = regime ?? params.regime ?? "dipolar_saddle";
  const gammaGHzPerT = resolveGammaGHzPerT(params.gamma);
  const Ms = Math.max(1e-3, params.Ms);
  const Aex = Math.max(0, params.Aex);
  const d_m = Math.max(0.5, params.d_nm) * 1e-9;

  const { thetaMRad: thetaM, hTheta_T, hPhi_T } = resolveEffectiveEquilibrium(
    params,
    effectiveRegime,
  );
  const cosM = Math.cos(thetaM);
  const sinM = Math.sin(thetaM);
  const cos2M = cosM * cosM;
  const sin2M = sinM * sinM;
  const sin2ThetaM = Math.sin(2 * thetaM);

  const wM = gammaGHzPerT * MU0 * Ms;
  const wTheta0 = gammaGHzPerT * hTheta_T;
  const wPhi0 = gammaGHzPerT * hPhi_T;
  const alphaEx = (2 * Aex) / (MU0 * Ms * Ms);

  const kz = kzRadPerUm * 1e6;
  const ky = kyRadPerUm * 1e6;
  const k2 = kz * kz + ky * ky;
  const k2Ex = evalEffectiveExchangeK2(kz, ky, params.fdmCellSizeNm);
  const k = Math.sqrt(k2);
  const kd = k * d_m;
  const cosPhi = k > 1e-12 ? kz / k : 1;
  const sinPhi = k > 1e-12 ? ky / k : 0;
  const cos2Phi = cosPhi * cosPhi;
  const sin2Phi = sinPhi * sinPhi;
  const fDmiShift = evalDmiShiftGHz(kz, ky, Ms, gammaGHzPerT, cosM, params);
  const isPinned = params.pinningMode === "pinned";

  const kappa = new Float64Array(N);
  for (let n = 0; n < N; n++) {
    kappa[n] = ((isPinned ? n + 1 : n) * Math.PI) / d_m;
  }

  // Exact k = 0 decoupling shortcut (P = 0, Q = 0 -> exact Smit–Beljers Hessian + exchange PSSWs)
  if (k < 1e-12) {
    const out: KalinikosSlavinMatrixBranch[] = [];
    for (let n = 0; n < N; n++) {
      const ex = wM * alphaEx * kappa[n]! * kappa[n]!;
      const ftt = Math.max(0, wTheta0 + ex);
      const fpp = Math.max(0, wPhi0 + ex);
      const f = Math.sqrt(Math.max(0, ftt * fpp));
      const ellipticity = f > 1e-9 ? Math.max(1.0, (ftt + fpp) / (2 * f)) : 1.0;
      out.push({ freqGHz: Math.max(0, f + fDmiShift), ellipticity });
    }
    out.sort((a, b) => a.freqGHz - b.freqGHz);
    return out;
  }

  // Build exact unpinned cosine-basis or totally-pinned sine-basis P_nn' (symmetric) and Q_nn' (skew-symmetric) matrices
  const P: Float64Array[] = Array.from({ length: N }, () => new Float64Array(N));
  const Q: Float64Array[] = Array.from({ length: N }, () => new Float64Array(N));

  if (isPinned) {
    for (let n = 0; n < N; n++) {
      const p = n + 1;
      const kn = kappa[n]!;
      const kn2 = kn * kn;
      const signP = p % 2 === 0 ? 1 : -1;
      for (let m = 0; m < N; m++) {
        const km = kappa[m]!;
        const km2 = km * km;
        const denom = d_m * (k2 + kn2) * (k2 + km2);
        if ((n + m) % 2 === 0) {
          const diag = n === m ? k2 / Math.max(1e-30, k2 + kn2) : 0;
          const surf =
            kd < 1e-9 ? 0 : ((2 * k * kn * km) / Math.max(1e-30, denom)) * (1 - signP * Math.exp(-kd));
          P[n]![m] = n === m ? Math.max(0, Math.min(1, diag + surf)) : surf;
        } else if (kd >= 1e-9) {
          const pref = (2 * k * kn * km) / Math.max(1e-30, denom);
          Q[n]![m] = pref * ((2 * k2 + kn2 + km2) / (kn2 - km2) + signP * Math.exp(-kd));
        }
      }
    }
  } else {
    for (let n = 0; n < N; n++) {
      const cn = n === 0 ? 1 : Math.SQRT2;
      const kn = kappa[n]!;
      for (let m = 0; m < N; m++) {
        const cm = m === 0 ? 1 : Math.SQRT2;
        const km = kappa[m]!;
        const signN = n % 2 === 0 ? 1 : -1;
        if (n === m) {
          if (n === 0) {
            P[n]![m] = kd < 1e-5 ? 0.5 * kd : 1 - (1 - Math.exp(-kd)) / kd;
          } else {
            const frac = k2 / Math.max(1e-30, k2 + kn * kn);
            const surf = kd < 1e-5 ? 0 : ((2 * frac) / kd) * (1 - signN * Math.exp(-kd));
            P[n]![m] = Math.max(0, Math.min(1, frac * (1 - surf)));
          }
        } else if ((n + m) % 2 === 0) {
          if (kd >= 1e-5) {
            const fn = k2 / Math.max(1e-30, k2 + kn * kn);
            const fm = k2 / Math.max(1e-30, k2 + km * km);
            P[n]![m] = -fn * fm * ((cn * cm) / kd) * (1 - signN * Math.exp(-kd));
          }
        } else if (kd >= 1e-7) {
          const kn2 = kn * kn;
          const km2 = km * km;
          const t1 = (2 * k * kn2) / (d_m * (k2 + kn2) * (kn2 - km2));
          const t2 = (k * k2 * (1 + signN * Math.exp(-kd))) / (d_m * (k2 + kn2) * (k2 + km2));
          Q[n]![m] = cn * cm * (t1 - t2);
        }
      }
    }
  }

  const dim = 2 * N;
  let pairs: SymplecticEigenpair[] | null = null;

  if (Math.abs(sinM) <= 1e-9) {
    // Pure in-plane (theta_M = 0): real symmetric representation in (m_theta, i * m_phi)
    const H: Float64Array[] = Array.from({ length: dim }, () => new Float64Array(dim));
    for (let n = 0; n < N; n++) {
      const kn = kappa[n]!;
      const ex = wM * alphaEx * (k2Ex + kn * kn);
      for (let m = 0; m < N; m++) {
        const diag = n === m ? 1 : 0;
        const pnm = P[n]![m]!;
        const qnm = Q[n]![m]!;
        H[n]![m] = diag * (wTheta0 + ex) - wM * pnm;
        H[N + n]![N + m] = diag * (wPhi0 + ex) + wM * pnm * sin2Phi;
        const skewCross = wM * sinPhi * qnm;
        H[n]![N + m] = -skewCross;
        H[N + n]![m] = skewCross;
      }
    }
    pairs = solveSymplecticEigenpairsReal(H, N);
  } else {
    // General oblique / out-of-plane (theta_M > 0): FULL 2N x 2N Hermitian dynamic matrix
    // H = [[A, C], [C^H, B]] in tangent frame (e_theta, e_phi) retaining ALL P_nn' and Q_nn' couplings:
    //   A_nm = delta_nm (gamma*h_theta + ex_n) + wM*P_nm*(sin^2 M cos^2 phi - cos^2 M) - i wM sin(2M) cos(phi) Q_nm
    //   B_nm = delta_nm (gamma*h_phi   + ex_n) + wM*P_nm*sin^2(phi)
    //   C_nm = -wM*P_nm*sin(M)*sin(phi)*cos(phi) + i wM cos(M) sin(phi) Q_nm
    const HR: Float64Array[] = Array.from({ length: dim }, () => new Float64Array(dim));
    const HI: Float64Array[] = Array.from({ length: dim }, () => new Float64Array(dim));
    const aDipCoeff = sin2M * cos2Phi - cos2M;
    const aQCoeff = -wM * sin2ThetaM * cosPhi;
    const cPCoeff = -wM * sinM * sinPhi * cosPhi;
    const cQCoeff = wM * cosM * sinPhi;

    for (let n = 0; n < N; n++) {
      const kn = kappa[n]!;
      const ex = wM * alphaEx * (k2Ex + kn * kn);
      for (let m = 0; m < N; m++) {
        const diag = n === m ? 1 : 0;
        const pnm = P[n]![m]!;
        const qnm = Q[n]![m]!;
        // A block (Hermitian: P is symmetric, i*Q is Hermitian because Q^T = -Q)
        HR[n]![m] = diag * (wTheta0 + ex) + wM * pnm * aDipCoeff;
        HI[n]![m] = aQCoeff * qnm;
        // B block (real symmetric)
        HR[N + n]![N + m] = diag * (wPhi0 + ex) + wM * pnm * sin2Phi;
        HI[N + n]![N + m] = 0;
        // C block and C^H block (note: (i*Q)^H = +i*Q because Q^T = -Q!)
        const cR = cPCoeff * pnm;
        const cI = cQCoeff * qnm;
        HR[n]![N + m] = cR;
        HI[n]![N + m] = cI;
        HR[N + n]![m] = cR;
        HI[N + n]![m] = cI;
      }
    }
    pairs = solveSymplecticEigenpairsHermitian(HR, HI, N);
  }

  if (!pairs || pairs.length === 0) {
    // Fallback only if H is strictly non-positive-definite (e.g. unstable/soft-mode point)
    const fallback: KalinikosSlavinMatrixBranch[] = [];
    for (let n = 0; n < N; n++) {
      const d = evalKalinikosSlavinDiagonalWithEllipticity(
        kzRadPerUm,
        kyRadPerUm,
        params,
        n,
        effectiveRegime,
      );
      fallback.push({ freqGHz: d.freqGHz, ellipticity: d.ellipticity });
    }
    fallback.sort((a, b) => a.freqGHz - b.freqGHz);
    return fallback;
  }

  return pairs
    .map((p) => ({
      freqGHz: Math.max(0, p.freqGHz + fDmiShift),
      ellipticity: p.ellipticity,
    }))
    .sort((a, b) => a.freqGHz - b.freqGHz);
}

/**
 * Computes all N hybridized spin-wave branch frequencies (in GHz, sorted ascending) using the
 * full Kalinikos–Slavin (1986) coupled dipole–exchange matrix with off-diagonal `P_nn'` and `Q_nn'`.
 */
export function evalKalinikosSlavinMatrixBranchesGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  regime?: DispersionRegime,
): number[] {
  return evalKalinikosSlavinMatrixBranchesWithEllipticity(
    kzRadPerUm,
    kyRadPerUm,
    params,
    regime,
  ).map((b) => b.freqGHz);
}

// ============================================================================
// Gallardo et al. (2019) Synthetic Antiferromagnet (SAF) / Coupled Bilayer
// ============================================================================

/**
 * Solves static equilibrium in-plane magnetization angles `(phi_1, phi_2)` (radians from +z)
 * for a coupled ferromagnetic bilayer / synthetic antiferromagnet (SAF) with bilinear `J_1`
 * and biquadratic `J_2` interlayer exchange coupling.
 */
export function solveSafEquilibriumAngles(
  H0_mT: number,
  Ms1: number,
  d1_nm: number,
  Ms2: number,
  d2_nm: number,
  J1_mJpm2: number,
  J2_mJpm2 = 0,
  Hk1_mT = 0,
  Hk2_mT = 0,
): SafEquilibriumState {
  const m1 = Math.max(1e-12, Ms1 * Math.max(0.5, d1_nm) * 1e-9); // A
  const m2 = Math.max(1e-12, Ms2 * Math.max(0.5, d2_nm) * 1e-9); // A
  const B0 = Math.max(0, H0_mT) * 1e-3;
  const Bk1 = (Hk1_mT || 0) * 1e-3;
  const Bk2 = (Hk2_mT || 0) * 1e-3;
  const J1 = J1_mJpm2 * 1e-3;
  const J2 = (J2_mJpm2 || 0) * 1e-3;

  // Exact local parallel-state stability threshold from Hessian of E_J = -J_1 cos(Delta) - J_2 cos^2(Delta):
  //   E_J''(0) = J_1 + 2 J_2  (NOT J_1 - 2 J_2!).
  // Parallel state (phi_1 = phi_2 = 0) Hessian is:
  //   [[(B_0 + B_k1) m_1 + J_eff, -J_eff], [-J_eff, (B_0 + B_k2) m_2 + J_eff]]
  // det = 0 => m_1 m_2 B_0^2 + [m_1 m_2 (B_k1 + B_k2) + J_eff (m_1 + m_2)] B_0
  //            + m_1 m_2 B_k1 B_k2 + J_eff (m_1 B_k1 + m_2 B_k2) = 0
  const Jeff = J1 + 2 * J2;
  let Hsat_T = 0;
  if (Jeff < 0) {
    const a = m1 * m2;
    const b = a * (Bk1 + Bk2) + Jeff * (m1 + m2);
    const c = a * Bk1 * Bk2 + Jeff * (m1 * Bk1 + m2 * Bk2);
    const disc = Math.max(0, b * b - 4 * a * c);
    Hsat_T = Math.max(0, (-b + Math.sqrt(disc)) / (2 * a));
  }

  // Total areal energy density (J/m^2)
  const energy = (p1: number, p2: number): number => {
    const cD = Math.cos(p1 - p2);
    return (
      -B0 * (m1 * Math.cos(p1) + m2 * Math.cos(p2)) -
      0.5 * Bk1 * m1 * Math.cos(p1) * Math.cos(p1) -
      0.5 * Bk2 * m2 * Math.cos(p2) * Math.cos(p2) -
      J1 * cD -
      J2 * cD * cD
    );
  };

  // Multi-seed gradient descent + Newton refinement on [phi1, phi2]
  const seeds: readonly [number, number][] = [
    [0, 0],
    [0, Math.PI],
    [Math.PI, 0],
    [Math.PI * 0.5, -Math.PI * 0.5],
    [Math.PI * 0.25, -Math.PI * 0.25],
    [Math.PI * 0.35, -Math.PI * 0.65],
    [0.12, -0.12],
    [1.1, -1.1],
  ];

  let bestP1 = 0;
  let bestP2 = J1 < 0 && B0 < 1e-6 ? Math.PI : 0;
  let bestE = energy(bestP1, bestP2);
  const scale = Math.max(
    1e-6,
    B0 * (m1 + m2) + Math.abs(J1) + Math.abs(J2) + Math.abs(Bk1 * m1) + Math.abs(Bk2 * m2),
  );

  for (const [s1, s2] of seeds) {
    let p1 = s1;
    let p2 = s2;
    let step = 0.25;
    for (let iter = 0; iter < 120; iter++) {
      const sD = Math.sin(p1 - p2);
      const cD = Math.cos(p1 - p2);
      const g1 =
        B0 * m1 * Math.sin(p1) +
        Bk1 * m1 * Math.sin(p1) * Math.cos(p1) +
        (J1 + 2 * J2 * cD) * sD;
      const g2 =
        B0 * m2 * Math.sin(p2) +
        Bk2 * m2 * Math.sin(p2) * Math.cos(p2) -
        (J1 + 2 * J2 * cD) * sD;
      const gNorm = Math.hypot(g1, g2);
      if (gNorm < 1e-13 * scale) break;
      const curE = energy(p1, p2);
      const cand1 = p1 - (step * g1) / scale;
      const cand2 = p2 - (step * g2) / scale;
      if (energy(cand1, cand2) < curE) {
        p1 = cand1;
        p2 = cand2;
        step = Math.min(0.6, step * 1.15);
      } else {
        step *= 0.5;
        if (step < 1e-9) break;
      }
    }
    const e = energy(p1, p2);
    if (e < bestE - 1e-12 * scale) {
      bestE = e;
      bestP1 = p1;
      bestP2 = p2;
    }
  }

  // Wrap angles into [-pi, pi]
  const wrap = (a: number) => {
    let x = ((a + Math.PI) % (2 * Math.PI) + 2 * Math.PI) % (2 * Math.PI) - Math.PI;
    if (Math.abs(x + Math.PI) < 1e-7) x = Math.PI;
    return x;
  };
  const phi1Rad = wrap(bestP1);
  const phi2Rad = wrap(bestP2);
  const dPhiAbs = Math.abs(wrap(phi1Rad - phi2Rad));
  const stateLabel: SafEquilibriumState["stateLabel"] =
    dPhiAbs < 0.08 ? "parallel" : dPhiAbs > Math.PI - 0.08 ? "antiparallel" : "canted";

  return {
    phi1Rad,
    phi2Rad,
    phi1Deg: (phi1Rad * 180) / Math.PI,
    phi2Deg: (phi2Rad * 180) / Math.PI,
    stateLabel,
    Hsat_mT: Hsat_T * 1e3,
  };
}

/**
 * Evaluates both acoustic and optical spin-wave branches (in GHz) AND exact branch ellipticities
 * for the Gallardo et al. (2019) coupled bilayer / Synthetic Antiferromagnet (SAF) 4x4 symplectic matrix,
 * with every diagonal and off-diagonal block derived consistently from the exact Hessian of
 * `E_J = -J_1 (m_1 . m_2) - J_2 (m_1 . m_2)^2`.
 */
export function evalSafBilayerBranchesGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
): {
  readonly acousticGHz: number;
  readonly opticalGHz: number;
  readonly acousticEllipticity: number;
  readonly opticalEllipticity: number;
  readonly eq: SafEquilibriumState;
} {
  const saf: SafBilayerParams = { ...DEFAULT_SAF_PARAMS, ...(params.saf ?? {}) };
  const gamma = resolveGammaGHzPerT(params.gamma);
  const Ms1 = Math.max(1e-3, params.Ms);
  const Ms2 = Math.max(1e-3, saf.Ms2);
  const d1 = Math.max(0.5, params.d_nm) * 1e-9;
  const d2 = Math.max(0.5, saf.d2_nm) * 1e-9;
  const ts = Math.max(0.05, saf.ts_nm) * 1e-9;
  const A1 = Math.max(0, params.Aex);
  const A2 = Math.max(0, saf.Aex2);
  const H0 = Math.max(0, params.H0_mT) * 1e-3;
  const Bk1 = (params.Hk_inplane_mT ?? 0) * 1e-3;
  const Bk2 = (saf.Hk2_mT || 0) * 1e-3;
  const J1 = saf.J1_mJpm2 * 1e-3;
  const J2 = (saf.J2_mJpm2 || 0) * 1e-3;

  const eq = solveSafEquilibriumAngles(
    params.H0_mT,
    Ms1,
    params.d_nm,
    Ms2,
    saf.d2_nm,
    saf.J1_mJpm2,
    saf.J2_mJpm2,
    params.Hk_inplane_mT ?? 0,
    saf.Hk2_mT,
  );
  const { phi1Rad: phi1, phi2Rad: phi2 } = eq;
  const dphi = phi1 - phi2;
  const cosD = Math.cos(dphi);
  const cos2D = Math.cos(2 * dphi);

  const kz = kzRadPerUm * 1e6;
  const ky = kyRadPerUm * 1e6;
  const k = Math.hypot(kz, ky);
  const k2Ex = evalEffectiveExchangeK2(kz, ky, params.fdmCellSizeNm);
  const phiK = Math.atan2(ky, kz);
  const sin1 = k > 1e-12 ? Math.sin(phiK - phi1) : 0;
  const sin2 = k > 1e-12 ? Math.sin(phiK - phi2) : 0;

  const P1 = k * d1 < 1e-5 ? 0.5 * k * d1 : 1 - (1 - Math.exp(-k * d1)) / (k * d1);
  const P2 = k * d2 < 1e-5 ? 0.5 * k * d2 : 1 - (1 - Math.exp(-k * d2)) / (k * d2);

  const gFactor =
    k > 1e-12
      ? (((1 - Math.exp(-k * d1)) * (1 - Math.exp(-k * d2))) / (2 * k)) * Math.exp(-k * ts)
      : 0;
  const sNorm = Math.sqrt(Ms1 * d1 * Ms2 * d2);
  const wDip12 = gamma * MU0 * ((Ms1 * Ms2 * gFactor) / sNorm);

  // Exact Hessian of E_J = -J_1 (m_1 . m_2) - J_2 (m_1 . m_2)^2:
  //   Out-of-plane diagonal:  d^2 E_J / d(xi_j)^2  = J_1 cos(Delta) + 2 J_2 cos^2(Delta)
  //   In-plane diagonal:      d^2 E_J / d(eta_j)^2 = J_1 cos(Delta) + 2 J_2 cos(2 Delta)
  //   Out-of-plane cross:     d^2 E_J / d(xi_1)d(xi_2)   = -(J_1 + 2 J_2 cos(Delta))
  //   In-plane cross:         d^2 E_J / d(eta_1)d(eta_2) = -(J_1 cos(Delta) + 2 J_2 cos(2 Delta))
  const BiecX1 = (J1 * cosD + 2 * J2 * cosD * cosD) / (Ms1 * d1);
  const BiecX2 = (J1 * cosD + 2 * J2 * cosD * cosD) / (Ms2 * d2);
  const BiecY1 = (J1 * cosD + 2 * J2 * cos2D) / (Ms1 * d1);
  const BiecY2 = (J1 * cosD + 2 * J2 * cos2D) / (Ms2 * d2);

  const Ku1_Jm3 = (params.Ku_perp_kJpm3 ?? 0) * 1e3;
  const wEff1 = gamma * (MU0 * Ms1 - (2 * Ku1_Jm3) / Ms1);
  const wEff2 = gamma * (MU0 * Ms2 - (2 * Ku1_Jm3) / Ms2);
  const wM1 = gamma * MU0 * Ms1;
  const wM2 = gamma * MU0 * Ms2;

  const Om1x =
    gamma * (H0 * Math.cos(phi1) + Bk1 * Math.cos(phi1) * Math.cos(phi1) + BiecX1 + ((2 * A1) / Ms1) * k2Ex);
  const Om2x =
    gamma * (H0 * Math.cos(phi2) + Bk2 * Math.cos(phi2) * Math.cos(phi2) + BiecX2 + ((2 * A2) / Ms2) * k2Ex);
  const Om1y =
    gamma * (H0 * Math.cos(phi1) + Bk1 * Math.cos(2 * phi1) + BiecY1 + ((2 * A1) / Ms1) * k2Ex);
  const Om2y =
    gamma * (H0 * Math.cos(phi2) + Bk2 * Math.cos(2 * phi2) + BiecY2 + ((2 * A2) / Ms2) * k2Ex);

  const wExXX = (-gamma * (J1 + 2 * J2 * cosD)) / sNorm;
  const wExYY = (-gamma * (J1 * cosD + 2 * J2 * cos2D)) / sNorm;

  const H: Float64Array[] = [
    Float64Array.from([Om1x + wEff1 - wM1 * P1, wExXX - wDip12, 0, -wDip12 * sin2]),
    Float64Array.from([wExXX - wDip12, Om2x + wEff2 - wM2 * P2, wDip12 * sin1, 0]),
    Float64Array.from([0, wDip12 * sin1, Om1y + wM1 * P1 * sin1 * sin1, wExYY + wDip12 * sin1 * sin2]),
    Float64Array.from([-wDip12 * sin2, 0, wExYY + wDip12 * sin1 * sin2, Om2y + wM2 * P2 * sin2 * sin2]),
  ];

  let pairs = solveSymplecticEigenpairsReal(H, 2);
  if (!pairs || pairs.length < 2) {
    // Minimal diagonal regularization at exact zero-field Goldstone / spin-flop critical point
    const HReg = H.map((row) => Float64Array.from(row));
    for (let i = 0; i < 4; i++) HReg[i]![i]! += 1e-4;
    pairs = solveSymplecticEigenpairsReal(HReg, 2);
    if (!pairs || pairs.length < 2) {
      for (let i = 0; i < 4; i++) HReg[i]![i]! += 0.05;
      pairs = solveSymplecticEigenpairsReal(HReg, 2) ?? [
        { freqGHz: 0.05, ellipticity: 1.0 },
        { freqGHz: 0.1, ellipticity: 1.0 },
      ];
    }
  }

  // Optional interfacial DMI shift projected onto net/average transverse wavevector
  const dmiShift =
    Math.abs(params.D_int_mJpm2 || 0) > 1e-12
      ? ((gamma * 2 * (params.D_int_mJpm2 * 1e-3)) / (0.5 * (Ms1 + Ms2))) *
        (0.5 * (Math.cos(phi1) + Math.cos(phi2))) *
        ky
      : 0;

  const ac = Math.max(0, (pairs[0]?.freqGHz ?? 0) + dmiShift);
  const op = Math.max(ac, (pairs[1]?.freqGHz ?? ac) + dmiShift);
  return {
    acousticGHz: ac,
    opticalGHz: op,
    acousticEllipticity: pairs[0]?.ellipticity ?? 1.0,
    opticalEllipticity: pairs[1]?.ellipticity ?? 1.0,
    eq,
  };
}

// ============================================================================
// Pure Magnetostatic Damon–Eshbach (1961), Herring–Kittel (1951), Exchange-Only
// ============================================================================

function evalDmiShiftGHz(
  kz_m: number,
  ky_m: number,
  Ms: number,
  gammaGHzPerT: number,
  cosThetaM: number,
  params: MagnonicsMaterialParams,
): number {
  const Dint_Jm2 = (params.D_int_mJpm2 || 0) * 1e-3;
  const Dbulk_Jm2 = (params.D_bulk_mJpm2 || 0) * 1e-3;
  let shift = 0;
  if (Math.abs(Dint_Jm2) > 1e-15) {
    shift += ((gammaGHzPerT * 2 * Dint_Jm2) / Ms) * ky_m * cosThetaM;
  }
  if (Math.abs(Dbulk_Jm2) > 1e-15) {
    shift += ((gammaGHzPerT * 2 * Dbulk_Jm2) / Ms) * kz_m * cosThetaM;
  }
  return shift;
}

/**
 * Exact Damon–Eshbach (1961) pure magnetostatic (A_ex = 0) Walker boundary-value branches.
 */
export interface DamonEshbachWalkerBranches {
  /** Surface MSSW branch frequency in GHz (non-null iff in-plane |sin phi| > sin phi_c). */
  readonly surfaceGHz: number | null;
  /** Volume BVMSW / FVMSW branch frequency in GHz for the requested volume order n >= 0. */
  readonly volumeGHz: number | null;
  /** Critical angle phi_c = arcsin(sqrt(w_H / (w_H + w_M))) in degrees (NaN for OOP). */
  readonly phiCDeg: number;
  /** Exact k -> 0 uniform FMR frequency in GHz from Smit–Beljers equilibrium. */
  readonly fKittelGHz: number;
}

function evalInPlaneWalkerResidualRaw(
  w: number,
  wH: number,
  wM: number,
  w0: number,
  kd: number,
  sin2Phi: number,
  cos2Phi: number,
): number {
  const denom = wH * wH - w * w;
  if (Math.abs(denom) < 1e-18) return Number.NaN;
  const mu = (w0 * w0 - w * w) / denom;
  const nu = (w * wM) / denom;
  if (Math.abs(mu) < 1e-18) return Number.NaN;
  const a2 = sin2Phi + cos2Phi / mu;
  const coeff = 1 - nu * nu * sin2Phi + mu * mu * a2;
  if (a2 >= 0) {
    const p = Math.sqrt(a2);
    const pkd = p * kd;
    if (pkd < 1e-6) {
      return coeff * kd * (1 + (pkd * pkd) / 6) + 2 * mu * (1 + 0.5 * pkd * pkd);
    }
    return coeff * Math.tanh(pkd) + 2 * mu * p;
  }
  const q = Math.sqrt(-a2);
  const qkd = q * kd;
  return coeff * Math.sin(qkd) + 2 * mu * q * Math.cos(qkd);
}

/**
 * Evaluates the exact Damon–Eshbach (1961) / Walker magnetostatic boundary-value residual
 * for a candidate frequency `freqGHz` at `(kzRadPerUm, kyRadPerUm)`.
 * Returns 0 at any exact eigenfrequency (surface MSSW, oblique volume BVMSW, or OOP FVMSW).
 */
export function evalDamonEshbachWalkerResidual(
  freqGHz: number,
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  regime: DispersionRegime = params.regime ?? "dipolar_saddle",
): number {
  const gamma = resolveGammaGHzPerT(params.gamma);
  const Ms = Math.max(1e-3, params.Ms);
  const d_m = Math.max(0.5, params.d_nm) * 1e-9;
  const { thetaMRad, hTheta_T, hPhi_T } = resolveEffectiveEquilibrium(params, regime);
  const wM = gamma * MU0 * Ms;
  const kz = kzRadPerUm * 1e6;
  const ky = kyRadPerUm * 1e6;
  const k = Math.hypot(kz, ky);
  const kd = k * d_m;
  if (k < 1e-12) {
    const f0 = gamma * Math.sqrt(Math.max(0, hTheta_T * hPhi_T));
    return freqGHz - f0;
  }
  if (Math.abs(thetaMRad - Math.PI * 0.5) < 1e-3) {
    const wH = gamma * Math.max(0, hPhi_T);
    const wTop2 = wH * (wH + wM);
    const denom = wH * wH - freqGHz * freqGHz;
    if (Math.abs(denom) < 1e-18) return Number.NaN;
    const mu = (wTop2 - freqGHz * freqGHz) / denom;
    if (mu >= 0) return Number.NaN;
    const s = Math.sqrt(-mu);
    return (-mu - 1) * Math.sin(s * kd) - 2 * s * Math.cos(s * kd);
  }
  const wH = Math.max(1e-6, gamma * Math.max(0, hPhi_T));
  const w02 = Math.max(wH * wH, gamma * gamma * Math.max(0, hTheta_T * hPhi_T));
  const w0 = Math.sqrt(w02);
  const wMeff = Math.max(0, w02 / wH - wH);
  const sin2Phi = (ky * ky) / (k * k);
  const cos2Phi = (kz * kz) / (k * k);
  return evalInPlaneWalkerResidualRaw(freqGHz, wH, wMeff, w0, kd, sin2Phi, cos2Phi);
}

/**
 * Solves the exact Damon–Eshbach (1961) Walker magnetostatic boundary-value problem on both
 * film surfaces (`x = +- d/2`), separating surface MSSW (`|sin phi| > sin phi_c`) and volume
 * BVMSW/FVMSW (`order = n >= 0`) strictly by solution existence with zero artificial frequency
 * clamp and exact `k -> 0` convergence to Kittel FMR for every propagation angle.
 */
export function evalDamonEshbachWalkerBranchesGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  volumeOrder = 0,
  regime: DispersionRegime = params.regime ?? "dipolar_saddle",
): DamonEshbachWalkerBranches {
  const gamma = resolveGammaGHzPerT(params.gamma);
  const Ms = Math.max(1e-3, params.Ms);
  const d_m = Math.max(0.5, params.d_nm) * 1e-9;
  const n = Math.max(0, Math.round(volumeOrder));
  const wM = gamma * MU0 * Ms;

  const { thetaMRad, hTheta_T, hPhi_T } = resolveEffectiveEquilibrium(params, regime);
  const fKittelGHz = gamma * Math.sqrt(Math.max(0, hTheta_T * hPhi_T));

  const kz = kzRadPerUm * 1e6;
  const ky = kyRadPerUm * 1e6;
  const k = Math.hypot(kz, ky);
  const kd = k * d_m;

  // Saturated out-of-plane FVMSW: exact Walker volume modes tan(kd*sqrt(-mu)/2 - n*pi/2) = 1/sqrt(-mu)
  if (Math.abs(thetaMRad - Math.PI * 0.5) < 1e-3) {
    const wH = gamma * Math.max(0, hPhi_T);
    const wTop = Math.sqrt(Math.max(wH * wH, wH * (wH + wM)));
    if (kd < 1e-9) {
      return { surfaceGHz: null, volumeGHz: wH, phiCDeg: Number.NaN, fKittelGHz };
    }
    let lo = 1e-11;
    let hi = Math.PI * 0.5 - 1e-11;
    for (let iter = 0; iter < 54; iter++) {
      const mid = 0.5 * (lo + hi);
      const u = mid + n * Math.PI * 0.5;
      if (Math.tan(mid) < kd / Math.max(1e-15, 2 * u)) lo = mid;
      else hi = mid;
    }
    const u = 0.5 * (lo + hi) + n * Math.PI * 0.5;
    const negMu = (2 * u / kd) * (2 * u / kd);
    const w2 = (wTop * wTop + negMu * wH * wH) / (1 + negMu);
    return {
      surfaceGHz: null,
      volumeGHz: Math.sqrt(Math.max(0, w2)),
      phiCDeg: Number.NaN,
      fKittelGHz,
    };
  }

  // If magnetization is strongly canted (e.g. unsaturated OOP or PMA below saturation),
  // pure in-plane Walker equations do not hold; fall back to exact A_ex=0 Smit-Beljers KS limit
  // at the true canted equilibrium theta_M (so k -> 0 matches exact Smit-Beljers Hessian).
  if (Math.abs(Math.sin(thetaMRad)) > 1e-3) {
    const fCanted = evalKalinikosSlavinDiagonalWithEllipticity(
      kzRadPerUm,
      kyRadPerUm,
      { ...params, Aex: 0 },
      n,
      regime,
    ).freqGHz;
    return {
      surfaceGHz: null,
      volumeGHz: fCanted,
      phiCDeg: Number.NaN,
      fKittelGHz,
    };
  }

  // In-plane Damon–Eshbach (1961) exact Walker boundary-value solver
  const wH = Math.max(1e-6, gamma * Math.max(0, hPhi_T));
  const w02 = Math.max(wH * wH, gamma * gamma * Math.max(0, hTheta_T * hPhi_T));
  const w0 = Math.sqrt(w02);
  const wMeff = Math.max(0, w02 / wH - wH);
  const sinPhiC = wMeff > 1e-12 ? Math.sqrt(wH / (wH + wMeff)) : 1;
  const phiCDeg = (Math.asin(Math.max(0, Math.min(1, sinPhiC))) * 180) / Math.PI;

  if (k < 1e-12 || wMeff < 1e-12) {
    return { surfaceGHz: null, volumeGHz: w0, phiCDeg, fKittelGHz: w0 };
  }

  const absSinPhi = Math.abs(ky) / k;
  const sin2Phi = (ky * ky) / (k * k);
  const cos2Phi = (kz * kz) / (k * k);

  // 1. Surface MSSW branch (exists strictly iff |sin phi| > sin phi_c):
  //    (1 - nu^2 sin^2 phi + mu^2 p^2) tanh(p kd) + 2 mu p = 0 on (w0, wMax)
  let surfaceGHz: number | null = null;
  if (absSinPhi > sinPhiC + 1e-12) {
    if (cos2Phi < 1e-14) {
      // Exact closed-form phi = +/- 90 deg Damon-Eshbach MSSW
      const w2 = w02 + 0.25 * wMeff * wMeff * (1 - Math.exp(-2 * kd));
      surfaceGHz = Math.sqrt(Math.max(w02, w2));
    } else {
      const wMax = 0.5 * (wH / absSinPhi + (wH + wMeff) * absSinPhi);
      if (wMax <= w0 + 1e-12) {
        surfaceGHz = w0;
      } else {
        // Strictly monotonic root on (w0, wMax): residual < 0 near w0+, > 0 near wMax
        let lo = w0 + Math.max(1e-12 * w0, 1e-15);
        let hi = wMax;
        // Guard against numerical edge where hi slightly underestimates
        let fLo = evalInPlaneWalkerResidualRaw(lo, wH, wMeff, w0, kd, sin2Phi, cos2Phi);
        let fHi = evalInPlaneWalkerResidualRaw(hi, wH, wMeff, w0, kd, sin2Phi, cos2Phi);
        if (Number.isFinite(fLo) && Number.isFinite(fHi) && fLo * fHi <= 0) {
          for (let iter = 0; iter < 60; iter++) {
            const mid = 0.5 * (lo + hi);
            const fMid = evalInPlaneWalkerResidualRaw(mid, wH, wMeff, w0, kd, sin2Phi, cos2Phi);
            if (!Number.isFinite(fMid)) break;
            if ((fLo <= 0 && fMid <= 0) || (fLo >= 0 && fMid >= 0)) {
              lo = mid;
              fLo = fMid;
            } else {
              hi = mid;
              fHi = fMid;
            }
          }
          surfaceGHz = 0.5 * (lo + hi);
        } else {
          surfaceGHz = w0;
        }
      }
    }
  }

  // 2. Volume BVMSW branch (exists for every angle with cos(phi) != 0, continuous across phi_c!):
  //    In (wB(phi), w0) where wB(phi) = sqrt(wH * (wH + wMeff * sin^2 phi)),
  //    q = sqrt(-(sin^2 phi + cos^2 phi / mu)) runs monotonically from 0 (at wB) to +inf (at w0-).
  //    Exact boundary equation: q * kd - atan2(-2 * mu * q, 1 - nu^2 sin^2 phi - mu^2 q^2) = n * pi
  let volumeGHz: number | null = null;
  if (cos2Phi > 1e-14) {
    const wB = Math.sqrt(Math.max(wH * wH, wH * (wH + wMeff * sin2Phi)));
    const targetPhase = n * Math.PI;
    const evalPhase = (w: number): number => {
      const denom = wH * wH - w * w;
      const mu = (w02 - w * w) / denom; // < 0
      const nu = (w * wMeff) / denom;
      const q = Math.sqrt(Math.max(0, -(sin2Phi + cos2Phi / mu)));
      // Note: -2*mu*q > 0, so atan2 lies cleanly in (0, pi)
      const theta = Math.atan2(-2 * mu * q, 1 - nu * nu * sin2Phi - mu * mu * q * q);
      return q * kd - theta - targetPhase;
    };
    const span = w0 - wB;
    if (span <= 1e-12) {
      volumeGHz = w0;
    } else {
      let lo = wB + span * 1e-12;
      let hi = w0 - span * 1e-12;
      const pLo = evalPhase(lo);
      const pHi = evalPhase(hi);
      if (Number.isFinite(pLo) && Number.isFinite(pHi) && pLo <= 0 && pHi >= 0) {
        for (let iter = 0; iter < 64; iter++) {
          const mid = 0.5 * (lo + hi);
          const pMid = evalPhase(mid);
          if (!Number.isFinite(pMid)) break;
          if (pMid < 0) lo = mid;
          else hi = mid;
        }
        volumeGHz = 0.5 * (lo + hi);
      } else {
        volumeGHz = pLo > 0 ? wB : w0;
      }
    }
  }

  return { surfaceGHz, volumeGHz, phiCDeg, fKittelGHz: w0 };
}

/**
 * Exact Damon–Eshbach (1961) pure magnetostatic (A_ex = 0) dispersion evaluator:
 * - For `subband === 0`: returns surface MSSW where it exists (`|sin phi| > sin phi_c`),
 *   otherwise fundamental volume BVMSW `n = 0` (or OOP FVMSW when saturated OOP).
 * - For `subband >= 1`: returns the corresponding higher-order volume mode (`n = subband - 1`
 *   when surface mode occupies slot 0, or `n = subband` below `phi_c`).
 */
function evalDamonEshbachGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  subband: number,
  regime: DispersionRegime,
): number {
  const n = Math.max(0, Math.round(subband));
  if (n === 0) {
    const branches = evalDamonEshbachWalkerBranchesGHz(kzRadPerUm, kyRadPerUm, params, 0, regime);
    return branches.surfaceGHz ?? branches.volumeGHz ?? branches.fKittelGHz;
  }
  const probe = evalDamonEshbachWalkerBranchesGHz(kzRadPerUm, kyRadPerUm, params, 0, regime);
  const volOrder = probe.surfaceGHz !== null ? n - 1 : n;
  const branches = evalDamonEshbachWalkerBranchesGHz(kzRadPerUm, kyRadPerUm, params, volOrder, regime);
  return branches.volumeGHz ?? branches.surfaceGHz ?? branches.fKittelGHz;
}

/**
 * Evaluates exchange squared wavevector k_ex^2 (m^-2).
 * When `fdmCellSizeNm > 0`, applies the exact 6-point FDM discrete Laplacian dispersion
 * `(2/dx)^2 [sin^2(k_z dx/2) + sin^2(k_y dx/2)]`; otherwise returns continuum `k_z^2 + k_y^2`.
 */
function evalEffectiveExchangeK2(kz_m: number, ky_m: number, fdmCellSizeNm?: number): number {
  if (fdmCellSizeNm == null || !Number.isFinite(fdmCellSizeNm) || fdmCellSizeNm <= 0) {
    return kz_m * kz_m + ky_m * ky_m;
  }
  const dx = fdmCellSizeNm * 1e-9;
  const sz = (2 / dx) * Math.sin(0.5 * kz_m * dx);
  const sy = (2 / dx) * Math.sin(0.5 * ky_m * dx);
  return sz * sz + sy * sy;
}

/** Herring–Kittel (1951) bulk 3D dipole–exchange dispersion (with consistent Smit–Beljers equilibrium). */
function evalHerringKittelWithEllipticity(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  regime: DispersionRegime,
): { readonly freqGHz: number; readonly ellipticity: number } {
  const gamma = resolveGammaGHzPerT(params.gamma);
  const Ms = Math.max(1e-3, params.Ms);
  const Aex = Math.max(0, params.Aex);
  const { thetaMRad: thetaM, hPhi_T } = resolveEffectiveEquilibrium(params, regime);
  const cosM = Math.cos(thetaM);

  const wM = gamma * MU0 * Ms;
  const alphaEx = (2 * Aex) / (MU0 * Ms * Ms);
  const kz = kzRadPerUm * 1e6;
  const ky = kyRadPerUm * 1e6;
  const k2 = kz * kz + ky * ky;
  const k2Ex = evalEffectiveExchangeK2(kz, ky, params.fdmCellSizeNm);
  const Om = gamma * Math.max(0, hPhi_T) + wM * alphaEx * k2Ex;
  // Angle theta_k between k (in-plane) and M_0 = (cos thetaM z_hat + sin thetaM x_hat):
  // cos^2(theta_k) = (k_z * cos(thetaM))^2 / k^2
  const cos2ThetaK = k2 > 1e-18 ? (kz * kz * cosM * cosM) / k2 : 0;
  const sin2ThetaK = Math.max(0, 1 - cos2ThetaK);
  const fBare = Math.sqrt(Math.max(0, Om * (Om + wM * sin2ThetaK)));
  const ellipticity =
    fBare > 1e-9 ? Math.max(1.0, (2 * Om + wM * sin2ThetaK) / (2 * fBare)) : 1.0;
  const freqGHz = Math.max(0, fBare + evalDmiShiftGHz(kz, ky, Ms, gamma, cosM, params));
  return { freqGHz, ellipticity };
}

function evalHerringKittelGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  regime: DispersionRegime,
): number {
  return evalHerringKittelWithEllipticity(kzRadPerUm, kyRadPerUm, params, regime).freqGHz;
}

/** Exchange-only quadratic Kittel dispersion f(k) = f_0 + D_ex (k^2 + kappa_n^2) + Delta f_DMI. */
function evalExchangeOnlyGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  subband: number,
  regime: DispersionRegime,
): number {
  const gamma = resolveGammaGHzPerT(params.gamma);
  const Ms = Math.max(1e-3, params.Ms);
  const Aex = Math.max(0, params.Aex);
  const d_m = Math.max(0.5, params.d_nm) * 1e-9;
  const { thetaMRad: thetaM, hTheta_T, hPhi_T } = resolveEffectiveEquilibrium(params, regime);
  const cosM = Math.cos(thetaM);

  const f0 = gamma * Math.sqrt(Math.max(0, hTheta_T * hPhi_T));

  const kz = kzRadPerUm * 1e6;
  const ky = kyRadPerUm * 1e6;
  const k2 = kz * kz + ky * ky;
  const k2Ex = evalEffectiveExchangeK2(kz, ky, params.fdmCellSizeNm);
  const { kappaSq_m2 } = evalRadoWeertmanModeAndPnn(
    Math.sqrt(k2),
    d_m,
    subband,
    params.pinningMode ?? "unpinned",
    params.Ks_surf_mJpm2 ?? 0,
    Aex,
  );
  const Dex_GHz_m2 = gamma * ((2 * Aex) / Ms);
  const f = f0 + Dex_GHz_m2 * (k2Ex + kappaSq_m2);
  return Math.max(0, f + evalDmiShiftGHz(kz, ky, Ms, gamma, cosM, params));
}

/**
 * Exact Kalinikos–Slavin (1986) Eq. (45) diagonal dipole–exchange dispersion with:
 * - Exact Smit–Beljers equilibrium tilt `theta_M` and tangent energy Hessian `(h_theta, h_phi)`
 *   (Baselgia et al., PRB 38, 2237 (1988)), handling PMA, in-plane H_k, and sub-saturation cleanly
 * - Exact dipolar matrix element `P_nn(kd)` for unpinned / partial (Ks >= 0 and Ks < 0) / pinned Rado–Weertman BCs
 * - Interfacial (Néel) + bulk (Bloch) DMI
 */
function evalKalinikosSlavinDiagonalGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  subband: number,
  regime: DispersionRegime,
): number {
  const { freqGHz } = evalKalinikosSlavinDiagonalWithEllipticity(
    kzRadPerUm,
    kyRadPerUm,
    params,
    subband,
    regime,
  );
  return freqGHz;
}

function evalKalinikosSlavinDiagonalWithEllipticity(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  subband: number,
  regime: DispersionRegime,
): { readonly freqGHz: number; readonly ellipticity: number } {
  const gammaGHzPerT = resolveGammaGHzPerT(params.gamma);
  const Ms = Math.max(1e-3, params.Ms);
  const Aex = Math.max(0, params.Aex);
  const d_m = Math.max(0.5, params.d_nm) * 1e-9;
  const n = Math.max(0, Math.round(subband));

  const mu0Ms = MU0 * Ms;
  const alphaEx = (2 * Aex) / (MU0 * Ms * Ms); // m^2

  const kz = kzRadPerUm * 1e6;
  const ky = kyRadPerUm * 1e6;
  const k2 = kz * kz + ky * ky;
  const k = Math.sqrt(k2);
  const k2Ex = evalEffectiveExchangeK2(kz, ky, params.fdmCellSizeNm);

  const { kappaSq_m2, Pnn } = evalRadoWeertmanModeAndPnn(
    k,
    d_m,
    n,
    params.pinningMode ?? "unpinned",
    params.Ks_surf_mJpm2 ?? 0,
    Aex,
  );
  const kTot2 = k2Ex + kappaSq_m2;
  const wM = gammaGHzPerT * mu0Ms;
  const exTerm = wM * alphaEx * kTot2;

  const { thetaMRad: thetaM, hTheta_T, hPhi_T } = resolveEffectiveEquilibrium(params, regime);

  // Unified Kalinikos–Slavin Eq. (45) from exact Smit–Beljers tangent Hessian (h_theta, h_phi):
  //   F_tt = gamma * h_theta + w_M alpha_ex (k^2 + kappa^2) + w_M P_nn (sin^2 theta_M cos^2 phi - cos^2 theta_M)
  //   F_pp = gamma * h_phi   + w_M alpha_ex (k^2 + kappa^2) + w_M P_nn sin^2 phi
  //   F_tp = -w_M P_nn sin(theta_M) sin(phi) cos(phi)
  // At k = 0 (P_00 = 0, kappa_0 = 0): reduces IDENTICALLY to f = gamma * sqrt(h_theta * h_phi)!
  // At saturated OOP (theta_M = pi/2, B_k = 0): F_tt*F_pp - F_tp^2 = Om * (Om + w_M * P_nn) (strictly isotropic)!
  const cosM = Math.cos(thetaM);
  const sinM = Math.sin(thetaM);
  const cos2M = cosM * cosM;
  const sin2M = sinM * sinM;
  const cosPhi = k > 1e-12 ? kz / k : 1;
  const sinPhi = k > 1e-12 ? ky / k : 0;
  const cos2Phi = k2 > 1e-18 ? (kz * kz) / k2 : 0;
  const sin2Phi = k2 > 1e-18 ? (ky * ky) / k2 : 0;

  const Ftt = gammaGHzPerT * hTheta_T + exTerm + wM * Pnn * (sin2M * cos2Phi - cos2M);
  const Fpp = gammaGHzPerT * hPhi_T + exTerm + wM * Pnn * sin2Phi;
  const Ftp = -wM * Pnn * sinM * sinPhi * cosPhi;

  const det = Ftt * Fpp - Ftp * Ftp;
  const fBare = det > 0 ? Math.sqrt(det) : 0;
  const ellipticity =
    fBare > 1e-9 ? Math.max(1.0, (Ftt + Fpp) / (2 * fBare)) : 1.0;

  const dmiShift = evalDmiShiftGHz(kz, ky, Ms, gammaGHzPerT, cosM, params);
  const freqGHz = Math.max(0, fBare + dmiShift);

  return { freqGHz, ellipticity };
}

/**
 * Unified spin-wave dispersion frequency evaluator dispatching across all 6 analytical models
 * (`ks_diagonal`, `ks_matrix`, `damon_eshbach`, `herring_kittel`, `exchange_only`, `saf_bilayer`).
 *
 * When `subbandOffset` is omitted (`0`), evaluates the user's selected primary subband (`params.subbandIndex`
 * or SAF `branch`); when `subbandOffset === 1`, evaluates the secondary comparison branch
 * (PSSW `n + 1` or SAF optical/acoustic twin).
 */
export function evalDispersionFreqGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  subbandOffset = 0,
  regime?: DispersionRegime,
): number {
  const effectiveRegime = regime ?? params.regime ?? "dipolar_saddle";
  const model = params.model ?? "ks_diagonal";
  const baseN = Math.max(0, Math.round(params.subbandIndex ?? 0));
  const targetN = baseN + Math.max(0, Math.round(subbandOffset));

  switch (model) {
    case "ks_matrix": {
      const branches = evalKalinikosSlavinMatrixBranchesGHz(
        kzRadPerUm,
        kyRadPerUm,
        params,
        effectiveRegime,
      );
      const idx = Math.min(branches.length - 1, targetN);
      return branches[idx] ?? 0;
    }
    case "damon_eshbach":
      return evalDamonEshbachGHz(kzRadPerUm, kyRadPerUm, params, targetN, effectiveRegime);
    case "herring_kittel":
      return evalHerringKittelGHz(kzRadPerUm, kyRadPerUm, params, effectiveRegime);
    case "exchange_only":
      return evalExchangeOnlyGHz(kzRadPerUm, kyRadPerUm, params, targetN, effectiveRegime);
    case "saf_bilayer": {
      const { acousticGHz, opticalGHz } = evalSafBilayerBranchesGHz(kzRadPerUm, kyRadPerUm, params);
      const primaryIsOptical = params.saf?.branch === "optical";
      const wantOptical = subbandOffset === 0 ? primaryIsOptical : !primaryIsOptical;
      return wantOptical ? opticalGHz : acousticGHz;
    }
    case "ks_diagonal":
    default:
      return evalKalinikosSlavinDiagonalGHz(kzRadPerUm, kyRadPerUm, params, targetN, effectiveRegime);
  }
}

/**
 * Evaluates exact branch-consistent LLG ellipticity factor `epsilon(k) >= 1` for damping /
 * decay length `L_dec`, matched to the active model's own tangent Hessian or symplectic eigenvector.
 */
export function evalModeEllipticity(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  subbandOffset = 0,
  regime?: DispersionRegime,
): number {
  const effectiveRegime = regime ?? params.regime ?? "dipolar_saddle";
  const model = params.model ?? "ks_diagonal";
  const baseN = Math.max(0, Math.round(params.subbandIndex ?? 0));
  const targetN = baseN + Math.max(0, Math.round(subbandOffset));

  switch (model) {
    case "exchange_only":
      return 1.0;
    case "herring_kittel":
      return evalHerringKittelWithEllipticity(kzRadPerUm, kyRadPerUm, params, effectiveRegime)
        .ellipticity;
    case "ks_matrix": {
      const branches = evalKalinikosSlavinMatrixBranchesWithEllipticity(
        kzRadPerUm,
        kyRadPerUm,
        params,
        effectiveRegime,
      );
      const idx = Math.min(branches.length - 1, targetN);
      return branches[idx]?.ellipticity ?? 1.0;
    }
    case "saf_bilayer": {
      const res = evalSafBilayerBranchesGHz(kzRadPerUm, kyRadPerUm, params);
      const primaryIsOptical = params.saf?.branch === "optical";
      const wantOptical = subbandOffset === 0 ? primaryIsOptical : !primaryIsOptical;
      return wantOptical ? res.opticalEllipticity : res.acousticEllipticity;
    }
    case "damon_eshbach": {
      // Pure magnetostatic (A_ex = 0) multi-mode eigenvector ellipticity (matches Walker mode exactly)
      const msBranches = evalKalinikosSlavinMatrixBranchesWithEllipticity(
        kzRadPerUm,
        kyRadPerUm,
        { ...params, Aex: 0, matrixModeCount: 4 },
        effectiveRegime,
      );
      if (msBranches.length === 0) return 1.0;
      const targetFreq = evalDamonEshbachGHz(kzRadPerUm, kyRadPerUm, params, targetN, effectiveRegime);
      let best = msBranches[0]!;
      let bestErr = Math.abs(best.freqGHz - targetFreq);
      for (let i = 1; i < msBranches.length; i++) {
        const err = Math.abs(msBranches[i]!.freqGHz - targetFreq);
        if (err < bestErr) {
          bestErr = err;
          best = msBranches[i]!;
        }
      }
      return best.ellipticity;
    }
    case "ks_diagonal":
    default:
      return evalKalinikosSlavinDiagonalWithEllipticity(
        kzRadPerUm,
        kyRadPerUm,
        params,
        targetN,
        effectiveRegime,
      ).ellipticity;
  }
}

/**
 * Backward-compatible alias for `evalDispersionFreqGHz` (defaults to Kalinikos–Slavin diagonal
 * when `params.model` is omitted).
 */
export function evalKalinikosSlavinFreqGHz(
  kzRadPerUm: number,
  kyRadPerUm: number,
  params: MagnonicsMaterialParams,
  subband = 0,
  regime?: DispersionRegime,
): number {
  return evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm, params, subband, regime);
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
  const f00 = evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm, params, subband, effectiveRegime);
  const fp0 = evalDispersionFreqGHz(kzRadPerUm + h, kyRadPerUm, params, subband, effectiveRegime);
  const fm0 = evalDispersionFreqGHz(kzRadPerUm - h, kyRadPerUm, params, subband, effectiveRegime);
  const f0p = evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm + h, params, subband, effectiveRegime);
  const f0m = evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm - h, params, subband, effectiveRegime);
  const fpp = evalDispersionFreqGHz(kzRadPerUm + h, kyRadPerUm + h, params, subband, effectiveRegime);
  const fpm = evalDispersionFreqGHz(kzRadPerUm + h, kyRadPerUm - h, params, subband, effectiveRegime);
  const fmp = evalDispersionFreqGHz(kzRadPerUm - h, kyRadPerUm + h, params, subband, effectiveRegime);
  const fmm = evalDispersionFreqGHz(kzRadPerUm - h, kyRadPerUm - h, params, subband, effectiveRegime);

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
  const f0 = evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm, params, subband, effectiveRegime);

  const dfDkz =
    Math.abs(kzRadPerUm) < h
      ? kzRadPerUm >= 0
        ? (evalDispersionFreqGHz(kzRadPerUm + h, kyRadPerUm, params, subband, effectiveRegime) - f0) / h
        : (f0 - evalDispersionFreqGHz(kzRadPerUm - h, kyRadPerUm, params, subband, effectiveRegime)) / h
      : (evalDispersionFreqGHz(kzRadPerUm + h, kyRadPerUm, params, subband, effectiveRegime) -
          evalDispersionFreqGHz(kzRadPerUm - h, kyRadPerUm, params, subband, effectiveRegime)) /
        (2 * h);

  const dfDky =
    Math.abs(kyRadPerUm) < h
      ? kyRadPerUm >= 0
        ? (evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm + h, params, subband, effectiveRegime) - f0) / h
        : (f0 - evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm - h, params, subband, effectiveRegime)) / h
      : (evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm + h, params, subband, effectiveRegime) -
          evalDispersionFreqGHz(kzRadPerUm, kyRadPerUm - h, params, subband, effectiveRegime)) /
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
 * Builds a 2D dispersion grid f(k_z, k_y) over the requested regime, model, and resolution.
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

  const isMatrix = params.model === "ks_matrix";
  const isSaf = params.model === "saf_bilayer";
  const baseN = Math.max(0, Math.round(params.subbandIndex ?? 0));

  for (let j = 0; j < nKy; j++) {
    const ky = kyAxis[j]!;
    const rowOffset = j * nKz;
    for (let i = 0; i < nKz; i++) {
      const kz = kzAxis[i]!;
      let f0: number;
      let f1 = Number.NaN;
      if (isMatrix) {
        const branches = evalKalinikosSlavinMatrixBranchesGHz(kz, ky, params, regime);
        f0 = branches[Math.min(branches.length - 1, baseN)] ?? 0.05;
        if (psswFreqGHz) {
          f1 = branches[Math.min(branches.length - 1, baseN + 1)] ?? f0;
        }
      } else if (isSaf) {
        const { acousticGHz, opticalGHz } = evalSafBilayerBranchesGHz(kz, ky, params);
        const primaryOptical = params.saf?.branch === "optical";
        f0 = primaryOptical ? opticalGHz : acousticGHz;
        if (psswFreqGHz) {
          f1 = primaryOptical ? acousticGHz : opticalGHz;
        }
      } else {
        f0 = evalDispersionFreqGHz(kz, ky, params, 0, regime);
        if (psswFreqGHz) {
          f1 = evalDispersionFreqGHz(kz, ky, params, 1, regime);
        }
      }
      freqGHz[rowOffset + i] = f0;
      if (f0 < fMin) fMin = f0;
      if (f0 > fMax) fMax = f0;
      if (psswFreqGHz) {
        psswFreqGHz[rowOffset + i] = f1;
        if (f1 < fMin) fMin = f1;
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

  const canZLo = kz - hz >= grid.kzMinRadPerUm - 1e-12;
  const canZHi = kz + hz <= grid.kzMaxRadPerUm + 1e-12;
  const canYLo = ky - hy >= grid.kyMinRadPerUm - 1e-12;
  const canYHi = ky + hy <= grid.kyMaxRadPerUm + 1e-12;

  const fz =
    canZLo && canZHi
      ? (fp0 - fm0) / (2 * hz)
      : canZHi
        ? (fp0 - f00) / hz
        : (f00 - fm0) / hz;
  const fy =
    canYLo && canYHi
      ? (f0p - f0m) / (2 * hy)
      : canYHi
        ? (f0p - f00) / hy
        : (f00 - f0m) / hy;
  const fzz = (fp0 - 2 * f00 + fm0) / (hz * hz);
  const fyy = (f0p - 2 * f00 + f0m) / (hy * hy);
  const fzy = (fpp - fpm - fmp + fmm) / (4 * hz * hy);
  const g2 = fz * fz + fy * fy;
  const kappa = g2 < 1e-12 ? 0 : (fzz * fy * fy - 2 * fzy * fz * fy + fyy * fz * fz) / Math.pow(g2, 1.5);
  return { dfDkz: fz, dfDky: fy, kappa };
}

/**
 * Evaluates dispersion frequency, group velocity `v_g`, phase velocity `v_p`, walk-off angle `psi`,
 * and IFC curvature `kappa_IFC` on the ACTIVE 2D grid (differentiating the simulated grid numerically
 * in physical `(k_z, k_y)` coordinates whenever `grid.isAnalytic === false`).
 */
export function evalGridGradAndVg(
  grid: DispersionGrid2D,
  kzRadPerUm: number,
  kyRadPerUm: number,
): DispersionGradAndVg {
  if (grid.isAnalytic) {
    return evalDispersionGradAndVg(kzRadPerUm, kyRadPerUm, grid.params, grid.regime, 0);
  }
  const freqGHz = sampleGridBilinear(grid, kzRadPerUm, kyRadPerUm, false);
  const { dfDkz, dfDky, kappa } = evalGridGradAndCurvature(grid, kzRadPerUm, kyRadPerUm);
  const vgZ = 2 * Math.PI * dfDkz;
  const vgY = 2 * Math.PI * dfDky;
  const vgMag = Math.hypot(vgZ, vgY);
  const kMag = Math.hypot(kzRadPerUm, kyRadPerUm);
  const vp = kMag > 1e-9 && Number.isFinite(freqGHz) ? (2 * Math.PI * freqGHz) / kMag : 0;
  let walkoffRad = 0;
  if (kMag > 1e-9 && vgMag > 1e-9) {
    const dot = (kzRadPerUm * vgZ + kyRadPerUm * vgY) / (kMag * vgMag);
    const cross = (kzRadPerUm * vgY - kyRadPerUm * vgZ) / (kMag * vgMag);
    walkoffRad = Math.atan2(cross, dot);
  }
  return {
    freqGHz,
    dfDkzGHzPerRadPerUm: dfDkz,
    dfDkyGHzPerRadPerUm: dfDky,
    vgZKmPerS: vgZ,
    vgYKmPerS: vgY,
    vgMagKmPerS: vgMag,
    vpKmPerS: vp,
    walkoffRad,
    walkoffDeg: (walkoffRad * 180) / Math.PI,
    kappaIfc: kappa,
  };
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
 * dispersion grid and estimates the effective interfacial DMI constant D_int (in mJ/m^2) from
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
            ? evalDispersionFreqGHz(-kz, -ky, grid.params, 0, grid.regime)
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
 * Extracts a 1D dispersion cut f(k), directional group velocity (both magnitude |v_g| and
 * signed v_g along path tangent), exact mode ellipticity epsilon(k), and propagation decay
 * length L_dec(k) (um) along DE, BV, arbitrary angle theta_k, or BZ path Gamma -> X -> M -> Gamma.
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
  const vgSignedKmPerS: number[] = new Array(M);
  const ellipticity: number[] = new Array(M);
  const lDecUm: number[] = new Array(M);

  const evalF = (kz: number, ky: number, subband = 0): number =>
    grid.isAnalytic
      ? evalDispersionFreqGHz(kz, ky, grid.params, subband, grid.regime)
      : sampleGridBilinear(grid, kz, ky, subband > 0);

  const hStep = Math.max(0.05, kSpan * 0.015);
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

    // Directional derivative along path tangent using one-sided step near k=0 cusp
    const kMag = Math.hypot(kz, ky);
    const dkz = dirZ * hStep;
    const dky = dirY * hStep;
    let signedDfDs: number;
    if (kMag < hStep * 1.5) {
      const outwardSign = kz * dirZ + ky * dirY < -1e-12 ? -1 : 1;
      signedDfDs =
        (outwardSign * (evalF(kz + outwardSign * dkz, ky + outwardSign * dky, 0) - f0)) / hStep;
    } else {
      signedDfDs = (evalF(kz + dkz, ky + dky, 0) - evalF(kz - dkz, ky - dky, 0)) / (2 * hStep);
    }

    const vgSigned = 2 * Math.PI * signedDfDs; // km/s (negative when phase & group velocities oppose!)
    const vgAbs = Math.abs(vgSigned);
    const epsK = grid.isAnalytic
      ? evalModeEllipticity(kz, ky, grid.params, 0, grid.regime)
      : Number.NaN;
    const lDec =
      Number.isFinite(epsK) && Number.isFinite(f0) && f0 > 1e-6
        ? vgAbs / Math.max(1e-4, 2 * Math.PI * alpha * epsK * f0)
        : Number.NaN;

    k[i] = sCoord;
    kzRadPerUm[i] = kz;
    kyRadPerUm[i] = ky;
    fGHz[i] = f0;
    if (psswFGHz) psswFGHz[i] = f1;
    vgKmPerS[i] = vgAbs;
    vgSignedKmPerS[i] = vgSigned;
    ellipticity[i] = epsK;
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
    vgSignedKmPerS,
    ellipticity,
    lDecUm,
    hasExactEllipticity: grid.isAnalytic,
    highSymmetryLabels,
  };
}

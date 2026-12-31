/**
 * Pure TypeScript view-model, DerivedDataset adapter, Decision 2B ANALYTIC MODEL
 * orchestration, Review Focus #4 click handler, and Z-sorted Canvas2D 3D projector
 * for the `analysis.dispersion` Mauve Analyze Studio plugin.
 *
 * Strictly zero cross-plugin imports, zero WebGL, zero raw hex/rgb literals,
 * and zero Math.min/max(...arr) spreads.
 */

import {
  buildDerivedDatasetOwnerKey,
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
  type ActiveResultFieldRef,
  type AnalysisContextStore,
  type AnalysisSource,
  type DerivedDataset,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { defaultWavevectorAngleDeg } from "@/shared/domain/analysis/stage2SignalPipeline";
import type { ControlRoomApiTargetLike } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  computeBlochPathCoordinatesRadPerUm,
  type WavevectorAxisLabel,
  type WavevectorCoordinateKind,
} from "@/shared/domain/analysis/eigenWavevector";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import type { SelectedFourierMode } from "./dispersionStore";
import {
  buildDispersionGrid2D,
  computeNonReciprocityShift,
  createDispersionGrid2DFromData,
  DEFAULT_GAMMA_GHZ_PER_T,
  DEFAULT_PERMALLOY_PARAMS,
  DEFAULT_SAF_PARAMS,
  MU0,
  detectCaustics,
  evalDispersionFreqGHz,
  evalGridGradAndVg,
  extractDispersionPath1D,
  extractIsoFrequencyContours,
  getDispersionModelMetadata,
  getDispersionRegimeConfig,
  solveSafEquilibriumAngles,
  solveSmitBeljersEquilibrium,
  type CausticDetectionResult,
  type DispersionGradAndVg,
  type DispersionGrid2D,
  type DispersionModelId,
  type DispersionModelMetadata,
  type DispersionPath1DResult,
  type DispersionPathKind,
  type DispersionRegime,
  type IsoFrequencyContourLevel,
  type MagnonicsMaterialParams,
  type NonReciprocityShiftResult,
  type SafBilayerParams,
  type SafEquilibriumState,
  type SmitBeljersEquilibrium,
  type SurfacePinningMode,
} from "@/shared/domain/analysis/magnonicsPhysics";
import type {
  TrajectoryModeSlice2D,
  TrajectoryPostprocessResult,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type DispersionUiRegime = "dipolar_de_bv" | "exchange_wide" | "oop_fvmsw";
export type DispersionMaterialPresetId = "permalloy" | "yig" | "cofeb" | "cofeb_sp4" | "saf_cofeb_ru";
export type WaveguideHintMode = "auto_demag" | "custom";

export interface DispersionMaterialConfig extends MagnonicsMaterialParams {
  model: DispersionModelId;
  /** External field polar angle from film plane in degrees (0 = in-plane, 90 = out-of-plane). */
  theta_H_deg: number;
  /** In-plane azimuth of the uniform reference magnetization in laboratory XY. */
  referenceAzimuthDeg?: number | null;
  Hk_inplane_mT: number;
  Ku_perp_kJpm3: number;
  D_bulk_mJpm2: number;
  pinningMode: SurfacePinningMode;
  Ks_surf_mJpm2: number;
  subbandIndex: number;
  matrixModeCount: number;
  /** Optional finite lateral waveguide width w in nm (null / <= 0 = infinite film). */
  waveguideWidthNm: number | null;
  /** Internal static field source for confined waveguides ("auto_demag" or user "custom" mT). */
  waveguideHintMode: WaveguideHintMode;
  /** Explicit internal static field mu_0 H_int in mT when waveguideHintMode === "custom". */
  waveguideHint_mT: number | null;
  saf: SafBilayerParams;
}

export const DEFAULT_DISPERSION_MATERIAL: Readonly<DispersionMaterialConfig> = Object.freeze({
  ...DEFAULT_PERMALLOY_PARAMS,
  model: "ks_diagonal",
  gamma: DEFAULT_GAMMA_GHZ_PER_T,
  theta_H_deg: 0,
  referenceAzimuthDeg: null,
  Hk_inplane_mT: 0,
  Ku_perp_kJpm3: 0,
  D_bulk_mJpm2: 0,
  pinningMode: "unpinned",
  Ks_surf_mJpm2: 0,
  subbandIndex: 0,
  matrixModeCount: 4,
  waveguideWidthNm: null,
  waveguideHintMode: "auto_demag",
  waveguideHint_mT: null,
  fdmCellSizeNm: undefined,
  saf: { ...DEFAULT_SAF_PARAMS },
});

export interface DispersionMaterialPreset {
  readonly id: DispersionMaterialPresetId;
  readonly label: string;
  readonly description: string;
  readonly patch: Partial<DispersionMaterialConfig>;
}

export const DISPERSION_MATERIAL_PRESETS: readonly DispersionMaterialPreset[] = Object.freeze([
  {
    id: "permalloy",
    label: "Permalloy (Ni₈₀Fe₂₀) — 50 nm",
    description: "Standard metallic thin film: M_s=800 kA/m, A_ex=13 pJ/m, α=0.008",
    patch: {
      Ms: 800e3,
      Aex: 13e-12,
      gamma: DEFAULT_GAMMA_GHZ_PER_T,
      H0_mT: 220,
      d_nm: 50,
      D_int_mJpm2: 0,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 0,
      Ku_perp_kJpm3: 0,
      alpha: 0.008,
    },
  },
  {
    id: "yig",
    label: "YIG (Y₃Fe₅O₁₂) — 100 nm",
    description: "Ultra-low damping ferrimagnet: M_s=140 kA/m, A_ex=3.7 pJ/m, α=0.0002",
    patch: {
      Ms: 140e3,
      Aex: 3.7e-12,
      gamma: 28.0,
      H0_mT: 150,
      d_nm: 100,
      D_int_mJpm2: 0,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 0,
      Ku_perp_kJpm3: 0,
      alpha: 0.0002,
    },
  },
  {
    id: "cofeb",
    label: "Pt/CoFeB — 20 nm (Chiral DMI + PMA)",
    description: "Heavy-metal interface with Néel DMI: M_s=1200 kA/m, D_int=1.2 mJ/m², K_u=350 kJ/m³",
    patch: {
      Ms: 1200e3,
      Aex: 15e-12,
      gamma: 29.0,
      H0_mT: 200,
      d_nm: 20,
      D_int_mJpm2: 1.2,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 0,
      Ku_perp_kJpm3: 350,
      alpha: 0.006,
    },
  },
  {
    id: "cofeb_sp4",
    label: "CoFeB 1.7 nm (SP4, 25 mT, PMA)",
    description: "Finite thin film benchmark: M_s=521 kA/m, A_ex=15 pJ/m, K_u1=161.95 kJ/m³, B=25 mT",
    patch: {
      model: "ks_diagonal",
      Ms: 521e3,
      Aex: 15e-12,
      gamma: 28.0033,
      H0_mT: 25,
      theta_H_deg: 0,
      d_nm: 1.7,
      D_int_mJpm2: 0,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 0,
      Ku_perp_kJpm3: 161.95,
      alpha: 0.004,
    },
  },
  {
    id: "saf_cofeb_ru",
    label: "CoFeB(15 nm)/Ru(1 nm)/CoFeB(15 nm) SAF",
    description: "Gallardo (2019) antiferromagnetic bilayer: J₁=−1.5 mJ/m², giant dipolar nonreciprocity",
    patch: {
      model: "saf_bilayer",
      Ms: 1200e3,
      Aex: 15e-12,
      gamma: DEFAULT_GAMMA_GHZ_PER_T,
      H0_mT: 0,
      theta_H_deg: 0,
      d_nm: 15,
      D_int_mJpm2: 0,
      D_bulk_mJpm2: 0,
      Hk_inplane_mT: 5,
      Ku_perp_kJpm3: 0,
      alpha: 0.005,
      saf: { ...DEFAULT_SAF_PARAMS },
    },
  },
]);

export interface Dispersion1DSimulatedPoint {
  readonly kCoordRadPerUm: number;
  /** Laboratory k_x when the producer supplies a full wavevector. */
  readonly kxRadPerUm?: number;
  readonly kzRadPerUm: number;
  readonly kyRadPerUm: number;
  readonly freqGHz: number;
  readonly intensity: number;
}

export interface Dispersion1DHeatmapData {
  readonly kAxisRadPerUm: readonly number[];
  readonly freqAxisGHz: readonly number[];
  /** Row-major `[nK, nF]` normalized spectral weight S(k, f). */
  readonly values: Float64Array;
  readonly nK: number;
  readonly nF: number;
  readonly label: string;
  readonly axisAngleDeg?: number;
}

export interface DispersionSelectedPoint {
  readonly kzRadPerUm: number;
  readonly kyRadPerUm: number;
  readonly freqGHz: number;
  readonly isAnalyticOnly: boolean;
  readonly grad: DispersionGradAndVg;
}

export interface ResolvedDispersionBundle {
  readonly uiRegime: DispersionUiRegime;
  readonly physicsRegime: DispersionRegime;
  readonly material: DispersionMaterialConfig;
  readonly modelMeta: DispersionModelMetadata;
  readonly equilibrium: SmitBeljersEquilibrium;
  readonly safEquilibrium: SafEquilibriumState | null;
  readonly secondaryBranchLabel: string;
  readonly surfaceGrid: DispersionGrid2D;
  readonly ifcGrid: DispersionGrid2D;
  readonly isAnalyticModel: boolean;
  readonly analyticVisible: boolean;
  readonly provenanceBadge:
    | "ANALYTIC MODEL"
    | "SIMULATED 2D"
    | "ANALYTIC MODEL + 1D SIM"
    | "SIMULATED FEM + MODEL"
    | "SIMULATED BLOCH + MODEL"
    | "SIMULATED FEM FOURIER"
    | "SIMULATED BLOCH"
    | "SIMULATED POINTS"
    | "MODEL HIDDEN";
  readonly provenanceSummary: string;
  readonly activeDerivedDataset: DerivedDataset | null;
  readonly availableDerivedDatasets: readonly DerivedDataset[];
  readonly simulated1DPoints: readonly Dispersion1DSimulatedPoint[];
  readonly simulated1DHeatmap: Dispersion1DHeatmapData | null;
  readonly trajectoryPoints: readonly Dispersion1DSimulatedPoint[];
  readonly trajectoryHeatmap: Dispersion1DHeatmapData | null;
  readonly simulated1DFoldedHeatmap: Dispersion1DHeatmapData | null;
  readonly simulatedIfcSliceValues: Float64Array | null;
  readonly simulatedIfcSliceFrequencyGHz: number | null;
  readonly simulatedModeSlice2D: TrajectoryModeSlice2D | null;
  readonly hasSimulated2DGrid: boolean;
  readonly hasSimulatedFourierSpectrum: boolean;
  readonly simulatedFourierModeCount: number;
  readonly hasSimulatedSpatialMode: boolean;
  readonly fMinGHz: number;
  readonly fMaxGHz: number;
  readonly defaultF0GHz: number;
  readonly fKittelGHz: number;
  readonly contours: readonly IsoFrequencyContourLevel[];
  readonly activeF0Contour: IsoFrequencyContourLevel;
  readonly caustics: CausticDetectionResult;
  readonly nonReciprocity: NonReciprocityShiftResult;
  readonly path1D: DispersionPath1DResult;
}

export const UNICODE_MINUS = "\u2212";
export const THIN_SPACE = "\u2009";

/** Formats a finite number using true Unicode minus (U+2212) and optional thin-space SI unit. */
export function formatScientificNumber(
  value: number,
  decimals = 2,
  unit?: string,
): string {
  if (!Number.isFinite(value)) return "—";
  const rounded = Math.abs(value) < Math.pow(10, -(decimals + 1)) ? 0 : value;
  const formatted = rounded.toFixed(decimals).replace(/^-/, UNICODE_MINUS);
  return unit ? `${formatted}${THIN_SPACE}${unit}` : formatted;
}

export function toPhysicsDispersionRegime(
  uiRegime: DispersionUiRegime,
  thetaHDeg = 0,
): DispersionRegime {
  // Continuous Smit–Beljers tilt handles oblique 0° < theta_H < 89.5° without artificial jumps;
  // pure OOP FVMSW activates when explicitly selected or at theta_H >= 89.5°.
  if (uiRegime === "oop_fvmsw" || thetaHDeg >= 89.5) {
    return "oop_fvmsw";
  }
  if (uiRegime === "exchange_wide") {
    return "exchange_wide";
  }
  return "dipolar_saddle";
}

export function regimeDisplayLabel(uiRegime: DispersionUiRegime): string {
  if (uiRegime === "exchange_wide") return "Exchange Wide";
  if (uiRegime === "oop_fvmsw") return "OOP FVMSW";
  return "Dipolar DE/BV";
}

/**
 * Maps a normalized value `t` in `[0, 1]` to a smooth perceptually ordered HSL color string
 * (deep indigo -> teal -> amber) using pure HSL CSS color syntax.
 */
export function scientificSurfaceHsl(t: number, alpha = 0.92, theme: "dark" | "light" = "dark"): string {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
  // Sweep hue from 252 deg (indigo/mauve) through 190 deg (teal) to 36 deg (amber/peach)
  const hue = (258 - clamped * 216 + 360) % 360;
  const sat = theme === "light" ? 68 + clamped * 16 : 64 + clamped * 20;
  const light =
    theme === "light"
      ? 36 + clamped * 28
      : 28 + clamped * 40;
  return `hsl(${hue.toFixed(1)}deg ${sat.toFixed(1)}% ${light.toFixed(1)}% / ${alpha.toFixed(2)})`;
}

/**
 * Fast RGB conversion matching `scientificSurfaceHsl` for offscreen Canvas2D ImageData rasterization.
 */
export function scientificSurfaceRgb(
  t: number,
  theme: "dark" | "light" = "dark",
): [number, number, number] {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
  const h = ((258 - clamped * 216 + 360) % 360) / 360;
  const s = (theme === "light" ? 68 + clamped * 16 : 64 + clamped * 20) / 100;
  const l = (theme === "light" ? 36 + clamped * 28 : 28 + clamped * 40) / 100;
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;
  const hue2rgb = (tt: number): number => {
    let x = tt;
    if (x < 0) x += 1;
    if (x > 1) x -= 1;
    if (x < 1 / 6) return p + (q - p) * 6 * x;
    if (x < 1 / 2) return q;
    if (x < 2 / 3) return p + (q - p) * (2 / 3 - x) * 6;
    return p;
  };
  return [
    Math.round(hue2rgb(h + 1 / 3) * 255),
    Math.round(hue2rgb(h) * 255),
    Math.round(hue2rgb(h - 1 / 3) * 255),
  ];
}

export interface SkfHeatmapViewRange {
  readonly kMin: number;
  readonly kMax: number;
  readonly fMin: number;
  readonly fMax: number;
}

export function fullSkfHeatmapRange(heatmap: Dispersion1DHeatmapData): SkfHeatmapViewRange {
  const kMin = heatmap.kAxisRadPerUm[0] ?? -1;
  const kMax = heatmap.kAxisRadPerUm[heatmap.nK - 1] ?? 1;
  const fMin = heatmap.freqAxisGHz[0] ?? 0;
  const fMax = heatmap.freqAxisGHz[heatmap.nF - 1] ?? 1;
  return {
    kMin: Math.min(kMin, kMax),
    kMax: Math.max(kMin, kMax),
    fMin: Math.min(fMin, fMax),
    fMax: Math.max(fMin, fMax),
  };
}

export function isSkfRangeZoomed(
  view: SkfHeatmapViewRange,
  full: SkfHeatmapViewRange,
): boolean {
  const kFull = Math.max(1e-9, full.kMax - full.kMin);
  const fFull = Math.max(1e-9, full.fMax - full.fMin);
  return (
    view.kMax - view.kMin < kFull * 0.995 ||
    view.fMax - view.fMin < fFull * 0.995 ||
    Math.abs(view.kMin - full.kMin) > kFull * 0.002 ||
    Math.abs(view.fMin - full.fMin) > fFull * 0.002
  );
}

/**
 * Computes a tight view window around active S(k, f) dispersion signal (above `minNormalizedPower`,
 * default 0.005 ≈ −23 dB relative to peak), padded comfortably and clamped inside the full extent.
 */
export function computeSkfSignalFitRange(
  heatmap: Dispersion1DHeatmapData,
  minNormalizedPower = 0.005,
  padFraction = 0.22,
): SkfHeatmapViewRange {
  const full = fullSkfHeatmapRange(heatmap);
  const { nK, nF, values, kAxisRadPerUm, freqAxisGHz } = heatmap;
  if (nK < 2 || nF < 2) return full;

  let kLo = Infinity;
  let kHi = -Infinity;
  let fLo = Infinity;
  let fHi = -Infinity;
  let found = 0;

  for (let ik = 0; ik < nK; ik++) {
    const kVal = kAxisRadPerUm[ik]!;
    for (let jf = 0; jf < nF; jf++) {
      const v = values[ik * nF + jf] ?? 0;
      if (v >= minNormalizedPower) {
        const fVal = freqAxisGHz[jf]!;
        if (kVal < kLo) kLo = kVal;
        if (kVal > kHi) kHi = kVal;
        if (fVal < fLo) fLo = fVal;
        if (fVal > fHi) fHi = fVal;
        found++;
      }
    }
  }

  if (found < 4 || !Number.isFinite(kLo) || !Number.isFinite(fLo)) {
    return full;
  }

  // Keep symmetric ±k framing when signal spans both negative and positive wavevectors
  if (kLo < 0 && kHi > 0) {
    const absMax = Math.max(Math.abs(kLo), Math.abs(kHi));
    const paddedAbs = absMax * (1 + padFraction);
    kLo = -paddedAbs;
    kHi = paddedAbs;
  } else {
    const kSpan = Math.max(1e-3, kHi - kLo);
    kLo -= kSpan * padFraction;
    kHi += kSpan * padFraction;
  }

  const fSpan = Math.max(0.5, fHi - fLo);
  // Show down to 0 GHz if signal starts close to DC, otherwise pad nicely below fLo
  const paddedFLo = fLo <= fSpan * 0.45 ? full.fMin : fLo - fSpan * (padFraction * 0.9);
  const paddedFHi = fHi + fSpan * (padFraction * 0.75);

  const clampedKMin = Math.max(full.kMin, kLo);
  const clampedKMax = Math.min(full.kMax, kHi);
  const clampedFMin = Math.max(full.fMin, paddedFLo);
  const clampedFMax = Math.min(full.fMax, paddedFHi);

  const fullKSpan = Math.max(1e-9, full.kMax - full.kMin);
  const fullFSpan = Math.max(1e-9, full.fMax - full.fMin);

  if (clampedKMax - clampedKMin < fullKSpan * 0.02 || clampedFMax - clampedFMin < fullFSpan * 0.02) {
    return full;
  }

  return {
    kMin: clampedKMin,
    kMax: clampedKMax,
    fMin: clampedFMin,
    fMax: clampedFMax,
  };
}

export function zoomSkfViewRange(
  view: SkfHeatmapViewRange,
  full: SkfHeatmapViewRange,
  anchorK: number,
  anchorF: number,
  factorK: number,
  factorF: number,
): SkfHeatmapViewRange {
  const fullK = Math.max(1e-9, full.kMax - full.kMin);
  const fullF = Math.max(1e-9, full.fMax - full.fMin);
  const curK = Math.max(1e-9, view.kMax - view.kMin);
  const curF = Math.max(1e-9, view.fMax - view.fMin);

  const nextK = Math.max(fullK * 0.015, Math.min(fullK, curK * factorK));
  const nextF = Math.max(fullF * 0.015, Math.min(fullF, curF * factorF));

  const uAnchor = Math.max(0, Math.min(1, (anchorK - view.kMin) / curK));
  const vAnchor = Math.max(0, Math.min(1, (anchorF - view.fMin) / curF));

  let kMin = anchorK - uAnchor * nextK;
  let kMax = kMin + nextK;
  if (kMin < full.kMin) {
    kMin = full.kMin;
    kMax = Math.min(full.kMax, kMin + nextK);
  } else if (kMax > full.kMax) {
    kMax = full.kMax;
    kMin = Math.max(full.kMin, kMax - nextK);
  }

  let fMin = anchorF - vAnchor * nextF;
  let fMax = fMin + nextF;
  if (fMin < full.fMin) {
    fMin = full.fMin;
    fMax = Math.min(full.fMax, fMin + nextF);
  } else if (fMax > full.fMax) {
    fMax = full.fMax;
    fMin = Math.max(full.fMin, fMax - nextF);
  }

  return { kMin, kMax, fMin, fMax };
}

export function panSkfViewRange(
  view: SkfHeatmapViewRange,
  full: SkfHeatmapViewRange,
  deltaK: number,
  deltaF: number,
): SkfHeatmapViewRange {
  const spanK = view.kMax - view.kMin;
  const spanF = view.fMax - view.fMin;

  let kMin = view.kMin + deltaK;
  let kMax = kMin + spanK;
  if (kMin < full.kMin) {
    kMin = full.kMin;
    kMax = Math.min(full.kMax, kMin + spanK);
  } else if (kMax > full.kMax) {
    kMax = full.kMax;
    kMin = Math.max(full.kMin, kMax - spanK);
  }

  let fMin = view.fMin + deltaF;
  let fMax = fMin + spanF;
  if (fMin < full.fMin) {
    fMin = full.fMin;
    fMax = Math.min(full.fMax, fMin + spanF);
  } else if (fMax > full.fMax) {
    fMax = full.fMax;
    fMin = Math.max(full.fMin, fMax - spanF);
  }

  return { kMin, kMax, fMin, fMax };
}

export function computeNiceTicks(min: number, max: number, targetCount = 5): number[] {
  if (!Number.isFinite(min) || !Number.isFinite(max) || max <= min) {
    return [min];
  }
  const range = max - min;
  const roughStep = range / Math.max(2, targetCount - 1);
  const mag = Math.pow(10, Math.floor(Math.log10(roughStep)));
  const norm = roughStep / mag;
  const niceNorm = norm <= 1.5 ? 1 : norm <= 3 ? 2 : norm <= 7 ? 5 : 10;
  const step = niceNorm * mag;
  const first = Math.ceil((min - step * 1e-6) / step) * step;
  const ticks: number[] = [];
  for (let val = first; val <= max + step * 1e-6 && ticks.length < 16; val += step) {
    const cleaned = Math.abs(val) < step * 1e-6 ? 0 : val;
    ticks.push(cleaned);
  }
  return ticks.length >= 2 ? ticks : [min, 0.5 * (min + max), max];
}

export interface SkfAnalyticCurvePoint {
  readonly kRadPerUm: number;
  readonly freqGHz: number;
}

export interface SkfAnalyticSubbandCurve {
  readonly modeNy: number;
  readonly kPerpRadPerUm: number;
  readonly label: string;
  readonly points: readonly SkfAnalyticCurvePoint[];
}

export interface WaveguideConfinementInfo {
  readonly active: boolean;
  readonly widthNm: number | null;
  readonly effectiveWidthNm: number | null;
  /** Static strip-center demagnetizing field mu_0 H_demag (mT, <= 0 for transversely magnetized DE strip). */
  readonly demagField_mT: number;
  /** Effective internal static field mu_0 H_int (mT) used by the analytical dispersion model. */
  readonly internalField_mT: number;
  /** Fundamental transverse quantized wavevector k_perp,0 = pi / w_eff (rad/um), or 0 for infinite film. */
  readonly kPerpFundamentalRadPerUm: number;
  readonly effectiveMaterial: DispersionMaterialConfig;
}

/**
 * Resolves 2D rectangular waveguide confinement parameters (Guslienko dipolar pinning effective
 * width w_eff, transverse strip-center static demagnetizing field mu_0 H_demag = -(2/pi) mu_0 M_s
 * arctan(d/w) for DE geometry, and effective internal bias field mu_0 H_int).
 */
export function resolveWaveguideConfinement(
  material: DispersionMaterialConfig,
  pathKind: DispersionPathKind,
): WaveguideConfinementInfo {
  const rawW = material.waveguideWidthNm;
  if (rawW == null || !Number.isFinite(rawW) || rawW <= 0) {
    return {
      active: false,
      widthNm: null,
      effectiveWidthNm: null,
      demagField_mT: 0,
      internalField_mT: material.H0_mT,
      kPerpFundamentalRadPerUm: 0,
      effectiveMaterial: material,
    };
  }

  const widthNm = Math.max(5, rawW);
  const dNm = Math.max(0.5, material.d_nm);
  const isLongitudinalBv = pathKind === "bv";

  let effectiveWidthNm = widthNm;
  let demagField_mT = 0;

  if (!isLongitudinalBv) {
    const p = dNm / widthNm;
    // Exact center static demagnetizing field of a thin rectangular strip magnetized along width w:
    // mu_0 H_demag(y=0) = -(2 / pi) * mu_0 * M_s * atan(d / w)
    demagField_mT = -(2 / Math.PI) * (MU0 * Math.max(0, material.Ms) * 1e3) * Math.atan(p);
    // Guslienko et al. (PRB 66, 132402, 2002) dipolar pinning effective width for thin strips (p < 0.4)
    if (p > 1e-4 && p < 0.4) {
      const denom = p * (1 - 2 * Math.log(p));
      if (denom > 1e-6) {
        const dPin = (2 * Math.PI) / denom;
        effectiveWidthNm = widthNm * (1 + 2 / dPin);
      }
    }
  }

  const internalField_mT =
    material.waveguideHintMode === "custom" &&
    material.waveguideHint_mT != null &&
    Number.isFinite(material.waveguideHint_mT)
      ? Math.max(0, material.waveguideHint_mT)
      : Math.max(0, material.H0_mT + demagField_mT);

  const kPerpFundamentalRadPerUm = Math.PI / (effectiveWidthNm * 1e-3);
  const effectiveMaterial: DispersionMaterialConfig = {
    ...material,
    H0_mT: internalField_mT,
  };

  return {
    active: true,
    widthNm,
    effectiveWidthNm,
    demagField_mT,
    internalField_mT,
    kPerpFundamentalRadPerUm,
    effectiveMaterial,
  };
}

export interface SkfAnalyticOverlayCurves {
  readonly primaryLabel: string;
  readonly primaryPoints: readonly SkfAnalyticCurvePoint[];
  readonly primaryVgSignedKmPerS: readonly number[];
  readonly secondaryLabel: string | null;
  readonly secondaryPoints: readonly SkfAnalyticCurvePoint[];
  readonly transverseSubbands: readonly SkfAnalyticSubbandCurve[];
  readonly comparisonLabel: string | null;
  readonly comparisonPoints: readonly SkfAnalyticCurvePoint[];
  readonly waveguide: WaveguideConfinementInfo;
  readonly fKittelGHz: number;
  readonly fWaveguideCutoffGHz: number | null;
}

/**
 * Evaluates analytical spin-wave dispersion curves (primary model along the selected cut with
 * optional 2D rectangular waveguide confinement w & B_int, transverse waveguide subbands n_y = 2, 4,
 * optional PSSW / hybridized / SAF companion branch, optional orthogonal BV/DE reference,
 * and exact k=0 Kittel FMR frequency) directly across the visible heatmap k-window.
 */
export function evaluateAnalyticOverlayCurvesForSkf(options: {
  readonly kMin: number;
  readonly kMax: number;
  readonly material: DispersionMaterialConfig;
  readonly physicsRegime: DispersionRegime;
  readonly pathKind: DispersionPathKind;
  readonly angleDeg: number;
  readonly modelShortName: string;
  readonly secondaryBranchLabel: string;
  readonly includeSecondary: boolean;
  readonly includeOrthogonalComparison: boolean;
  readonly showTransverseSubbands?: boolean;
  readonly sampleCount?: number;
}): SkfAnalyticOverlayCurves {
  const {
    kMin,
    kMax,
    material,
    physicsRegime,
    pathKind,
    angleDeg,
    modelShortName,
    secondaryBranchLabel,
    includeSecondary,
    includeOrthogonalComparison,
  } = options;
  const count = Math.max(32, Math.min(320, options.sampleCount ?? 180));
  const span = Math.max(1e-6, kMax - kMin);
  const angleRad = (angleDeg * Math.PI) / 180;
  const cosA = Math.cos(angleRad);
  const sinA = Math.sin(angleRad);

  const primaryMode: "de" | "bv" | "angle" =
    pathKind === "bv" ? "bv" : pathKind === "angle" ? "angle" : "de";
  const comparisonMode: "de" | "bv" = primaryMode === "bv" ? "de" : "bv";

  const waveguide = resolveWaveguideConfinement(material, pathKind);
  const activeMat = waveguide.effectiveMaterial;
  const kPerp0 = waveguide.kPerpFundamentalRadPerUm;
  const showTransverseSubbands = waveguide.active && (options.showTransverseSubbands ?? true);

  const evalAlong = (
    k: number,
    mode: "de" | "bv" | "angle",
    subband: number,
    mat: DispersionMaterialConfig,
    kPerp: number,
  ): number => {
    if (mode === "bv") {
      // Propagation along kz || H_0, lateral confinement along ky perp H_0
      return evalDispersionFreqGHz(k, kPerp, mat, subband, physicsRegime);
    }
    if (mode === "angle") {
      return evalDispersionFreqGHz(
        k * cosA - kPerp * sinA,
        k * sinA + kPerp * cosA,
        mat,
        subband,
        physicsRegime,
      );
    }
    // DE (k perp H_0): propagation along ky, lateral confinement along kz || H_0
    return evalDispersionFreqGHz(kPerp, k, mat, subband, physicsRegime);
  };

  const primaryModeTag =
    primaryMode === "de"
      ? "DE ⊥ H"
      : primaryMode === "bv"
        ? "BV ∥ H"
        : `θ=${Math.round(angleDeg)}°`;

  const companionMaterial: DispersionMaterialConfig =
    activeMat.model === "saf_bilayer"
      ? {
          ...activeMat,
          saf: {
            ...activeMat.saf,
            branch: activeMat.saf.branch === "optical" ? "acoustic" : "optical",
          },
        }
      : activeMat;

  const primaryPoints: SkfAnalyticCurvePoint[] = [];
  const secondaryPoints: SkfAnalyticCurvePoint[] = [];
  const comparisonPoints: SkfAnalyticCurvePoint[] = [];
  const subbandOrders = showTransverseSubbands ? [2, 4] : [];
  const subbandBuffers: SkfAnalyticCurvePoint[][] = subbandOrders.map(() => []);

  for (let i = 0; i < count; i++) {
    const k = kMin + (i / (count - 1)) * span;
    const fPrimary = evalAlong(k, primaryMode, 0, activeMat, kPerp0);
    if (Number.isFinite(fPrimary)) {
      primaryPoints.push({ kRadPerUm: k, freqGHz: fPrimary });
    }
    if (includeSecondary) {
      const fSec =
        activeMat.model === "saf_bilayer"
          ? evalAlong(k, primaryMode, 0, companionMaterial, kPerp0)
          : evalAlong(k, primaryMode, 1, activeMat, kPerp0);
      if (Number.isFinite(fSec)) {
        secondaryPoints.push({ kRadPerUm: k, freqGHz: fSec });
      }
    }
    for (let s = 0; s < subbandOrders.length; s++) {
      const ny = subbandOrders[s]!;
      const kPerpM = (ny + 1) * kPerp0;
      const fSub = evalAlong(k, primaryMode, 0, activeMat, kPerpM);
      if (Number.isFinite(fSub)) {
        subbandBuffers[s]!.push({ kRadPerUm: k, freqGHz: fSub });
      }
    }
    if (includeOrthogonalComparison) {
      const fComp = evalAlong(k, comparisonMode, 0, material, 0);
      if (Number.isFinite(fComp)) {
        comparisonPoints.push({ kRadPerUm: k, freqGHz: fComp });
      }
    }
  }

  // Signed group velocity v_g = 2*pi * df/dk (km/s) directly from the primary curve
  const primaryVgSignedKmPerS: number[] = new Array(primaryPoints.length).fill(0);
  for (let i = 0; i < primaryPoints.length; i++) {
    const prev = primaryPoints[Math.max(0, i - 1)]!;
    const next = primaryPoints[Math.min(primaryPoints.length - 1, i + 1)]!;
    const dk = next.kRadPerUm - prev.kRadPerUm;
    primaryVgSignedKmPerS[i] =
      Math.abs(dk) > 1e-9 ? (2 * Math.PI * (next.freqGHz - prev.freqGHz)) / dk : 0;
  }

  const transverseSubbands: SkfAnalyticSubbandCurve[] = subbandOrders.map((ny, s) => ({
    modeNy: ny,
    kPerpRadPerUm: (ny + 1) * kPerp0,
    label: `Waveguide n_y=${ny} (m=${ny + 1})`,
    points: subbandBuffers[s]!,
  }));

  const fKittelGHz = evalDispersionFreqGHz(0, 0, material, 0, physicsRegime);
  const fWaveguideCutoffGHz = waveguide.active
    ? evalAlong(0, primaryMode, 0, activeMat, kPerp0)
    : null;

  const wgSuffix = waveguide.active
    ? `, w=${Math.round(waveguide.widthNm!)} nm`
    : "";

  return {
    primaryLabel: `${modelShortName} (${primaryModeTag}${wgSuffix})`,
    primaryPoints,
    primaryVgSignedKmPerS,
    secondaryLabel: includeSecondary ? secondaryBranchLabel : null,
    secondaryPoints,
    transverseSubbands,
    comparisonLabel: includeOrthogonalComparison
      ? `${modelShortName} (${comparisonMode === "bv" ? "BV ∥ H" : "DE ⊥ H"}, ∞ film)`
      : null,
    comparisonPoints,
    waveguide,
    fKittelGHz,
    fWaveguideCutoffGHz,
  };
}

export interface FilteredSkfRidgeResult {
  readonly points: readonly Dispersion1DSimulatedPoint[];
  readonly totalColumns: number;
  readonly rejectedCount: number;
  readonly artifactFreqsGHz: readonly number[];
}

/**
 * Extracts simulated 1D spin-wave ridge points from a normalized `S(k, f)` heatmap while
 * rejecting low-SNR noise columns and narrow constant-frequency excitation-cutoff / DC Gibbs lines.
 */
export function extractFilteredSkfRidgePoints(options: {
  readonly kAxisRadPerUm: readonly number[];
  readonly freqAxisGHz: readonly number[];
  /** Row-major `[nK, nF]` normalized spectral power in `[0, 1]`. */
  readonly normValues: Float64Array;
  readonly maxRawPower?: number;
  readonly axisAngleDeg?: number;
  /** Minimum normalized peak power in dB relative to global max (default -30 dB; null = unfiltered). */
  readonly snrThresholdDb?: number | null;
  /** Mask narrow constant-frequency artifact bins detected across empty noise columns (default true). */
  readonly suppressCutoffArtifacts?: boolean;
}): FilteredSkfRidgeResult {
  const {
    kAxisRadPerUm,
    freqAxisGHz,
    normValues,
    maxRawPower = 1,
    axisAngleDeg = 0,
    snrThresholdDb = -30,
    suppressCutoffArtifacts = true,
  } = options;
  const nK = kAxisRadPerUm.length;
  const nF = freqAxisGHz.length;
  if (nK < 1 || nF < 1 || normValues.length < nK * nF) {
    return { points: [], totalColumns: nK, rejectedCount: nK, artifactFreqsGHz: [] };
  }

  const angleRad = (axisAngleDeg * Math.PI) / 180;
  const cosA = Math.cos(angleRad);
  const sinA = Math.sin(angleRad);

  // 1. Detect narrow constant-frequency artifact lines (e.g. sinc_pulse cutoff Gibbs ringing or DC)
  //    from empty noise columns (colMax < -40 dB relative to global max).
  const artifactBins = new Uint8Array(nF);
  const artifactFreqsGHz: number[] = [];
  if (suppressCutoffArtifacts && nK >= 32 && nF >= 32) {
    const noiseWinnerCounts = new Int32Array(nF);
    let noiseColCount = 0;
    for (let ik = 0; ik < nK; ik++) {
      const rowOffset = ik * nF;
      let bestF = -1;
      let bestV = -1;
      for (let jf = 0; jf < nF; jf++) {
        const v = normValues[rowOffset + jf] ?? 0;
        if (v > bestV) {
          bestV = v;
          bestF = jf;
        }
      }
      if (bestF >= 0 && bestV < 1e-4) {
        noiseColCount++;
        noiseWinnerCounts[bestF] = (noiseWinnerCounts[bestF] ?? 0) + 1;
      }
    }
    if (noiseColCount >= 16) {
      const minHits = Math.ceil(noiseColCount * 0.25);
      // Center k-region around k ≈ 0: never mask a genuine FMR/k=0 physical mode!
      let kZeroIdx = 0;
      let bestAbsK = Infinity;
      for (let ik = 0; ik < nK; ik++) {
        const ak = Math.abs(kAxisRadPerUm[ik] ?? 0);
        if (ak < bestAbsK) {
          bestAbsK = ak;
          kZeroIdx = ik;
        }
      }
      const centerHalf = Math.max(2, Math.floor(nK * 0.06));
      for (let jf = 0; jf < nF; jf++) {
        if ((noiseWinnerCounts[jf] ?? 0) >= minHits) {
          let maxCenterPower = 0;
          for (
            let ik = Math.max(0, kZeroIdx - centerHalf);
            ik <= Math.min(nK - 1, kZeroIdx + centerHalf);
            ik++
          ) {
            const cv = normValues[ik * nF + jf] ?? 0;
            if (cv > maxCenterPower) maxCenterPower = cv;
          }
          if (maxCenterPower >= 0.08) continue;
          artifactFreqsGHz.push(freqAxisGHz[jf]!);
          const lo = Math.max(0, jf - 3);
          const hi = Math.min(nF - 1, jf + 3);
          for (let j = lo; j <= hi; j++) {
            artifactBins[j] = 1;
          }
        }
      }
    }
  }

  const minRelPower =
    snrThresholdDb !== null && Number.isFinite(snrThresholdDb)
      ? Math.pow(10, snrThresholdDb / 10)
      : 0;
  const colScratch = new Float64Array(nF);
  const points: Dispersion1DSimulatedPoint[] = [];

  for (let ik = 0; ik < nK; ik++) {
    const rowOffset = ik * nF;
    let bestFIdx = -1;
    let bestVal = -1;
    for (let jf = 0; jf < nF; jf++) {
      const v = normValues[rowOffset + jf] ?? 0;
      colScratch[jf] = v;
      if (artifactBins[jf]) continue;
      if (Number.isFinite(v) && v > bestVal) {
        bestVal = v;
        bestFIdx = jf;
      }
    }
    if (bestFIdx < 0 || bestVal <= 0) continue;

    if (snrThresholdDb !== null) {
      if (bestVal < minRelPower) continue;
      colScratch.sort();
      const colMedian = colScratch[Math.floor(nF * 0.5)] ?? 0;
      // Require at least +6 dB (4x power) local prominence over column median floor
      if (bestVal < Math.max(colMedian * 4.0, 1e-12)) continue;
    }

    const kCoord = kAxisRadPerUm[ik]!;
    points.push({
      kCoordRadPerUm: kCoord,
      kzRadPerUm: kCoord * cosA,
      kyRadPerUm: kCoord * sinA,
      freqGHz: freqAxisGHz[bestFIdx]!,
      intensity: bestVal * maxRawPower,
    });
  }

  return {
    points,
    totalColumns: nK,
    rejectedCount: Math.max(0, nK - points.length),
    artifactFreqsGHz,
  };
}

export interface ExtractedStudyDispersionParams {
  readonly patch: Partial<DispersionMaterialConfig>;
  readonly summary: string;
}

/**
 * Extracts physical thin-film material, bias field, and thickness parameters from an active
 * `SceneResource` so the analytical Kalinikos–Slavin & Kittel FMR overlays match the simulated study.
 */
export function extractDispersionMaterialFromScene(
  scene: unknown,
): ExtractedStudyDispersionParams | null {
  if (!scene || typeof scene !== "object") return null;
  const doc = scene as Record<string, unknown>;
  const patch: Partial<DispersionMaterialConfig> = {};
  const parts: string[] = [];

  // 1. Primary magnetic material
  const materials = Array.isArray(doc.materials) ? doc.materials : [];
  let chosenMatName: string | null = null;
  for (const item of materials) {
    if (!item || typeof item !== "object") continue;
    const mat = item as Record<string, unknown>;
    const props = (mat.properties && typeof mat.properties === "object"
      ? mat.properties
      : mat) as Record<string, unknown>;
    const ms = typeof props.Ms === "number" && Number.isFinite(props.Ms) && props.Ms > 0 ? props.Ms : null;
    if (ms === null) continue;
    patch.Ms = ms;
    chosenMatName = typeof mat.name === "string" && mat.name.trim() ? mat.name.trim() : null;
    if (typeof props.Aex === "number" && Number.isFinite(props.Aex) && props.Aex >= 0) {
      patch.Aex = props.Aex;
    }
    if (typeof props.alpha === "number" && Number.isFinite(props.alpha) && props.alpha > 0) {
      patch.alpha = props.alpha;
    }
    if (typeof props.Dind === "number" && Number.isFinite(props.Dind)) {
      patch.D_int_mJpm2 = props.Dind * 1e3;
    }
    if (typeof props.Dbulk === "number" && Number.isFinite(props.Dbulk)) {
      patch.D_bulk_mJpm2 = props.Dbulk * 1e3;
    }
    if (typeof props.Ku1 === "number" && Number.isFinite(props.Ku1)) {
      patch.Ku_perp_kJpm3 = props.Ku1 * 1e-3;
    }
    break;
  }

  // 2. Static Zeeman bias field (T -> mT and polar tilt angle from film plane)
  const study = doc.study && typeof doc.study === "object" ? (doc.study as Record<string, unknown>) : null;
  const extField = study?.external_field;
  if (Array.isArray(extField) && extField.length >= 3) {
    const bx = Number(extField[0]);
    const by = Number(extField[1]);
    const bz = Number(extField[2]);
    if (Number.isFinite(bx) && Number.isFinite(by) && Number.isFinite(bz)) {
      const bMagT = Math.hypot(bx, by, bz);
      patch.H0_mT = Number((bMagT * 1e3).toFixed(3));
      const inPlane = Math.hypot(bx, by);
      patch.referenceAzimuthDeg = inPlane > 1e-12 ? Math.atan2(by, bx) * 180 / Math.PI : null;
      patch.theta_H_deg =
        bMagT > 1e-12
          ? Number(((Math.atan2(Math.abs(bz), inPlane) * 180) / Math.PI).toFixed(2))
          : 0;
    }
  }

  // 3. Film thickness from the first magnetic Box geometry (`size` in meters)
  const objects = Array.isArray(doc.objects) ? doc.objects : [];
  for (const obj of objects) {
    if (!obj || typeof obj !== "object") continue;
    const rec = obj as Record<string, unknown>;
    const geom =
      rec.geometry && typeof rec.geometry === "object"
        ? (rec.geometry as Record<string, unknown>)
        : null;
    if (!geom) continue;
    const params =
      geom.params && typeof geom.params === "object"
        ? (geom.params as Record<string, unknown>)
        : geom;
    const size = Array.isArray(params.size)
      ? params.size
      : Array.isArray(params.size_m)
        ? params.size_m
        : null;
    if (size && size.length >= 3) {
      const sx = Number(size[0]);
      const sy = Number(size[1]);
      const sz = Number(size[2]);
      if (sx > 0 && sy > 0 && sz > 0 && Number.isFinite(sx) && Number.isFinite(sy) && Number.isFinite(sz)) {
        // Film thickness is the z-extent (or smallest dimension if thinner than z)
        const thicknessM = Math.min(sz, Math.min(sx, sy));
        patch.d_nm = Number((thicknessM * 1e9).toFixed(3));
        // Detect finite-width strip/waveguide geometry (in-plane aspect ratio >= 2.5 and width <= 2 um)
        const dims = [sx, sy, sz].sort((a, b) => a - b);
        const wShort = dims[1]!;
        const wLong = dims[2]!;
        if (wShort > thicknessM * 1.5 && wLong / wShort >= 2.5 && wShort <= 2.5e-6) {
          patch.waveguideWidthNm = Number((wShort * 1e9).toFixed(3));
          patch.waveguideHintMode = "auto_demag";
        }
        break;
      }
    }
  }

  // 4. Optional FDM mesh cell size (meters -> nm) for discrete exchange dispersion correction
  const mesh = doc.mesh && typeof doc.mesh === "object" ? (doc.mesh as Record<string, unknown>) : null;
  const fdmMesh =
    mesh?.fdm && typeof mesh.fdm === "object" ? (mesh.fdm as Record<string, unknown>) : mesh;
  const cellSize = Array.isArray(fdmMesh?.cell_size)
    ? fdmMesh.cell_size
    : Array.isArray(fdmMesh?.cell_size_m)
      ? fdmMesh.cell_size_m
      : null;
  if (cellSize && cellSize.length >= 1) {
    const dx = Number(cellSize[0]);
    if (Number.isFinite(dx) && dx > 0 && dx <= 1e-6) {
      patch.fdmCellSizeNm = Number((dx * 1e9).toFixed(3));
    }
  }

  if (Object.keys(patch).length === 0) return null;
  if (chosenMatName) parts.push(chosenMatName);
  if (patch.Ms != null) parts.push(`${Math.round(patch.Ms / 1e3)} kA/m`);
  if (patch.Aex != null) parts.push(`${Number((patch.Aex * 1e12).toFixed(2))} pJ/m`);
  if (patch.H0_mT != null) parts.push(`${Number(patch.H0_mT.toFixed(1))} mT`);
  if (patch.d_nm != null) parts.push(`d=${Number(patch.d_nm.toFixed(1))} nm`);
  if (patch.waveguideWidthNm != null) parts.push(`w=${Number(patch.waveguideWidthNm.toFixed(0))} nm`);

  return {
    patch,
    summary: parts.join(" · "),
  };
}

/**
 * Extracts simulated 2D dispersion grid (`dsf_3d` / `dispersion_2d_ifc`) and/or
 * simulated 1D points & S(k, f) heatmap (`dsf_1d` / `dispersion_1d`) from a
 * `DerivedDataset` payload stored in `DerivedDatasetRegistry`.
 */
function parseDerivedDispersionPayload(
  dataset: DerivedDataset | null,
  payload: unknown,
  material: DispersionMaterialConfig,
  physicsRegime: DispersionRegime,
  ridgeSnrThresholdDb: number | null = -30,
  suppressCutoffArtifacts = true,
): {
  grid2D: DispersionGrid2D | null;
  points1D: Dispersion1DSimulatedPoint[];
  heatmap1D: Dispersion1DHeatmapData | null;
  foldedHeatmap1D: Dispersion1DHeatmapData | null;
  ifcSliceValues: Float64Array | null;
  ifcSliceFrequencyGHz: number | null;
  modeSlice2D: TrajectoryModeSlice2D | null;
} {
  if (!dataset || !payload || typeof payload !== "object") {
    return {
      grid2D: null,
      points1D: [],
      heatmap1D: null,
      foldedHeatmap1D: null,
      ifcSliceValues: null,
      ifcSliceFrequencyGHz: null,
      modeSlice2D: null,
    };
  }

  const raw = payload as Partial<TrajectoryPostprocessResult> & {
    kzAxisRadPerUm?: ArrayLike<number>;
    kyAxisRadPerUm?: ArrayLike<number>;
    freqGHz?: ArrayLike<number>;
    points1D?: readonly Dispersion1DSimulatedPoint[];
  };

  const modeSlice2D = raw.mode_slice_2d ?? null;

  // Case A: Direct pre-parsed 2D dispersion grid (e.g. `dispersion_2d_ifc` derived payload)
  if (
    raw.kzAxisRadPerUm &&
    raw.kyAxisRadPerUm &&
    raw.freqGHz &&
    raw.kzAxisRadPerUm.length >= 2 &&
    raw.kyAxisRadPerUm.length >= 2
  ) {
    const grid2D = createDispersionGrid2DFromData(
      raw.kzAxisRadPerUm,
      raw.kyAxisRadPerUm,
      raw.freqGHz,
      material,
      physicsRegime,
    );
    return {
      grid2D,
      points1D: raw.points1D ? [...raw.points1D] : [],
      heatmap1D: null,
      foldedHeatmap1D: null,
      ifcSliceValues: null,
      ifcSliceFrequencyGHz: null,
      modeSlice2D,
    };
  }

  // Case B: `TrajectoryPostprocessResult` from `dispersion_3d` (surface_3d_freq_hz)
  if (
    raw.surface_3d_freq_hz &&
    Array.isArray(raw.k_axis_rad_per_m) &&
    Array.isArray(raw.k2_axis_rad_per_m) &&
    raw.k_axis_rad_per_m.length >= 2 &&
    raw.k2_axis_rad_per_m.length >= 2
  ) {
    const kzAxis = raw.k_axis_rad_per_m.map((v) => v * 1e-6);
    const kyAxis = raw.k2_axis_rad_per_m.map((v) => v * 1e-6);
    const nKz = kzAxis.length;
    const nKy = kyAxis.length;
    const surfVals = raw.surface_3d_freq_hz.values;
    const freqGHz = new Float64Array(nKz * nKy);
    const shape0 = raw.surface_3d_freq_hz.shape[0];
    const shape1 = raw.surface_3d_freq_hz.shape[1];
    // Convert row-major [nk1, nk2] or [nKy, nKz] Hz into row-major [j * nKz + i] GHz
    for (let j = 0; j < nKy; j++) {
      for (let i = 0; i < nKz; i++) {
        const srcIdx =
          shape0 === nKz && shape1 === nKy ? i * nKy + j : j * nKz + i;
        const valHz = surfVals[srcIdx] ?? 0;
        freqGHz[j * nKz + i] = Number.isFinite(valHz) ? valHz * 1e-9 : 0;
      }
    }
    let ifcSliceValues: Float64Array | null = null;
    const rawIfc = raw.surface_3d_freq_hz.ifc_slice_values;
    if (Array.isArray(rawIfc) && rawIfc.length >= nKz * nKy) {
      const extrema = minMaxFinite(rawIfc);
      const maxIfc = extrema && extrema.max > 0 ? extrema.max : 1;
      ifcSliceValues = new Float64Array(nKz * nKy);
      for (let j = 0; j < nKy; j++) {
        for (let i = 0; i < nKz; i++) {
          const srcIdx =
            shape0 === nKz && shape1 === nKy ? i * nKy + j : j * nKz + i;
          const v = rawIfc[srcIdx] ?? 0;
          ifcSliceValues[j * nKz + i] = Number.isFinite(v) ? Math.max(0, v / maxIfc) : 0;
        }
      }
    }
    const grid2D = createDispersionGrid2DFromData(
      kzAxis,
      kyAxis,
      freqGHz,
      material,
      physicsRegime,
    );
    return {
      grid2D,
      points1D: [],
      heatmap1D: null,
      foldedHeatmap1D: null,
      ifcSliceValues,
      ifcSliceFrequencyGHz: ifcSliceValues && Number.isFinite(raw.surface_3d_freq_hz.focus_frequency_hz)
        ? raw.surface_3d_freq_hz.focus_frequency_hz * 1e-9
        : null,
      modeSlice2D,
    };
  }

  // Case C: `TrajectoryPostprocessResult` from `dispersion_1d` (`heatmap_2d`: S(k, f))
  if (
    raw.heatmap_2d &&
    Array.isArray(raw.k_axis_rad_per_m) &&
    Array.isArray(raw.frequencies_hz) &&
    raw.k_axis_rad_per_m.length >= 2 &&
    raw.frequencies_hz.length >= 2
  ) {
    const kAxisRadPerUm = raw.k_axis_rad_per_m.map((v) => v * 1e-6);
    const freqAxisGHz = raw.frequencies_hz.map((v) => v * 1e-9);
    const [rows, cols] = raw.heatmap_2d.shape;
    const vals = Float64Array.from(raw.heatmap_2d.values);
    const nK = kAxisRadPerUm.length;
    const nF = freqAxisGHz.length;
    const axisAngleDeg = dataset.recipe.spec.axis_angle_deg ?? defaultWavevectorAngleDeg(raw.effective_grid_shape);

    // Native and Rust pipelines both emit [frequency, k]. Only a non-square
    // legacy array can unambiguously indicate the opposite orientation.
    const kMatchesRows = rows === nK && cols === nF && nK !== nF;
    const kMatchesCols = cols === nK && rows === nF;

    // Normalize heatmap into [nK, nF] row-major for 1D S(k, f) rendering & SNR-filtered ridge extraction
    const normValues = new Float64Array(nK * nF);
    const extrema = minMaxFinite(vals);
    const maxV = extrema && extrema.max > 0 ? extrema.max : 1;
    if (kMatchesRows || kMatchesCols) {
      for (let ik = 0; ik < nK; ik++) {
        for (let jf = 0; jf < nF; jf++) {
          const srcIdx = kMatchesRows ? ik * nF + jf : jf * nK + ik;
          normValues[ik * nF + jf] = Math.max(0, (vals[srcIdx] ?? 0) / maxV);
        }
      }
    }

    // Extract SNR-filtered & cutoff-artifact-resistant ridge maxima per k bin
    const points1D: Dispersion1DSimulatedPoint[] =
      kMatchesRows || kMatchesCols
        ? [
            ...extractFilteredSkfRidgePoints({
              kAxisRadPerUm,
              freqAxisGHz,
              normValues,
              maxRawPower: maxV,
              axisAngleDeg,
              snrThresholdDb: ridgeSnrThresholdDb,
              suppressCutoffArtifacts,
            }).points,
          ]
        : [];

    let foldedHeatmap1D: Dispersion1DHeatmapData | null = null;
    if (
      raw.folded_heatmap_2d &&
      Array.isArray(raw.folded_k_axis_rad_per_m) &&
      raw.folded_k_axis_rad_per_m.length >= 2
    ) {
      const fKAxis = raw.folded_k_axis_rad_per_m.map((v) => v * 1e-6);
      const fnK = fKAxis.length;
      const [fRows, fCols] = raw.folded_heatmap_2d.shape;
      const fVals = Float64Array.from(raw.folded_heatmap_2d.values);
      const fkMatchesRows = fRows === fnK && fCols === nF && fnK !== nF;
      const fkMatchesCols = fCols === fnK && fRows === nF;
      if (fkMatchesRows || fkMatchesCols) {
        const fExt = minMaxFinite(fVals);
        const fMaxV = fExt && fExt.max > 0 ? fExt.max : 1;
        const fNorm = new Float64Array(fnK * nF);
        for (let ik = 0; ik < fnK; ik++) {
          for (let jf = 0; jf < nF; jf++) {
            const srcIdx = fkMatchesRows ? ik * nF + jf : jf * fnK + ik;
            fNorm[ik * nF + jf] = Math.max(0, (fVals[srcIdx] ?? 0) / fMaxV);
          }
        }
        foldedHeatmap1D = {
          kAxisRadPerUm: fKAxis,
          freqAxisGHz,
          values: fNorm,
          nK: fnK,
          nF,
          label: `${dataset.label} (1st BZ)`,
          axisAngleDeg,
        };
      }
    }

    return {
      grid2D: null,
      points1D,
      heatmap1D: {
        kAxisRadPerUm,
        freqAxisGHz,
        values: normValues,
        nK,
        nF,
        label: dataset.label,
        axisAngleDeg,
      },
      foldedHeatmap1D,
      ifcSliceValues: null,
      ifcSliceFrequencyGHz: null,
      modeSlice2D,
    };
  }

  // Case D: explicit 1D simulated point array
  if (Array.isArray(raw.points1D) && raw.points1D.length > 0) {
    return {
      grid2D: null,
      points1D: [...raw.points1D],
      heatmap1D: null,
      foldedHeatmap1D: null,
      ifcSliceValues: null,
      ifcSliceFrequencyGHz: null,
      modeSlice2D,
    };
  }

  return {
    grid2D: null,
    points1D: [],
    heatmap1D: null,
    foldedHeatmap1D: null,
    ifcSliceValues: null,
    ifcSliceFrequencyGHz: null,
    modeSlice2D,
  };
}

export interface ResolveDispersionBundleInput {
  readonly activeSource: AnalysisSource | null;
  readonly activeDerivedDatasetId: string | null;
  readonly registry: DerivedDatasetRegistry;
  readonly material: DispersionMaterialConfig;
  readonly uiRegime: DispersionUiRegime;
  readonly analyticOverlayEnabled: boolean;
  readonly showPssw: boolean;
  readonly f0GHz: number | null;
  readonly pathKind: DispersionPathKind;
  readonly angleDeg: number;
  readonly ridgeSnrThresholdDb?: number | null;
  readonly suppressRidgeCutoffArtifacts?: boolean;
  readonly surfaceGridSize?: number;
  readonly ifcGridSize?: number;
  readonly nativeFourierHeatmap?: Dispersion1DHeatmapData | null;
  readonly nativeFourierPoints?: readonly Dispersion1DSimulatedPoint[];
  readonly nativeFourierModeCount?: number | null;
  readonly nativeBlochPoints?: readonly Dispersion1DSimulatedPoint[];
  readonly nativeBlochModeCount?: number | null;
  readonly nativeBlochKPointCount?: number | null;
  readonly api?: ControlRoomApiTargetLike | null;
  readonly sessionScopeKey?: string | null;
  readonly ownerKey?: string | null;
}

function isSyntheticPayload(payload: unknown): boolean {
  if (!payload || typeof payload !== "object") return false;
  const rec = payload as { synthetic_fallback?: unknown; isSynthetic?: unknown };
  return rec.synthetic_fallback === true || rec.isSynthetic === true;
}

/**
 * Resolves the active 3D surface grid, zoomed 2D IFC grid, caustics, non-reciprocity,
 * 1D cut path, and Decision 2B `ANALYTIC MODEL` provenance for `analysis.dispersion`.
 */
export function resolveDispersionBundle(
  input: ResolveDispersionBundleInput,
): ResolvedDispersionBundle {
  const physicsRegime = toPhysicsDispersionRegime(input.uiRegime, input.material.theta_H_deg);
  const activeSourceId = input.activeSource?.id;
  const effectiveOwnerKey =
    input.ownerKey?.trim() ||
    buildDerivedDatasetOwnerKey({
      api: input.api,
      sessionScopeKey: input.sessionScopeKey,
    });
  // Strictly enforce source & session-scope ownership whenever activeSource or api/ownerKey is present,
  // and never admit synthetic fallback previews as SIMULATED.
  const rawModuleDatasets =
    activeSourceId !== undefined
      ? input.registry.listForModule("analysis.dispersion", activeSourceId, effectiveOwnerKey)
      : input.registry.listForModule("analysis.dispersion", undefined, effectiveOwnerKey);
  const allDispersionDerived = rawModuleDatasets.filter((d) => {
    if (d.isSynthetic === true) return false;
    const payload = input.registry.getPayload(d.payloadLeaseId);
    return !isSyntheticPayload(payload);
  });

  let activeDerivedDataset: DerivedDataset | null = null;
  if (input.activeDerivedDatasetId) {
    const direct = input.registry.get(input.activeDerivedDatasetId, effectiveOwnerKey);
    const matchesSource =
      activeSourceId === undefined || direct?.parentSourceId === activeSourceId;
    if (
      direct &&
      matchesSource &&
      direct.isSynthetic !== true &&
      direct.compatibleModules.includes("analysis.dispersion") &&
      !isSyntheticPayload(input.registry.getPayload(direct.payloadLeaseId))
    ) {
      activeDerivedDataset = direct;
    }
  }
  if (!activeDerivedDataset && allDispersionDerived.length > 0) {
    // Prefer 2D/3D dispersion grids over 1D cuts
    activeDerivedDataset =
      allDispersionDerived.find(
        (d) => d.datasetKind === "dsf_3d" || d.datasetKind === "dispersion_2d_ifc",
      ) ?? allDispersionDerived[allDispersionDerived.length - 1] ?? null;
  }

  const derivedPayload = activeDerivedDataset
    ? input.registry.getPayload(activeDerivedDataset.payloadLeaseId)
    : undefined;

  const parsed = parseDerivedDispersionPayload(
    activeDerivedDataset,
    derivedPayload,
    input.material,
    physicsRegime,
    input.ridgeSnrThresholdDb === undefined ? -30 : input.ridgeSnrThresholdDb,
    input.suppressRidgeCutoffArtifacts ?? true,
  );

  const surfaceN = input.surfaceGridSize ?? 36;
  const ifcN = input.ifcGridSize ?? 44;

  const analyticSurfaceGrid = buildDispersionGrid2D(
    input.material,
    physicsRegime,
    surfaceN,
    { includePssw: input.showPssw },
  );
  const analyticIfcGrid = buildDispersionGrid2D(
    input.material,
    physicsRegime,
    ifcN,
    { useRoiBounds: true, includePssw: input.showPssw },
  );

  const hasSimulated2DGrid = parsed.grid2D !== null;
  const surfaceGrid = parsed.grid2D ?? analyticSurfaceGrid;
  const ifcGrid = parsed.grid2D ?? analyticIfcGrid;
  const isAnalyticModel = !hasSimulated2DGrid;
  const analyticVisible = input.analyticOverlayEnabled;

  const modelMeta = getDispersionModelMetadata(input.material.model);
  const effectiveThetaH = physicsRegime === "oop_fvmsw" ? 90 : input.material.theta_H_deg;
  const equilibrium = solveSmitBeljersEquilibrium(
    input.material.H0_mT,
    effectiveThetaH,
    input.material.Ms,
    input.material.Ku_perp_kJpm3 ?? 0,
    input.material.Hk_inplane_mT ?? 0,
  );
  const safParams = { ...DEFAULT_SAF_PARAMS, ...(input.material.saf ?? {}) };
  const safEquilibrium =
    input.material.model === "saf_bilayer"
      ? solveSafEquilibriumAngles(
          input.material.H0_mT,
          input.material.Ms,
          input.material.d_nm,
          safParams.Ms2,
          safParams.d2_nm,
          safParams.J1_mJpm2,
          safParams.J2_mJpm2,
          input.material.Hk_inplane_mT ?? 0,
          safParams.Hk2_mT,
        )
      : null;

  const baseN = Math.max(0, Math.round(input.material.subbandIndex ?? 0));
  const secondaryBranchLabel =
    input.material.model === "saf_bilayer"
      ? safParams.branch === "optical"
        ? "Acoustic Branch"
        : "Optical Branch"
      : input.material.model === "ks_matrix"
        ? `Hybridized n=${baseN + 1}`
        : `PSSW n=${baseN + 1}`;

  const fKittelGHz = evalDispersionFreqGHz(0, 0, input.material, 0, physicsRegime);
  const defaultF0GHz =
    hasSimulated2DGrid
      ? 0.5 * (surfaceGrid.fMinGHz + surfaceGrid.fMaxGHz)
      : physicsRegime === "dipolar_saddle"
        ? Math.min(surfaceGrid.fMaxGHz - 0.05, Math.max(surfaceGrid.fMinGHz + 0.05, fKittelGHz + 0.35))
        : fKittelGHz + 0.25 * Math.max(0.5, surfaceGrid.fMaxGHz - surfaceGrid.fMinGHz);

  const clampedF0 =
    input.f0GHz != null && Number.isFinite(input.f0GHz)
      ? Math.max(ifcGrid.fMinGHz, Math.min(ifcGrid.fMaxGHz, input.f0GHz))
      : Math.max(ifcGrid.fMinGHz, Math.min(ifcGrid.fMaxGHz, defaultF0GHz));

  // Build 7 evenly distributed contour levels across the IFC grid range
  const levelCount = 7;
  const levels: number[] = [];
  const fSpan = Math.max(1e-3, ifcGrid.fMaxGHz - ifcGrid.fMinGHz);
  for (let i = 1; i <= levelCount; i++) {
    levels.push(ifcGrid.fMinGHz + (i / (levelCount + 1)) * fSpan);
  }
  const contours = extractIsoFrequencyContours(ifcGrid, levels);
  const activeF0Contour = extractIsoFrequencyContours(ifcGrid, [clampedF0])[0] ?? {
    levelGHz: clampedF0,
    segments: [],
  };
  const caustics = detectCaustics(ifcGrid, clampedF0);
  const nonReciprocity = computeNonReciprocityShift(ifcGrid);
  const path1D = extractDispersionPath1D(
    surfaceGrid,
    input.pathKind,
    input.angleDeg,
    96,
  );

  const effectivePoints1D =
    parsed.points1D.length > 0
      ? parsed.points1D
      : [...(input.nativeFourierPoints ?? []), ...(input.nativeBlochPoints ?? [])];
  const effectiveHeatmap1D = parsed.heatmap1D ?? input.nativeFourierHeatmap ?? null;
  const simulatedFourierModeCount =
    typeof input.nativeFourierModeCount === "number" && input.nativeFourierModeCount > 0
      ? input.nativeFourierModeCount
      : 0;
  const hasSimulatedFourierSpectrum =
    !hasSimulated2DGrid && simulatedFourierModeCount > 0;
  const simulatedBlochModeCount =
    typeof input.nativeBlochModeCount === "number" && input.nativeBlochModeCount > 0
      ? input.nativeBlochModeCount
      : 0;
  const simulatedBlochKPointCount =
    typeof input.nativeBlochKPointCount === "number" && input.nativeBlochKPointCount > 0
      ? input.nativeBlochKPointCount
      : 0;
  const hasSimulatedBlochDispersion =
    !hasSimulated2DGrid &&
    !hasSimulatedFourierSpectrum &&
    simulatedBlochModeCount > 0 &&
    effectivePoints1D.length > 0;

  const provenanceBadge = hasSimulated2DGrid
    ? "SIMULATED 2D"
    : hasSimulatedFourierSpectrum
      ? (analyticVisible ? "SIMULATED FEM + MODEL" : "SIMULATED FEM FOURIER")
      : hasSimulatedBlochDispersion
        ? (analyticVisible ? "SIMULATED BLOCH + MODEL" : "SIMULATED BLOCH")
        : effectivePoints1D.length > 0
          ? (analyticVisible ? "ANALYTIC MODEL + 1D SIM" : "SIMULATED POINTS")
          : (analyticVisible ? "ANALYTIC MODEL" : "MODEL HIDDEN");

  const analyticSummary = analyticVisible ? ` · ${modelMeta.name} reference` : "";
  const provenanceSummary = hasSimulated2DGrid
    ? `2D simulated dispersion grid (${activeDerivedDataset?.label ?? "derived"})`
    : hasSimulatedFourierSpectrum
      ? `Simulated FEM Fourier spectrum (${simulatedFourierModeCount} modes)${analyticSummary}`
      : hasSimulatedBlochDispersion
        ? `Simulated FEM Bloch dispersion (${simulatedBlochModeCount} modes · ${simulatedBlochKPointCount || "multi"} k-pts)${analyticSummary}`
        : effectivePoints1D.length > 0
          ? `${effectivePoints1D.length} simulated dispersion points${analyticSummary}`
          : analyticVisible ? `${modelMeta.name} analytical model` : "Analytical model hidden";

  return {
    uiRegime: input.uiRegime,
    physicsRegime,
    material: input.material,
    modelMeta,
    equilibrium,
    safEquilibrium,
    secondaryBranchLabel,
    surfaceGrid,
    ifcGrid,
    isAnalyticModel,
    analyticVisible,
    provenanceBadge,
    provenanceSummary,
    activeDerivedDataset,
    availableDerivedDatasets: allDispersionDerived,
    simulated1DPoints: effectivePoints1D,
    simulated1DHeatmap: effectiveHeatmap1D,
    trajectoryPoints: parsed.points1D,
    trajectoryHeatmap: parsed.heatmap1D,
    simulated1DFoldedHeatmap: parsed.foldedHeatmap1D,
    simulatedIfcSliceValues: parsed.ifcSliceValues,
    simulatedIfcSliceFrequencyGHz: parsed.ifcSliceFrequencyGHz,
    simulatedModeSlice2D: parsed.modeSlice2D,
    hasSimulated2DGrid,
    hasSimulatedFourierSpectrum,
    simulatedFourierModeCount,
    hasSimulatedSpatialMode: parsed.modeSlice2D !== null,
    fMinGHz: surfaceGrid.fMinGHz,
    fMaxGHz: surfaceGrid.fMaxGHz,
    defaultF0GHz: clampedF0,
    fKittelGHz,
    contours,
    activeF0Contour,
    caustics,
    nonReciprocity,
    path1D,
  };
}

/** Selects a dispersion coordinate. A frequency-only FFT slice is a separate result. */
export function handleDispersionPointPick(
  kzRadPerUm: number,
  kyRadPerUm: number,
  bundle: ResolvedDispersionBundle,
  store: AnalysisContextStore,
  sample?: {
    readonly frequencyGHz: number;
    readonly fromSimulation: boolean;
    readonly physicalKInPlaneRadPerM?: readonly [number, number];
  },
): { readonly selectedPoint: DispersionSelectedPoint } {
  const grad = evalGridGradAndVg(bundle.ifcGrid, kzRadPerUm, kyRadPerUm);
  const freqGHz = sample?.frequencyGHz ??
    (Number.isFinite(grad.freqGHz) ? grad.freqGHz : bundle.defaultF0GHz);
  const isAnalyticOnly = sample ? !sample.fromSimulation : bundle.isAnalyticModel;

  store.patchFocus({
    frequencyHz: freqGHz * 1e9,
    kRadPerM: sample?.physicalKInPlaneRadPerM ?? [kzRadPerUm * 1e6, kyRadPerUm * 1e6],
    branchId: undefined,
    modeId: undefined,
    sampleIndex: undefined,
    pointIndex: undefined,
  });
  store.setAnalyticOnlyNotice(
    true,
    isAnalyticOnly && bundle.analyticVisible
      ? DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE
      : "No wavevector-resolved spatial field for this dispersion point.",
  );
  return {
    selectedPoint: {
      kzRadPerUm,
      kyRadPerUm,
      freqGHz,
      isAnalyticOnly,
      grad,
    },
  };
}

/** Opens the artifact at its own temporal FFT frequency, with no wavevector claim. */
export function openDispersionFrequencySlice(
  bundle: ResolvedDispersionBundle,
  store: AnalysisContextStore,
): ActiveResultFieldRef | null {
  const slice = bundle.simulatedModeSlice2D;
  const dataset = bundle.activeDerivedDataset;
  if (!slice || !dataset || !Number.isFinite(slice.focus_frequency_hz)) return null;
  const activeSource = store.get().activeSource;
  if (activeSource && activeSource.id !== dataset.parentSourceId) return null;

  const fieldRef: ActiveResultFieldRef = {
    id: `dispersion-frequency-slice:${dataset.id}:${slice.focus_frequency_hz}`,
    sourceId: dataset.parentSourceId,
    sourceKind: "trajectory-mode-slice",
    discretization: "trajectory",
    label: `Temporal FFT slice · ${formatScientificNumber(slice.focus_frequency_hz * 1e-9, 3, "GHz")}`,
    frequencyHz: slice.focus_frequency_hz,
    modeSlice2D: slice,
    representation: "amplitude",
    showNodes: true,
    showArrows: false,
    plane: "xy",
    sliceFraction: 0.5,
  };
  store.patchFocus({
    frequencyHz: slice.focus_frequency_hz,
    kRadPerM: undefined,
    branchId: undefined,
    modeId: undefined,
    sampleIndex: undefined,
    pointIndex: undefined,
  });
  store.setActiveResultFieldRef(fieldRef);
  return fieldRef;
}

// ============================================================================
// Pure Z-sorted Canvas2D 3D Projection Geometry (0 WebGL contexts)
// ============================================================================

export interface Projected2DPoint {
  readonly x: number;
  readonly y: number;
  readonly depth: number;
}

export interface ProjectedSurfaceQuad {
  readonly pts: readonly [Projected2DPoint, Projected2DPoint, Projected2DPoint, Projected2DPoint];
  readonly depth: number;
  readonly normFreq: number;
  readonly kzCenter: number;
  readonly kyCenter: number;
  readonly freqCenterGHz: number;
  readonly isPssw: boolean;
}

export interface Dispersion3DCamera {
  readonly azimuthDeg: number;
  readonly elevationDeg: number;
  readonly zoom: number;
}

export interface ProjectedAxisTick3D {
  readonly value: number;
  readonly label: string;
  readonly anchor: Projected2DPoint;
  readonly tickEnd: Projected2DPoint;
  readonly labelPos: Projected2DPoint;
}

export interface ProjectedAxis3D {
  readonly start: Projected2DPoint;
  readonly end: Projected2DPoint;
  readonly titlePos: Projected2DPoint;
  readonly ticks: readonly ProjectedAxisTick3D[];
}

export interface ProjectedDispersion3DScene {
  readonly domain: Dispersion3DDisplayDomain;
  readonly quads: readonly ProjectedSurfaceQuad[];
  readonly baseIfcSegments: readonly {
    readonly a: Projected2DPoint;
    readonly b: Projected2DPoint;
    readonly isActiveF0: boolean;
  }[];
  readonly roiBoxCorners: readonly Projected2DPoint[];
  readonly f0PlaneCorners: readonly Projected2DPoint[];
  readonly f0SurfaceContour: readonly {
    readonly a: Projected2DPoint;
    readonly b: Projected2DPoint;
  }[];
  readonly overlaid1DPoints: readonly {
    readonly pt: Projected2DPoint;
    readonly source: Dispersion1DSimulatedPoint;
  }[];
  readonly clipped1DPointCount: number;
  readonly selectedMarker: Projected2DPoint | null;
  readonly axes: {
    readonly origin: Projected2DPoint;
    readonly kzEnd: Projected2DPoint;
    readonly kyEnd: Projected2DPoint;
    readonly fEnd: Projected2DPoint;
  };
  readonly cage: {
    readonly backEdges: readonly { readonly a: Projected2DPoint; readonly b: Projected2DPoint }[];
    readonly frontBaseEdges: readonly { readonly a: Projected2DPoint; readonly b: Projected2DPoint }[];
    readonly backGridSegments: readonly { readonly a: Projected2DPoint; readonly b: Projected2DPoint }[];
    readonly kzAxis: ProjectedAxis3D;
    readonly kyAxis: ProjectedAxis3D;
    readonly fAxis: ProjectedAxis3D;
  };
}

export interface Dispersion3DDisplayDomain {
  readonly firstAxis: "k_x" | "k_z";
  readonly referenceAzimuthDeg: number | null;
  readonly showSurface: boolean;
  readonly kMin: number;
  readonly kMax: number;
  readonly kyMin: number;
  readonly kyMax: number;
  readonly fMin: number;
  readonly fMax: number;
}

export function projectLabXYToDispersionReference(
  kx: number, ky: number, azimuthDeg: number,
): readonly [number, number] {
  const phi = azimuthDeg * Math.PI / 180;
  const cos = Math.cos(phi);
  const sin = Math.sin(phi);
  return [kx * cos + ky * sin, ky * cos - kx * sin];
}

export function projectDispersion3DSimulatedPoint(
  point: Dispersion1DSimulatedPoint,
  domain: Pick<Dispersion3DDisplayDomain, "firstAxis" | "referenceAzimuthDeg">,
): readonly [number, number] {
  if (point.kxRadPerUm != null && domain.referenceAzimuthDeg != null) {
    return projectLabXYToDispersionReference(point.kxRadPerUm, point.kyRadPerUm, domain.referenceAzimuthDeg);
  }
  return [
    domain.firstAxis === "k_x" ? (point.kxRadPerUm ?? point.kzRadPerUm) : point.kzRadPerUm,
    point.kyRadPerUm,
  ];
}

export function resolveDispersion3DDisplayDomain(
  bundle: ResolvedDispersionBundle,
  options: {
    readonly showPssw: boolean;
    readonly showSimulatedPoints?: boolean;
    readonly fitSimulatedPoints?: boolean;
  },
): Dispersion3DDisplayDomain {
  const grid = bundle.surfaceGrid;
  const showSurface = bundle.hasSimulated2DGrid || bundle.analyticVisible;
  const points = options.showSimulatedPoints === false ? [] : bundle.simulated1DPoints;
  const hasLaboratoryX = points.some((point) => Math.abs(point.kxRadPerUm ?? 0) > 1e-8);
  const firstAxis = bundle.hasSimulated2DGrid || (!showSurface && hasLaboratoryX) ? "k_x" : "k_z";
  const referenceAzimuthDeg = showSurface && bundle.isAnalyticModel
    ? bundle.material.referenceAzimuthDeg ?? null
    : null;
  const coordinates = { firstAxis, referenceAzimuthDeg } as const;
  const fitPoints = points.length > 0 && (!showSurface || options.fitSimulatedPoints);
  const onlyFitPoints = fitPoints && !showSurface;
  let kMin = onlyFitPoints ? Infinity : grid.kzMinRadPerUm;
  let kMax = onlyFitPoints ? -Infinity : grid.kzMaxRadPerUm;
  let kyMin = onlyFitPoints ? Infinity : grid.kyMinRadPerUm;
  let kyMax = onlyFitPoints ? -Infinity : grid.kyMaxRadPerUm;
  let fMin = onlyFitPoints ? Infinity : grid.fMinGHz;
  let fMax = onlyFitPoints ? -Infinity : grid.fMaxGHz;
  if (showSurface && options.showPssw && grid.psswFreqGHz) {
    for (const f of grid.psswFreqGHz) {
      if (!Number.isFinite(f)) continue;
      fMin = Math.min(fMin, f);
      fMax = Math.max(fMax, f);
    }
  }
  if (fitPoints) {
    for (const point of points) {
      const [k, ky] = projectDispersion3DSimulatedPoint(point, coordinates);
      if (![k, ky, point.freqGHz].every(Number.isFinite)) continue;
      kMin = Math.min(kMin, k);
      kMax = Math.max(kMax, k);
      kyMin = Math.min(kyMin, ky);
      kyMax = Math.max(kyMax, ky);
      fMin = Math.min(fMin, point.freqGHz);
      fMax = Math.max(fMax, point.freqGHz);
    }
  }
  if (!Number.isFinite(kMin)) {
    kMin = grid.kzMinRadPerUm;
    kMax = grid.kzMaxRadPerUm;
    kyMin = grid.kyMinRadPerUm;
    kyMax = grid.kyMaxRadPerUm;
    fMin = grid.fMinGHz;
    fMax = grid.fMaxGHz;
  }
  if (kMax - kMin < 1e-6) {
    kMin -= 0.5;
    kMax += 0.5;
  }
  if (kyMax - kyMin < 1e-6) {
    kyMin -= 0.5;
    kyMax += 0.5;
  }
  if (fMax - fMin < 0.1) {
    fMin -= 0.05;
    fMax += 0.05;
  }
  return { ...coordinates, showSurface, kMin, kMax, kyMin, kyMax, fMin, fMax };
}

/** Projects normalized 3D coordinates `(nx, ny, nz)` in `[-1, 1]` onto 2D viewport `(x, y, depth)`. */
export function projectNormalized3D(
  nx: number,
  ny: number,
  nz: number,
  width: number,
  height: number,
  camera: Dispersion3DCamera,
): Projected2DPoint {
  const az = (camera.azimuthDeg * Math.PI) / 180;
  const el = (camera.elevationDeg * Math.PI) / 180;
  const cosAz = Math.cos(az);
  const sinAz = Math.sin(az);
  const cosEl = Math.cos(el);
  const sinEl = Math.sin(el);

  // Rotate around vertical frequency axis (nz) by azimuth, then tilt by elevation
  const x1 = nx * cosAz - ny * sinAz;
  const y1 = nx * sinAz + ny * cosAz;
  const z2 = nz * cosEl + y1 * sinEl;
  const depth = y1 * cosEl - nz * sinEl;

  const persp = 3.6 / Math.max(1.2, 3.6 - depth * 0.55);
  const scale = Math.min(width, height) * 0.305 * Math.max(0.5, Math.min(2.4, camera.zoom));
  return {
    x: width * 0.52 + x1 * scale * persp,
    y: height * 0.52 - z2 * scale * persp,
    depth,
  };
}

/**
 * Builds the painter's-algorithm Z-sorted Canvas2D 3D scene for `Dispersion3DCanvas`.
 * Pure & deterministic so it can be verified directly in Node unit tests.
 */
export function buildDispersion3DScene(
  bundle: ResolvedDispersionBundle,
  width: number,
  height: number,
  camera: Dispersion3DCamera,
  options: {
    readonly showPssw: boolean;
    readonly showBaseIfcs: boolean;
    readonly f0GHz: number;
    readonly selectedPoint: DispersionSelectedPoint | null;
    readonly showSimulatedPoints?: boolean;
    readonly fitSimulatedPoints?: boolean;
  },
): ProjectedDispersion3DScene {
  const grid = bundle.surfaceGrid;
  const nKz = grid.nKz;
  const nKy = grid.nKy;
  const domain = resolveDispersion3DDisplayDomain(bundle, options);
  const kzSpan = domain.kMax - domain.kMin;
  const kySpan = domain.kyMax - domain.kyMin;
  const fMin = domain.fMin;
  const fSpan = domain.fMax - domain.fMin;

  const normKz = (kz: number) => ((kz - domain.kMin) / kzSpan) * 2 - 1;
  const normKy = (ky: number) => ((ky - domain.kyMin) / kySpan) * 2 - 1;
  const normF = (f: number) => ((f - fMin) / fSpan) * 1.45 - 0.55;
  const baseZ = -0.78;

  const projectVertex = (kz: number, ky: number, zNorm: number) =>
    projectNormalized3D(normKz(kz), normKy(ky), zNorm, width, height, camera);

  // Project fundamental surface mesh vertices
  const projectedVerts: Projected2DPoint[] = [];
  for (let j = 0; domain.showSurface && j < nKy; j++) {
    const ky = grid.kyAxisRadPerUm[j]!;
    const row = j * nKz;
    for (let i = 0; i < nKz; i++) {
      const kz = grid.kzAxisRadPerUm[i]!;
      const f = grid.freqGHz[row + i]!;
      projectedVerts[row + i] = projectVertex(kz, ky, normF(f));
    }
  }

  const quads: ProjectedSurfaceQuad[] = [];
  for (let j = 0; domain.showSurface && j < nKy - 1; j++) {
    const row0 = j * nKz;
    const row1 = (j + 1) * nKz;
    const kyCenter = 0.5 * (grid.kyAxisRadPerUm[j]! + grid.kyAxisRadPerUm[j + 1]!);
    for (let i = 0; i < nKz - 1; i++) {
      const p00 = projectedVerts[row0 + i]!;
      const p10 = projectedVerts[row0 + i + 1]!;
      const p11 = projectedVerts[row1 + i + 1]!;
      const p01 = projectedVerts[row1 + i]!;
      const fAvg =
        0.25 *
        (grid.freqGHz[row0 + i]! +
          grid.freqGHz[row0 + i + 1]! +
          grid.freqGHz[row1 + i + 1]! +
          grid.freqGHz[row1 + i]!);
      quads.push({
        pts: [p00, p10, p11, p01],
        depth: 0.25 * (p00.depth + p10.depth + p11.depth + p01.depth),
        normFreq: Math.max(0, Math.min(1, (fAvg - fMin) / fSpan)),
        kzCenter: 0.5 * (grid.kzAxisRadPerUm[i]! + grid.kzAxisRadPerUm[i + 1]!),
        kyCenter,
        freqCenterGHz: fAvg,
        isPssw: false,
      });
    }
  }

  // Optional PSSW n=1 subband surface
  if (domain.showSurface && options.showPssw && grid.psswFreqGHz && grid.psswFreqGHz.length === nKz * nKy) {
    const psswVerts: Projected2DPoint[] = new Array(nKz * nKy);
    for (let j = 0; j < nKy; j++) {
      const ky = grid.kyAxisRadPerUm[j]!;
      const row = j * nKz;
      for (let i = 0; i < nKz; i++) {
        const kz = grid.kzAxisRadPerUm[i]!;
        const f1 = grid.psswFreqGHz[row + i]!;
        psswVerts[row + i] = projectVertex(kz, ky, normF(f1));
      }
    }
    for (let j = 0; j < nKy - 1; j++) {
      const row0 = j * nKz;
      const row1 = (j + 1) * nKz;
      const kyCenter = 0.5 * (grid.kyAxisRadPerUm[j]! + grid.kyAxisRadPerUm[j + 1]!);
      for (let i = 0; i < nKz - 1; i++) {
        const p00 = psswVerts[row0 + i]!;
        const p10 = psswVerts[row0 + i + 1]!;
        const p11 = psswVerts[row1 + i + 1]!;
        const p01 = psswVerts[row1 + i]!;
        const fAvg =
          0.25 *
          (grid.psswFreqGHz[row0 + i]! +
            grid.psswFreqGHz[row0 + i + 1]! +
            grid.psswFreqGHz[row1 + i + 1]! +
            grid.psswFreqGHz[row1 + i]!);
        quads.push({
          pts: [p00, p10, p11, p01],
          depth: 0.25 * (p00.depth + p10.depth + p11.depth + p01.depth),
          normFreq: Math.max(0, Math.min(1, (fAvg - fMin) / fSpan)),
          kzCenter: 0.5 * (grid.kzAxisRadPerUm[i]! + grid.kzAxisRadPerUm[i + 1]!),
          kyCenter,
          freqCenterGHz: fAvg,
          isPssw: true,
        });
      }
    }
  }

  // Painter's algorithm: back-to-front by ascending depth
  quads.sort((a, b) => a.depth - b.depth);

  // Projected base IFCs on z = baseZ
  const baseIfcSegments: { a: Projected2DPoint; b: Projected2DPoint; isActiveF0: boolean }[] = [];
  if (domain.showSurface && options.showBaseIfcs) {
    const surfaceLevels = bundle.contours.map((c) => c.levelGHz);
    const baseContours = extractIsoFrequencyContours(grid, surfaceLevels);
    for (const contour of baseContours) {
      for (const seg of contour.segments) {
        baseIfcSegments.push({
          a: projectVertex(seg.a[0], seg.a[1], baseZ),
          b: projectVertex(seg.b[0], seg.b[1], baseZ),
          isActiveF0: false,
        });
      }
    }
    const f0OnSurface = extractIsoFrequencyContours(grid, [options.f0GHz])[0];
    if (f0OnSurface) {
      for (const seg of f0OnSurface.segments) {
        baseIfcSegments.push({
          a: projectVertex(seg.a[0], seg.a[1], baseZ),
          b: projectVertex(seg.b[0], seg.b[1], baseZ),
          isActiveF0: true,
        });
      }
    }
  }

  const f0NormZ = normF(options.f0GHz);
  const f0OnSurface = domain.showSurface ? extractIsoFrequencyContours(grid, [options.f0GHz])[0] : undefined;
  const f0SurfaceContour = (f0OnSurface?.segments ?? []).map((seg) => ({
    a: projectVertex(seg.a[0], seg.a[1], f0NormZ),
    b: projectVertex(seg.b[0], seg.b[1], f0NormZ),
  }));

  const cfg = getDispersionRegimeConfig(bundle.physicsRegime);
  const rKz = Math.min(Math.abs(grid.kzMaxRadPerUm), cfg.roiKzRadPerUm);
  const rKy = Math.min(Math.abs(grid.kyMaxRadPerUm), cfg.roiKyRadPerUm);
  const roiBoxCorners = domain.showSurface ? [
    projectVertex(-rKz, -rKy, baseZ),
    projectVertex(rKz, -rKy, baseZ),
    projectVertex(rKz, rKy, baseZ),
    projectVertex(-rKz, rKy, baseZ),
  ] : [];

  const f0PlaneCorners = domain.showSurface ? [
    projectNormalized3D(-1, -1, f0NormZ, width, height, camera),
    projectNormalized3D(1, -1, f0NormZ, width, height, camera),
    projectNormalized3D(1, 1, f0NormZ, width, height, camera),
    projectNormalized3D(-1, 1, f0NormZ, width, height, camera),
  ] : [];

  const overlaid1DPoints: { pt: Projected2DPoint; source: Dispersion1DSimulatedPoint }[] = [];
  let clipped1DPointCount = 0;
  const points = options.showSimulatedPoints === false ? [] : bundle.simulated1DPoints;
  for (const source of points) {
    const [kz, ky] = projectDispersion3DSimulatedPoint(source, domain);
    if (![kz, ky, source.freqGHz].every(Number.isFinite)) continue;
    if (
      kz < domain.kMin - 1e-6 ||
      kz > domain.kMax + 1e-6 ||
      ky < domain.kyMin - 1e-6 ||
      ky > domain.kyMax + 1e-6 ||
      source.freqGHz < fMin ||
      source.freqGHz > domain.fMax
    ) {
      clipped1DPointCount += 1;
      continue;
    }
    overlaid1DPoints.push({
      pt: projectVertex(kz, ky, normF(source.freqGHz)),
      source,
    });
  }

  const selectedMarker = options.selectedPoint
    ? projectVertex(
        options.selectedPoint.kzRadPerUm,
        options.selectedPoint.kyRadPerUm,
        normF(options.selectedPoint.freqGHz),
      )
    : null;

  // Camera-adaptive 3D bounding cage, back-wall grids, and numeric tick marks
  const topZ = 0.94;
  const projN = (nx: number, ny: number, nz: number) =>
    projectNormalized3D(nx, ny, nz, width, height, camera);

  // Identify the farthest back corner (largest y1 / highest screen-up depth in projectNormalized3D)
  // so back walls stay behind the surface and labeled axes sit on the front-bottom edges.
  const baseCornerCoords: readonly [number, number][] = [
    [-1, -1],
    [1, -1],
    [1, 1],
    [-1, 1],
  ];
  let backX = -1;
  let backY = 1;
  let maxDepth = -Infinity;
  for (const [cx, cy] of baseCornerCoords) {
    const p = projN(cx, cy, baseZ);
    if (p.depth > maxDepth) {
      maxDepth = p.depth;
      backX = cx;
      backY = cy;
    }
  }
  const frontX = -backX;
  const frontY = -backY;

  // Pick the leftmost side corner for the vertical f (GHz) axis so numeric tick labels stay uncluttered
  const candA: readonly [number, number] = [frontX, backY];
  const candB: readonly [number, number] = [backX, frontY];
  const pCandA = projN(candA[0], candA[1], baseZ);
  const pCandB = projN(candB[0], candB[1], baseZ);
  const [fCornerX, fCornerY] = pCandA.x <= pCandB.x ? candA : candB;

  const backEdges: { a: Projected2DPoint; b: Projected2DPoint }[] = [
    // Back corner vertical pillar & two side vertical pillars
    { a: projN(backX, backY, baseZ), b: projN(backX, backY, topZ) },
    { a: projN(frontX, backY, baseZ), b: projN(frontX, backY, topZ) },
    { a: projN(backX, frontY, baseZ), b: projN(backX, frontY, topZ) },
    // Back-wall top edges
    { a: projN(backX, backY, topZ), b: projN(frontX, backY, topZ) },
    { a: projN(backX, backY, topZ), b: projN(backX, frontY, topZ) },
    // Back-wall bottom edges
    { a: projN(backX, backY, baseZ), b: projN(frontX, backY, baseZ) },
    { a: projN(backX, backY, baseZ), b: projN(backX, frontY, baseZ) },
  ];

  const frontBaseEdges: { a: Projected2DPoint; b: Projected2DPoint }[] = [
    { a: projN(-1, frontY, baseZ), b: projN(1, frontY, baseZ) },
    { a: projN(frontX, -1, baseZ), b: projN(frontX, 1, baseZ) },
  ];

  const kzTickVals = computeNiceTicks(domain.kMin, domain.kMax, 5);
  const kyTickVals = computeNiceTicks(domain.kyMin, domain.kyMax, 5);
  const fTickVals = computeNiceTicks(domain.fMin, domain.fMax, 5);

  const backGridSegments: { a: Projected2DPoint; b: Projected2DPoint }[] = [];
  for (const kv of kzTickVals) {
    const nx = normKz(kv);
    if (nx <= -0.99 || nx >= 0.99) continue;
    backGridSegments.push(
      { a: projN(nx, -1, baseZ), b: projN(nx, 1, baseZ) },
      { a: projN(nx, backY, baseZ), b: projN(nx, backY, topZ) },
    );
  }
  for (const kv of kyTickVals) {
    const ny = normKy(kv);
    if (ny <= -0.99 || ny >= 0.99) continue;
    backGridSegments.push(
      { a: projN(-1, ny, baseZ), b: projN(1, ny, baseZ) },
      { a: projN(backX, ny, baseZ), b: projN(backX, ny, topZ) },
    );
  }
  for (const fv of fTickVals) {
    const nz = normF(fv);
    if (nz < baseZ || nz > topZ) continue;
    backGridSegments.push(
      { a: projN(backX, backY, nz), b: projN(frontX, backY, nz) },
      { a: projN(backX, backY, nz), b: projN(backX, frontY, nz) },
    );
  }

  const kzDec = kzSpan < 10 ? 1 : 0;
  const kyDec = kySpan < 10 ? 1 : 0;
  const fDec = fSpan < 3 ? 2 : 1;

  const kzTicks: ProjectedAxisTick3D[] = kzTickVals.map((v) => {
    const nx = normKz(v);
    return {
      value: v,
      label: formatScientificNumber(v, kzDec),
      anchor: projN(nx, frontY, baseZ),
      tickEnd: projN(nx, frontY * 1.07, baseZ),
      labelPos: projN(nx, frontY * 1.18, baseZ),
    };
  });
  const kyTicks: ProjectedAxisTick3D[] = kyTickVals.map((v) => {
    const ny = normKy(v);
    return {
      value: v,
      label: formatScientificNumber(v, kyDec),
      anchor: projN(frontX, ny, baseZ),
      tickEnd: projN(frontX * 1.07, ny, baseZ),
      labelPos: projN(frontX * 1.18, ny, baseZ),
    };
  });
  const fOutX = fCornerX * 0.08;
  const fOutY = fCornerY * 0.08;
  const fTicks: ProjectedAxisTick3D[] = fTickVals
    .filter((v) => normF(v) >= baseZ - 0.05 && normF(v) <= topZ + 0.05)
    .map((v) => {
      const nz = normF(v);
      return {
        value: v,
        label: formatScientificNumber(v, fDec),
        anchor: projN(fCornerX, fCornerY, nz),
        tickEnd: projN(fCornerX + fOutX, fCornerY + fOutY, nz),
        labelPos: projN(fCornerX + fOutX * 2.2, fCornerY + fOutY * 2.2, nz),
      };
    });

  return {
    domain,
    quads,
    baseIfcSegments,
    roiBoxCorners,
    f0PlaneCorners,
    f0SurfaceContour,
    overlaid1DPoints,
    clipped1DPointCount,
    selectedMarker,
    axes: {
      origin: projN(-1, -1, baseZ),
      kzEnd: projN(1.08, -1, baseZ),
      kyEnd: projN(-1, 1.08, baseZ),
      fEnd: projN(-1, -1, 0.98),
    },
    cage: {
      backEdges,
      frontBaseEdges,
      backGridSegments,
      kzAxis: {
        start: projN(-1, frontY, baseZ),
        end: projN(1.08, frontY, baseZ),
        titlePos: projN(0, frontY * 1.34, baseZ),
        ticks: kzTicks,
      },
      kyAxis: {
        start: projN(frontX, -1, baseZ),
        end: projN(frontX, 1.08, baseZ),
        titlePos: projN(frontX * 1.34, 0, baseZ),
        ticks: kyTicks,
      },
      fAxis: {
        start: projN(fCornerX, fCornerY, baseZ),
        end: projN(fCornerX, fCornerY, topZ + 0.1),
        titlePos: projN(fCornerX, fCornerY, topZ + 0.18),
        ticks: fTicks,
      },
    },
  };
}

/** Generates a complete, runnable NumPy Python script matching ALL 6 spin-wave dispersion models & parameters. */
export function generateDispersionPythonSnippet(
  material: DispersionMaterialConfig,
  uiRegime: DispersionUiRegime,
  f0GHz: number,
  pathKind: DispersionPathKind,
): string {
  const gamma = material.gamma ?? DEFAULT_GAMMA_GHZ_PER_T;
  const meta = getDispersionModelMetadata(material.model);
  const physRegime = toPhysicsDispersionRegime(uiRegime, material.theta_H_deg);
  const cfg = getDispersionRegimeConfig(physRegime);
  const effectiveThetaHDeg = physRegime === "oop_fvmsw" ? 90 : material.theta_H_deg;
  const eq = solveSmitBeljersEquilibrium(
    material.H0_mT,
    effectiveThetaHDeg,
    material.Ms,
    material.Ku_perp_kJpm3,
    material.Hk_inplane_mT,
  );

  const header = [
    `# Fullmag Analyze Studio — ${meta.name}`,
    `# Reference: ${meta.citation}`,
    "import numpy as np",
    "",
    `model = "${material.model}"`,
    `Ms = ${material.Ms}  # A/m`,
    `Aex = ${material.Aex}  # J/m`,
    `H0_mT = ${material.H0_mT}  # mT`,
    `Hk_inplane_mT = ${material.Hk_inplane_mT}  # mT`,
    `Ku_perp_kJpm3 = ${material.Ku_perp_kJpm3}  # kJ/m^3`,
    `d_nm = ${material.d_nm}  # nm`,
    `D_int_mJpm2 = ${material.D_int_mJpm2}  # mJ/m^2 (Neel DMI)`,
    `D_bulk_mJpm2 = ${material.D_bulk_mJpm2}  # mJ/m^2 (Bloch DMI)`,
    `pinning = "${material.pinningMode}"`,
    `Ks_surf_mJpm2 = ${material.Ks_surf_mJpm2}  # mJ/m^2`,
    `subband_n = ${material.subbandIndex}`,
    `matrix_modes = ${material.matrixModeCount}`,
    `alpha = ${material.alpha}`,
    `gamma_GHz_T = ${gamma}`,
    `theta_H_deg = ${effectiveThetaHDeg}`,
    `theta_M_deg = ${eq.thetaMDeg.toFixed(6)}  # Smit-Beljers equilibrium`,
    `h_theta_T = ${eq.hTheta_T.toFixed(9)}  # Tangent polar Hessian curvature`,
    `h_phi_T = ${eq.hPhi_T.toFixed(9)}  # Tangent azimuthal Hessian curvature`,
    `mu0Meff_T = ${eq.mu0Meff_T.toFixed(9)}`,
    `regime = "${uiRegime}"`,
    `f0_GHz = ${f0GHz.toFixed(4)}`,
    `cut_path = "${pathKind}"`,
    "",
    "mu0 = 4e-7 * np.pi",
    "d_m = d_nm * 1e-9",
    "wM = gamma_GHz_T * mu0 * Ms",
    "alpha_ex = 2.0 * Aex / (mu0 * Ms**2)",
    "cos_M, sin_M = np.cos(np.deg2rad(theta_M_deg)), np.sin(np.deg2rad(theta_M_deg))",
    `kz = np.linspace(${(-cfg.kzMaxRadPerUm).toFixed(1)}, ${cfg.kzMaxRadPerUm.toFixed(1)}, 41) * 1e6`,
    `ky = np.linspace(${(-cfg.kyMaxRadPerUm).toFixed(1)}, ${cfg.kyMaxRadPerUm.toFixed(1)}, 41) * 1e6`,
    "KZ, KY = np.meshgrid(kz, ky)",
    "K = np.hypot(KZ, KY)",
    `fdm_dx_nm = ${material.fdmCellSizeNm && Number.isFinite(material.fdmCellSizeNm) && material.fdmCellSizeNm > 0 ? material.fdmCellSizeNm : "None"}`,
    "def eval_ex_k2(kz_m, ky_m):",
    "    if fdm_dx_nm is None:",
    "        return kz_m**2 + ky_m**2",
    "    dx = fdm_dx_nm * 1e-9",
    "    return (2.0 / dx * np.sin(0.5 * kz_m * dx))**2 + (2.0 / dx * np.sin(0.5 * ky_m * dx))**2",
  ];

  const rwHelper = [
    "",
    "def rado_weertman_mode(k_m, n):",
    "    kd = k_m * d_m",
    "    if pinning == 'unpinned' or (pinning == 'partial' and abs(Ks_surf_mJpm2) < 1e-6):",
    "        kap = n * np.pi / d_m",
    "        if n == 0:",
    "            p = 0.5 * kd if kd < 1e-5 else 1.0 - (1.0 - np.exp(-kd)) / kd",
    "        else:",
    "            frac = (k_m**2) / max(1e-30, k_m**2 + kap**2)",
    "            sgn = 1.0 if n % 2 == 0 else -1.0",
    "            surf = 0.0 if kd < 1e-5 else (2.0 * frac / kd) * (1.0 - sgn * np.exp(-kd))",
    "            p = max(0.0, min(1.0, frac * (1.0 - surf)))",
    "        return kap**2, p",
    "    if pinning == 'pinned':",
    "        m = n + 1",
    "        kap = m * np.pi / d_m",
    "        k2, kt2 = k_m**2, k_m**2 + kap**2",
    "        sgn = 1.0 if m % 2 == 0 else -1.0",
    "        t2 = 0.0 if kd < 1e-9 else (2.0 * k_m * kap**2 / (d_m * kt2**2)) * (1.0 - sgn * np.exp(-kd))",
    "        return kap**2, max(0.0, min(1.0, k2 / kt2 + t2))",
    "    xi = 0.5 * ((Ks_surf_mJpm2 * 1e-3) / max(1e-15, Aex)) * d_m",
    "    is_even = (n % 2 == 0)",
    "    if (n == 0 and xi < 0) or (n == 1 and xi < -1.0):",
    "        lo, hi = 1e-9, max(20.0, abs(xi) + 5.0)",
    "        for _ in range(64):",
    "            mid = 0.5 * (lo + hi)",
    "            val = (mid * np.tanh(mid) + xi) if is_even else (mid / np.tanh(mid) + xi)",
    "            if val < 0: lo = mid",
    "            else: hi = mid",
    "        v = 0.5 * (lo + hi)",
    "        kap = 2.0 * v / d_m",
    "        s = 1.0 if is_even else -1.0",
    "        e2v = np.exp(-2.0 * v)",
    "        n2 = 0.25 * ((1.0 - e2v**2) / kap + 2.0 * s * d_m * e2v)",
    "        phi1 = lambda z: (1.0 - 0.5*z + z*z/6.0) if abs(z) < 1e-5 else (1.0 - np.exp(-z)) / z",
    "        jtri = lambda z: (0.5 - z/6.0 + z*z/24.0) if abs(z) < 1e-4 else (1.0 - phi1(z)) / z",
    "        if kd < 1e-7:",
    "            p = 0.5 * k_m * (((1.0 - e2v) / kap)**2 / n2) if is_even else 0.0",
    "        else:",
    "            if abs(k_m - kap) * d_m > 1e-4:",
    "                i_same = k_m * d_m * (phi1(2*kap*d_m) - phi1((kap + k_m)*d_m)) / (k_m - kap)",
    "            else:",
    "                z = 2.0 * kap * d_m",
    "                j1 = d_m**2 * (1.0 - (1.0 + z) * np.exp(-z)) / (z**2)",
    "                j2 = d_m**3 * (2.0 - (2.0 + 2.0*z + z**2) * np.exp(-z)) / (z**3)",
    "                i_same = k_m * (j1 - 0.5 * (k_m - kap) * j2)",
    "            i_opp = 0.5 * k_m * d_m**2 * np.exp(-kap * d_m) * (jtri((k_m + kap)*d_m) + jtri((k_m - kap)*d_m))",
    "            p = max(0.0, min(1.0, 0.25 * (2.0 * i_same + 2.0 * s * i_opp) / n2))",
    "        return -(kap**2), p",
    "    lo = ((n if xi >= 0 else n - 1) * 0.5 * np.pi) + 1e-9",
    "    hi = (((n + 1) if xi >= 0 else n) * 0.5 * np.pi) - 1e-9",
    "    for _ in range(54):",
    "        mid = 0.5 * (lo + hi)",
    "        val = (mid * np.tan(mid) - xi) if is_even else (-mid / np.tan(mid) - xi)",
    "        if val < 0: lo = mid",
    "        else: hi = mid",
    "    u = 0.5 * (lo + hi)",
    "    kap = 2.0 * u / d_m",
    "    sinc2u = 1.0 if abs(2*u) < 1e-7 else np.sin(2*u) / (2*u)",
    "    nd = 1.0 + (sinc2u if is_even else -sinc2u)",
    "    kt2 = max(1e-30, k_m**2 + kap**2)",
    "    if kd < 1e-7:",
    "        p = 0.5 * k_m * (2.0 * d_m * np.sin(u)**2 / max(1e-12, u*u*nd)) if is_even else 0.0",
    "    else:",
    "        cu, su, em = np.cos(u), np.sin(u), np.exp(-kd)",
    "        cp = (k_m * cu - kap * su) if is_even else (k_m * su + kap * cu)",
    "        bp = (k_m * cu + kap * su - cp * em) if is_even else (k_m * su - kap * cu + cp * em)",
    "        p = max(0.0, min(1.0, k_m**2 / kt2 - (2.0 * k_m * cp * bp) / (d_m * nd * kt2**2)))",
    "    return kap**2, p",
  ];

  if (material.model === "herring_kittel") {
    return [
      ...header,
      "Om = gamma_GHz_T * max(0.0, h_phi_T) + wM * alpha_ex * eval_ex_k2(KZ, KY)",
      "sin2_tk = np.where(K > 0, 1.0 - (KZ * cos_M / np.maximum(K, 1e-12))**2, 1.0)",
      "f_GHz = np.sqrt(np.maximum(0.0, Om * (Om + wM * sin2_tk)))",
      "f_GHz = np.maximum(0.0, f_GHz + (gamma_GHz_T * 2.0 / Ms) * ((D_int_mJpm2 * 1e-3) * KY + (D_bulk_mJpm2 * 1e-3) * KZ) * cos_M)",
      'print(f"Herring-Kittel f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
    ].join("\n");
  }

  if (material.model === "exchange_only") {
    return [
      ...header,
      ...rwHelper,
      "f0 = gamma_GHz_T * np.sqrt(max(0.0, h_theta_T * h_phi_T))",
      "kap_sq, _ = rado_weertman_mode(0.0, subband_n)",
      "Dex = gamma_GHz_T * (2.0 * Aex / Ms)",
      "f_GHz = f0 + Dex * (eval_ex_k2(KZ, KY) + kap_sq)",
      "f_GHz = np.maximum(0.0, f_GHz + (gamma_GHz_T * 2.0 / Ms) * ((D_int_mJpm2 * 1e-3) * KY + (D_bulk_mJpm2 * 1e-3) * KZ) * cos_M)",
      'print(f"Exchange-only f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
    ].join("\n");
  }

  if (material.model === "damon_eshbach") {
    return [
      ...header,
      "",
      "def eval_damon_eshbach_point(kz_m, ky_m, n=subband_n):",
      "    k = np.hypot(kz_m, ky_m)",
      "    kd = k * d_m",
      "    if abs(theta_M_deg - 90.0) < 0.1:",
      "        wH = gamma_GHz_T * max(0.0, h_phi_T)",
      "        wTop = np.sqrt(max(wH*wH, wH*(wH + wM)))",
      "        if kd < 1e-9: return wH",
      "        lo, hi = 1e-11, 0.5*np.pi - 1e-11",
      "        for _ in range(54):",
      "            mid = 0.5 * (lo + hi)",
      "            u = mid + n * 0.5 * np.pi",
      "            if np.tan(mid) < kd / (2.0 * u): lo = mid",
      "            else: hi = mid",
      "        u = 0.5 * (lo + hi) + n * 0.5 * np.pi",
      "        neg_mu = (2.0 * u / kd)**2",
      "        return float(np.sqrt((wTop**2 + neg_mu * wH**2) / (1.0 + neg_mu)))",
      "    wH = max(1e-6, gamma_GHz_T * max(0.0, h_phi_T))",
      "    w02 = max(wH**2, gamma_GHz_T**2 * max(0.0, h_theta_T * h_phi_T))",
      "    w0 = np.sqrt(w02)",
      "    wMeff = max(0.0, w02 / wH - wH)",
      "    if k < 1e-12 or wMeff < 1e-12: return float(w0)",
      "    abs_sin = abs(ky_m) / k",
      "    sin2, cos2 = (ky_m / k)**2, (kz_m / k)**2",
      "    sin_c = np.sqrt(wH / (wH + wMeff))",
      "    if n == 0 and abs_sin > sin_c + 1e-12:",
      "        if cos2 < 1e-14:",
      "            return float(np.sqrt(w02 + 0.25 * wMeff**2 * (1.0 - np.exp(-2.0 * kd))))",
      "        wMax = 0.5 * (wH / abs_sin + (wH + wMeff) * abs_sin)",
      "        def res(w):",
      "            den = wH**2 - w**2",
      "            mu = (w02 - w**2) / den",
      "            nu = (w * wMeff) / den",
      "            p = np.sqrt(sin2 + cos2 / mu)",
      "            return (1.0 - nu**2 * sin2 + mu**2 * (p**2)) * np.tanh(p * kd) + 2.0 * mu * p",
      "        lo, hi = w0 * (1.0 + 1e-12), wMax",
      "        flo = res(lo)",
      "        for _ in range(60):",
      "            mid = 0.5 * (lo + hi)",
      "            fmid = res(mid)",
      "            if (flo <= 0 and fmid <= 0) or (flo >= 0 and fmid >= 0): lo, flo = mid, fmid",
      "            else: hi = mid",
      "        return float(0.5 * (lo + hi))",
      "    vol_n = (n - 1) if (n > 0 and abs_sin > sin_c + 1e-12) else n",
      "    wB = np.sqrt(wH * (wH + wMeff * sin2))",
      "    def phase(w):",
      "        den = wH**2 - w**2",
      "        mu = (w02 - w**2) / den",
      "        nu = (w * wMeff) / den",
      "        q = np.sqrt(max(0.0, -(sin2 + cos2 / mu)))",
      "        return q * kd - np.arctan2(-2.0 * mu * q, 1.0 - nu**2 * sin2 - mu**2 * q**2) - vol_n * np.pi",
      "    span = w0 - wB",
      "    lo, hi = wB + 1e-12 * span, w0 - 1e-12 * span",
      "    for _ in range(64):",
      "        mid = 0.5 * (lo + hi)",
      "        if phase(mid) < 0: lo = mid",
      "        else: hi = mid",
      "    return float(0.5 * (lo + hi))",
      "",
      "f_GHz = np.vectorize(eval_damon_eshbach_point)(KZ, KY)",
      'print(f"Damon-Eshbach f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
    ].join("\n");
  }

  if (material.model === "ks_matrix") {
    return [
      ...header,
      "",
      "def eval_ks_matrix_branches(kz_m, ky_m, N=matrix_modes):",
      "    k2 = kz_m**2 + ky_m**2",
      "    k2_ex = eval_ex_k2(kz_m, ky_m)",
      "    k = np.sqrt(k2)",
      "    kd = k * d_m",
      "    is_pinned = (pinning == 'pinned')",
      "    kappa = (np.arange(1, N + 1) if is_pinned else np.arange(N)) * np.pi / d_m",
      "    dmi = (gamma_GHz_T * 2.0 / Ms) * ((D_int_mJpm2 * 1e-3) * ky_m + (D_bulk_mJpm2 * 1e-3) * kz_m) * cos_M",
      "    if k < 1e-12:",
      "        ex = wM * alpha_ex * kappa**2",
      "        f = np.sqrt(np.maximum(0.0, (gamma_GHz_T * h_theta_T + ex) * (gamma_GHz_T * h_phi_T + ex)))",
      "        return np.sort(np.maximum(0.0, f + dmi))",
      "    cos_p, sin_p = kz_m / k, ky_m / k",
      "    P = np.zeros((N, N))",
      "    Q = np.zeros((N, N))",
      "    if is_pinned:",
      "        for n in range(N):",
      "            p = n + 1",
      "            kn, kn2, sgn_p = kappa[n], kappa[n]**2, (1.0 if p % 2 == 0 else -1.0)",
      "            for m in range(N):",
      "                km, km2 = kappa[m], kappa[m]**2",
      "                den = d_m * (k2 + kn2) * (k2 + km2)",
      "                if (n + m) % 2 == 0:",
      "                    diag = (k2 / (k2 + kn2)) if n == m else 0.0",
      "                    surf = 0.0 if kd < 1e-9 else (2.0 * k * kn * km / den) * (1.0 - sgn_p * np.exp(-kd))",
      "                    P[n, m] = np.clip(diag + surf, 0.0, 1.0) if n == m else surf",
      "                elif kd >= 1e-9:",
      "                    Q[n, m] = (2.0 * k * kn * km / den) * ((2.0 * k2 + kn2 + km2) / (kn2 - km2) + sgn_p * np.exp(-kd))",
      "    else:",
      "        for n in range(N):",
      "            cn = 1.0 if n == 0 else np.sqrt(2.0)",
      "            kn, sgn = kappa[n], (1.0 if n % 2 == 0 else -1.0)",
      "            for m in range(N):",
      "                cm, km = (1.0 if m == 0 else np.sqrt(2.0)), kappa[m]",
      "                if n == m:",
      "                    if n == 0: P[n, m] = 0.5 * kd if kd < 1e-5 else 1.0 - (1.0 - np.exp(-kd)) / kd",
      "                    else:",
      "                        fr = k2 / (k2 + kn**2)",
      "                        P[n, m] = fr * (1.0 - (0.0 if kd < 1e-5 else (2.0 * fr / kd) * (1.0 - sgn * np.exp(-kd))))",
      "                elif (n + m) % 2 == 0 and kd >= 1e-5:",
      "                    P[n, m] = -(k2/(k2+kn**2)) * (k2/(k2+km**2)) * (cn * cm / kd) * (1.0 - sgn * np.exp(-kd))",
      "                elif (n + m) % 2 == 1 and kd >= 1e-7:",
      "                    t1 = 2.0 * k * kn**2 / (d_m * (k2 + kn**2) * (kn**2 - km**2))",
      "                    t2 = k * k2 * (1.0 + sgn * np.exp(-kd)) / (d_m * (k2 + kn**2) * (k2 + km**2))",
      "                    Q[n, m] = cn * cm * (t1 - t2)",
      "    ex = wM * alpha_ex * (k2_ex + kappa**2)",
      "    A = np.diag(gamma_GHz_T * h_theta_T + ex) + wM * P * (sin_M**2 * cos_p**2 - cos_M**2) - 1j * wM * np.sin(2*np.deg2rad(theta_M_deg)) * cos_p * Q",
      "    B = np.diag(gamma_GHz_T * h_phi_T + ex) + wM * P * sin_p**2",
      "    C = -wM * P * sin_M * sin_p * cos_p + 1j * wM * cos_M * sin_p * Q",
      "    H = np.block([[A, C], [C.conj().T, B]])",
      "    L = np.linalg.cholesky(H)",
      "    Sigma = np.block([[np.zeros((N, N)), -1j * np.eye(N)], [1j * np.eye(N), np.zeros((N, N))]])",
      "    eigs = np.linalg.eigvalsh(L.conj().T @ Sigma @ L)",
      "    return np.sort(np.maximum(0.0, eigs[eigs > 0] + dmi))",
      "",
      "idx = min(matrix_modes - 1, subband_n)",
      "f_GHz = np.array([[eval_ks_matrix_branches(KZ[j, i], KY[j, i])[idx] for i in range(KZ.shape[1])] for j in range(KZ.shape[0])])",
      'print(f"KS-Matrix (N={matrix_modes}) f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
    ].join("\n");
  }

  if (material.model === "saf_bilayer") {
    const saf = material.saf;
    const safEq = solveSafEquilibriumAngles(
      material.H0_mT,
      material.Ms,
      material.d_nm,
      saf.Ms2,
      saf.d2_nm,
      saf.J1_mJpm2,
      saf.J2_mJpm2,
      material.Hk_inplane_mT,
      saf.Hk2_mT,
    );
    return [
      ...header,
      `Ms2 = ${saf.Ms2}  # A/m`,
      `Aex2 = ${saf.Aex2}  # J/m`,
      `d2_nm = ${saf.d2_nm}  # nm`,
      `ts_nm = ${saf.ts_nm}  # nm (spacer)`,
      `J1_mJpm2 = ${saf.J1_mJpm2}  # mJ/m^2 (bilinear IEC)`,
      `J2_mJpm2 = ${saf.J2_mJpm2}  # mJ/m^2 (biquadratic IEC)`,
      `Hk2_mT = ${saf.Hk2_mT}  # mT`,
      `branch = "${saf.branch}"  # Equilibrium: ${safEq.stateLabel}, H_sat_local=${safEq.Hsat_mT.toFixed(2)} mT`,
      `phi1, phi2 = np.deg2rad(${safEq.phi1Deg.toFixed(6)}), np.deg2rad(${safEq.phi2Deg.toFixed(6)})`,
      "",
      "d1, d2, ts = d_nm * 1e-9, d2_nm * 1e-9, ts_nm * 1e-9",
      "J1, J2 = J1_mJpm2 * 1e-3, J2_mJpm2 * 1e-3",
      "H0_T, Bk1, Bk2 = H0_mT * 1e-3, Hk_inplane_mT * 1e-3, Hk2_mT * 1e-3",
      "dphi = phi1 - phi2",
      "cosD, cos2D = np.cos(dphi), np.cos(2.0 * dphi)",
      "sNorm = np.sqrt(Ms * d1 * Ms2 * d2)",
      "BiecX1, BiecX2 = (J1 * cosD + 2.0 * J2 * cosD**2) / (Ms * d1), (J1 * cosD + 2.0 * J2 * cosD**2) / (Ms2 * d2)",
      "BiecY1, BiecY2 = (J1 * cosD + 2.0 * J2 * cos2D) / (Ms * d1), (J1 * cosD + 2.0 * J2 * cos2D) / (Ms2 * d2)",
      "Ku1 = Ku_perp_kJpm3 * 1e3",
      "wEff1, wEff2 = gamma_GHz_T * (mu0 * Ms - 2.0 * Ku1 / Ms), gamma_GHz_T * (mu0 * Ms2 - 2.0 * Ku1 / Ms2)",
      "wM1, wM2 = gamma_GHz_T * mu0 * Ms, gamma_GHz_T * mu0 * Ms2",
      "wExXX = -gamma_GHz_T * (J1 + 2.0 * J2 * cosD) / sNorm",
      "wExYY = -gamma_GHz_T * (J1 * cosD + 2.0 * J2 * cos2D) / sNorm",
      "J2_sym = np.array([[0,0,1,0],[0,0,0,1],[1,0,0,0],[0,1,0,0]], dtype=float)",
      "",
      "def eval_saf_point(kz_m, ky_m):",
      "    k = np.hypot(kz_m, ky_m)",
      "    k2_ex = eval_ex_k2(kz_m, ky_m)",
      "    phiK = np.arctan2(ky_m, kz_m)",
      "    sin1 = np.sin(phiK - phi1) if k > 1e-12 else 0.0",
      "    sin2 = np.sin(phiK - phi2) if k > 1e-12 else 0.0",
      "    P1 = 0.5*k*d1 if k*d1 < 1e-5 else 1.0 - (1.0 - np.exp(-k*d1)) / (k*d1)",
      "    P2 = 0.5*k*d2 if k*d2 < 1e-5 else 1.0 - (1.0 - np.exp(-k*d2)) / (k*d2)",
      "    g = (((1.0 - np.exp(-k*d1)) * (1.0 - np.exp(-k*d2))) / (2.0 * k)) * np.exp(-k * ts) if k > 1e-12 else 0.0",
      "    wDip12 = gamma_GHz_T * mu0 * (Ms * Ms2 * g) / sNorm",
      "    Om1x = gamma_GHz_T * (H0_T * np.cos(phi1) + Bk1 * np.cos(phi1)**2 + BiecX1 + (2.0 * Aex / Ms) * k2_ex)",
      "    Om2x = gamma_GHz_T * (H0_T * np.cos(phi2) + Bk2 * np.cos(phi2)**2 + BiecX2 + (2.0 * Aex2 / Ms2) * k2_ex)",
      "    Om1y = gamma_GHz_T * (H0_T * np.cos(phi1) + Bk1 * np.cos(2.0 * phi1) + BiecY1 + (2.0 * Aex / Ms) * k2_ex)",
      "    Om2y = gamma_GHz_T * (H0_T * np.cos(phi2) + Bk2 * np.cos(2.0 * phi2) + BiecY2 + (2.0 * Aex2 / Ms2) * k2_ex)",
      "    H = np.array([",
      "        [Om1x + wEff1 - wM1 * P1, wExXX - wDip12, 0.0, -wDip12 * sin2],",
      "        [wExXX - wDip12, Om2x + wEff2 - wM2 * P2, wDip12 * sin1, 0.0],",
      "        [0.0, wDip12 * sin1, Om1y + wM1 * P1 * sin1**2, wExYY + wDip12 * sin1 * sin2],",
      "        [-wDip12 * sin2, 0.0, wExYY + wDip12 * sin1 * sin2, Om2y + wM2 * P2 * sin2**2],",
      "    ], dtype=float)",
      "    try: L = np.linalg.cholesky(H)",
      "    except np.linalg.LinAlgError: L = np.linalg.cholesky(H + 1e-4 * np.eye(4))",
      "    pos = np.sort(np.linalg.eigvalsh(L.T @ J2_sym @ L))[2:]",
      "    dmi = (gamma_GHz_T * 2.0 * (D_int_mJpm2 * 1e-3) / (0.5 * (Ms + Ms2))) * (0.5 * (np.cos(phi1) + np.cos(phi2))) * ky_m",
      "    return float(max(0.0, (pos[1] if branch == 'optical' else pos[0]) + dmi))",
      "",
      "f_GHz = np.vectorize(eval_saf_point)(KZ, KY)",
      `print(f"SAF ({branch}, H_sat=${safEq.Hsat_mT.toFixed(2)} mT) f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")`,
    ].join("\n");
  }

  // Default: ks_diagonal with full Smit-Beljers tangent Hessian + exact Rado-Weertman pinning
  return [
    ...header,
    ...rwHelper,
    "",
    "def eval_ks_diagonal_point(kz_m, ky_m, n=subband_n):",
    "    k2 = kz_m**2 + ky_m**2",
    "    k2_ex = eval_ex_k2(kz_m, ky_m)",
    "    k = np.sqrt(k2)",
    "    kap_sq, pnn = rado_weertman_mode(k, n)",
    "    ex = wM * alpha_ex * (k2_ex + kap_sq)",
    "    cos_p = kz_m / k if k > 1e-12 else 1.0",
    "    sin_p = ky_m / k if k > 1e-12 else 0.0",
    "    Ftt = gamma_GHz_T * h_theta_T + ex + wM * pnn * (sin_M**2 * cos_p**2 - cos_M**2)",
    "    Fpp = gamma_GHz_T * h_phi_T + ex + wM * pnn * sin_p**2",
    "    Ftp = -wM * pnn * sin_M * sin_p * cos_p",
    "    f = np.sqrt(max(0.0, Ftt * Fpp - Ftp**2))",
    "    dmi = (gamma_GHz_T * 2.0 / Ms) * ((D_int_mJpm2 * 1e-3) * ky_m + (D_bulk_mJpm2 * 1e-3) * kz_m) * cos_M",
    "    return float(max(0.0, f + dmi))",
    "",
    "f_GHz = np.vectorize(eval_ks_diagonal_point)(KZ, KY)",
    'print(f"KS-Diagonal f(0) = {f_GHz[20, 20]:.4f} GHz, max = {f_GHz.max():.4f} GHz")',
  ].join("\n");
}

// ============================================================================
// Finite-Sample FEM Volume-Weighted Fourier Dispersion Spectrum I(k, f)
// ============================================================================

export interface NativeEigenFourierSpectrumMode {
  readonly modeIndex: number;
  readonly modeId?: string;
  readonly frequencyGHz: number;
  readonly frequencyImagGHz?: number | null;
  readonly intensityTotal: readonly number[];
  readonly intensityByComponent: Readonly<Record<string, readonly number[]>>;
  readonly amplitudesRealByComponent?: Readonly<Record<string, readonly number[]>>;
  readonly amplitudesImagByComponent?: Readonly<Record<string, readonly number[]>>;
  readonly fieldAvailable?: boolean;
}

export interface NativeEigenFourierSpectrumPayload {
  readonly schemaVersion?: string;
  readonly weighting: string;
  readonly normalization?: string;
  readonly observable?: string;
  readonly observableUnit?: string;
  readonly window?: string;
  readonly phaseConvention?: string;
  readonly phaseOriginM?: readonly [number, number, number];
  readonly totalWeightM3?: number;
  readonly regionId?: string;
  readonly kGrid?: Readonly<Record<string, unknown>>;
  readonly projectionNodes?: Readonly<Record<string, unknown>>;
  readonly runId?: string;
  readonly generationId?: string;
  readonly artifactRevision?: string;
  readonly stageId?: string;
  readonly solvedModeCount?: number;
  readonly requestedModeCount?: number;
  readonly windowFrequencyMaxHz?: number;
  readonly highestModeFrequencyHz?: number;
  readonly spectrumTruncatedByModeCount?: boolean;
  readonly components: readonly string[];
  readonly kVectorsRadPerM: readonly (readonly [number, number, number])[];
  readonly modes: readonly NativeEigenFourierSpectrumMode[];
}

export interface RankedFourierKModeCandidate {
  readonly modeIndex: number;
  readonly modeId: string;
  readonly frequencyGHz: number;
  readonly frequencyImagGHz: number | null;
  readonly weight: number;
  readonly phaseAlignmentRad: number;
  readonly clusterId: number;
  readonly clusterSize: number;
  readonly clusterSampledPowerSum: number;
  readonly fieldAvailable?: boolean;
}

export interface RankedFourierKCluster {
  readonly clusterId: number;
  readonly modeIndices: readonly number[];
  readonly modeIds: readonly string[];
  readonly centerFrequencyGHz: number;
  readonly sampledPowerSum: number;
}

export interface FourierKRankingResult {
  readonly requestedKRadPerM: readonly [number, number, number];
  readonly resolvedKRadPerM: readonly [number, number, number];
  readonly resolvedKIndex: number;
  readonly kDistanceRadPerM: number;
  readonly samplingMode: "exact_grid_sample" | "nearest_grid_sample";
  readonly normalization: string;
  readonly schemaVersion: string;
  readonly runId?: string;
  readonly generationId?: string;
  readonly component: string;
  readonly candidates: readonly RankedFourierKModeCandidate[];
  readonly clusters: readonly RankedFourierKCluster[];
}

export interface FourierDispersionModePeak {
  readonly modeIndex: number;
  readonly frequencyGHz: number;
  readonly kCoordRadPerUm: number;
  readonly peakIntensity: number;
  /** Integral of sampled Fourier intensity over the displayed k coordinate; units are intensity × rad/μm. */
  readonly integratedIntensityRadPerUm: number;
  /** Opposite-k coordinate when a sampled full-vector `-k` mirror exists; otherwise null. */
  readonly mirrorKCoordRadPerUm: number | null;
  /** Exact sampled primary wavevector in rad/m. */
  readonly kVectorRadPerM: readonly [number, number, number];
  /** Exact sampled mirror wavevector in rad/m, when present. */
  readonly mirrorKVectorRadPerM: readonly [number, number, number] | null;
  /** Spectral intensity ratio `I(-k_peak) / I(k_peak)` in `[0, 1]`. */
  readonly mirrorIntensityRatio: number;
}

export interface FourierDispersionSpectrumGrid {
  /** Sorted plotting coordinates: signed projection for a line, path arclength otherwise (rad/um). */
  readonly kAxisRadPerUm: readonly number[];
  /** Voronoi display-cell boundaries around exact samples; a single sample has zero width. */
  readonly kCellEdgesRadPerUm: readonly number[];
  readonly kCoordinatesKind: WavevectorCoordinateKind;
  readonly kAxisDirection: readonly [number, number, number] | null;
  readonly kAxisOriginRadPerM: readonly [number, number, number] | null;
  /** Exact vectors and source indices in plotting-column order. */
  readonly kVectorsRadPerM: readonly (readonly [number, number, number])[];
  readonly kSampleIndices: readonly number[];
  readonly axisLabel: string;
  readonly freqAxisGHz: readonly number[];
  /** Row-major `[nK, nF]` linear intensity normalized to `[0, 1]`. */
  readonly linearValues: Float64Array;
  /** Row-major `[nK, nF]` log10 intensity normalized to `[0, 1]` across `dynamicRangeDb`. */
  readonly logValues: Float64Array;
  readonly nK: number;
  readonly nF: number;
  readonly fMinGHz: number;
  readonly fMaxGHz: number;
  readonly kMinRadPerUm: number;
  readonly kMaxRadPerUm: number;
  readonly maxRawIntensity: number;
  readonly dynamicRangeDb: number;
  /** Modes with no valid requested component array; those modes contribute zero, never total power. */
  readonly missingComponentModeCount: number;
  readonly modePeaks: readonly FourierDispersionModePeak[];
  readonly heatmap1D: Dispersion1DHeatmapData;
  readonly simulated1DPoints: readonly Dispersion1DSimulatedPoint[];
}

export function parseNativeFourierSpectrumPayload(
  raw: unknown,
  context?: {
    readonly runId?: string;
    readonly generationId?: string;
    readonly artifactRevision?: string;
    readonly stageId?: string;
  },
): NativeEigenFourierSpectrumPayload | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const schemaVersion =
    obj.schema_version === "eigen_fourier_spectrum.v1" ||
    obj.schema_version === "eigen_fourier_spectrum.v2"
      ? obj.schema_version
      : null;
  if (!schemaVersion) return null;
  const rawK = obj.k_vectors_rad_per_m;
  const rawModes = obj.modes;
  if (!Array.isArray(rawK) || rawK.length < 1 || !Array.isArray(rawModes) || rawModes.length === 0) {
    return null;
  }

  const kVectors: [number, number, number][] = [];
  for (let i = 0; i < rawK.length; i++) {
    const entry = rawK[i];
    if (!Array.isArray(entry) || entry.length < 3) return null;
    const kx = Number(entry[0]);
    const ky = Number(entry[1]);
    const kz = Number(entry[2]);
    if (!Number.isFinite(kx) || !Number.isFinite(ky) || !Number.isFinite(kz)) return null;
    kVectors.push([kx, ky, kz]);
  }

  const components = Array.isArray(obj.components)
    ? obj.components.filter((c): c is string => typeof c === "string")
    : [];

  const parseComponentRecord = (
    rawMap: unknown,
    nonNegativeOnly: boolean,
  ): Record<string, readonly number[]> | undefined => {
    if (!rawMap || typeof rawMap !== "object") return undefined;
    const out: Record<string, readonly number[]> = {};
    let count = 0;
    for (const [key, arr] of Object.entries(rawMap as Record<string, unknown>)) {
      if (Array.isArray(arr) && arr.length === kVectors.length) {
        const parsedArr: number[] = new Array(kVectors.length);
        for (let j = 0; j < kVectors.length; j++) {
          const v = Number(arr[j]);
          parsedArr[j] = Number.isFinite(v) && (!nonNegativeOnly || v > 0) ? v : 0;
        }
        out[key] = parsedArr;
        count++;
      }
    }
    return count > 0 ? out : undefined;
  };

  const modes: NativeEigenFourierSpectrumMode[] = [];
  for (let i = 0; i < rawModes.length; i++) {
    const item = rawModes[i];
    if (!item || typeof item !== "object") continue;
    const rec = item as Record<string, unknown>;
    const freqHz = Number(rec.frequency_hz);
    const total = rec.intensity_total;
    if (!Number.isFinite(freqHz) || !Array.isArray(total) || total.length !== kVectors.length) {
      continue;
    }
    const intensityTotal: number[] = new Array(kVectors.length);
    for (let j = 0; j < kVectors.length; j++) {
      const v = Number(total[j]);
      intensityTotal[j] = Number.isFinite(v) && v > 0 ? v : 0;
    }
    const byComp = parseComponentRecord(rec.intensity_by_component, true) ?? {};
    const ampsRe = parseComponentRecord(rec.amplitudes_real_by_component, false);
    const ampsIm = parseComponentRecord(rec.amplitudes_imag_by_component, false);
    const imagHz = rec.frequency_imag_hz != null ? Number(rec.frequency_imag_hz) : Number.NaN;
    const modeIndex = Number.isFinite(Number(rec.mode_index)) ? Number(rec.mode_index) : i;
    const modeId =
      typeof rec.mode_id === "string" && rec.mode_id.trim().length > 0
        ? rec.mode_id
        : `mode-${String(Math.max(0, Math.round(modeIndex))).padStart(4, "0")}`;
    modes.push({
      modeIndex,
      modeId,
      frequencyGHz: freqHz * 1e-9,
      frequencyImagGHz: Number.isFinite(imagHz) ? imagHz * 1e-9 : null,
      intensityTotal,
      intensityByComponent: byComp,
      ...(ampsRe ? { amplitudesRealByComponent: ampsRe } : {}),
      ...(ampsIm ? { amplitudesImagByComponent: ampsIm } : {}),
      ...(typeof rec.field_available === "boolean"
        ? { fieldAvailable: rec.field_available }
        : {}),
    });
  }

  if (modes.length === 0) return null;
  const normalization =
    typeof obj.normalization === "string"
      ? obj.normalization
      : schemaVersion === "eigen_fourier_spectrum.v2"
        ? "v2_volume_weighted_mean"
        : "v1_fem_volume";
  const resolvedRunId =
    typeof obj.run_id === "string" && obj.run_id.trim().length > 0
      ? obj.run_id
      : context?.runId;
  const resolvedGenerationId =
    typeof obj.generation_id === "string" && obj.generation_id.trim().length > 0
      ? obj.generation_id
      : context?.generationId;
  const phaseOriginRaw = obj.phase_origin_m;
  const phaseOrigin = Array.isArray(phaseOriginRaw) && phaseOriginRaw.length === 3
    ? phaseOriginRaw.map(Number)
    : null;
  const resolvedPhaseOrigin = phaseOrigin && phaseOrigin.every(Number.isFinite)
    ? phaseOrigin as [number, number, number]
    : undefined;
  const totalWeight = Number(obj.total_weight_m3);
  const kGrid = obj.k_grid && typeof obj.k_grid === "object" && !Array.isArray(obj.k_grid)
    ? obj.k_grid as Record<string, unknown>
    : undefined;
  const projectionNodes = obj.projection_nodes && typeof obj.projection_nodes === "object" && !Array.isArray(obj.projection_nodes)
    ? obj.projection_nodes as Record<string, unknown>
    : undefined;
  const solvedModeCount = Number(obj.solved_mode_count);
  const requestedModeCount = Number(obj.requested_mode_count);
  const windowFrequencyMaxHz = Number(obj.window_frequency_max_hz);
  const highestModeFrequencyHz = Number(obj.highest_mode_frequency_hz);
  return {
    schemaVersion,
    weighting: typeof obj.weighting === "string" ? obj.weighting : "fem_volume",
    normalization,
    ...(typeof obj.observable === "string" ? { observable: obj.observable } : {}),
    ...(typeof obj.observable_unit === "string" ? { observableUnit: obj.observable_unit } : {}),
    ...(typeof obj.window === "string" ? { window: obj.window } : {}),
    ...(typeof obj.phase_convention === "string" ? { phaseConvention: obj.phase_convention } : {}),
    ...(resolvedPhaseOrigin ? { phaseOriginM: resolvedPhaseOrigin } : {}),
    ...(Number.isFinite(totalWeight) && totalWeight >= 0 ? { totalWeightM3: totalWeight } : {}),
    ...(typeof obj.region_id === "string" ? { regionId: obj.region_id } : {}),
    ...(kGrid ? { kGrid } : {}),
    ...(projectionNodes ? { projectionNodes } : {}),
    ...(resolvedRunId ? { runId: resolvedRunId } : {}),
    ...(resolvedGenerationId ? { generationId: resolvedGenerationId } : {}),
    ...(context?.artifactRevision ? { artifactRevision: context.artifactRevision } : {}),
    ...(context?.stageId ? { stageId: context.stageId } : {}),
    ...(Number.isInteger(solvedModeCount) && solvedModeCount >= 0 ? { solvedModeCount } : {}),
    ...(Number.isInteger(requestedModeCount) && requestedModeCount > 0 ? { requestedModeCount } : {}),
    ...(Number.isFinite(windowFrequencyMaxHz) && windowFrequencyMaxHz > 0
      ? { windowFrequencyMaxHz }
      : {}),
    ...(Number.isFinite(highestModeFrequencyHz) && highestModeFrequencyHz >= 0
      ? { highestModeFrequencyHz }
      : {}),
    ...(typeof obj.spectrum_truncated_by_mode_count === "boolean"
      ? { spectrumTruncatedByModeCount: obj.spectrum_truncated_by_mode_count }
      : {}),
    components,
    kVectorsRadPerM: kVectors,
    modes,
  };
}

const defaultFourierGrids = new WeakMap<
  NativeEigenFourierSpectrumPayload,
  FourierDispersionSpectrumGrid
>();

export function getDefaultFourierDispersionHeatmap(
  payload: NativeEigenFourierSpectrumPayload,
): FourierDispersionSpectrumGrid {
  const cached = defaultFourierGrids.get(payload);
  if (cached) return cached;

  const grid = buildFourierDispersionHeatmap(payload, {
    kernel: "gaussian",
    broadeningGHz: 0.015,
  });
  defaultFourierGrids.set(payload, grid);
  return grid;
}

/**
 * Synthesizes a broadened finite-sample spectrum I(k, f) from the saved
 * spatial Fourier projections.
 */
export function buildFourierDispersionHeatmap(
  payload: NativeEigenFourierSpectrumPayload,
  options: {
    readonly component?: string;
    readonly broadeningGHz?: number;
    readonly kernel?: "gaussian" | "lorentzian";
    readonly nFreqBins?: number;
    readonly dynamicRangeDb?: number;
  } = {},
): FourierDispersionSpectrumGrid {
  const nK = payload.kVectorsRadPerM.length;
  const path = computeBlochPathCoordinatesRadPerUm(payload.kVectorsRadPerM);
  const orderedIndices = payload.kVectorsRadPerM
    .map((_, index) => index)
    .sort((a, b) => {
      const delta = path.coordsRadPerUm[a]! - path.coordsRadPerUm[b]!;
      return delta !== 0 ? delta : a - b;
    });
  const kAxisRadPerUm = orderedIndices.map((index) => path.coordsRadPerUm[index]!);
  const kVectorsRadPerM = orderedIndices.map((index) => payload.kVectorsRadPerM[index]!);
  const kMin = kAxisRadPerUm.length > 0 ? kAxisRadPerUm[0]! : 0;
  const kMax = kAxisRadPerUm.length > 0 ? kAxisRadPerUm[kAxisRadPerUm.length - 1]! : 0;
  const kCellEdgesRadPerUm: number[] = [];
  if (kAxisRadPerUm.length === 1) {
    // One exact k sample has no inferable bandwidth; keep a zero-width cell.
    kCellEdgesRadPerUm.push(kAxisRadPerUm[0]!, kAxisRadPerUm[0]!);
  } else if (kAxisRadPerUm.length > 1) {
    kCellEdgesRadPerUm.push(kAxisRadPerUm[0]! - (kAxisRadPerUm[1]! - kAxisRadPerUm[0]!) / 2);
    for (let i = 1; i < kAxisRadPerUm.length; i++) {
      kCellEdgesRadPerUm.push((kAxisRadPerUm[i - 1]! + kAxisRadPerUm[i]!) / 2);
    }
    const last = kAxisRadPerUm.length - 1;
    kCellEdgesRadPerUm.push(kAxisRadPerUm[last]! + (kAxisRadPerUm[last]! - kAxisRadPerUm[last - 1]!) / 2);
  }
  const axisLabel = path.axisLabel;

  let rawFMin = Number.POSITIVE_INFINITY;
  let rawFMax = Number.NEGATIVE_INFINITY;
  for (let m = 0; m < payload.modes.length; m++) {
    const f = payload.modes[m]!.frequencyGHz;
    if (f < rawFMin) rawFMin = f;
    if (f > rawFMax) rawFMax = f;
  }
  const fSpan = Math.max(0.5, rawFMax - rawFMin);
  const fMinGHz = Math.max(0, Math.floor((rawFMin - 0.12 * fSpan) * 4) / 4);
  const fMaxGHz = Math.ceil((rawFMax + 0.14 * fSpan) * 4) / 4;

  const nF = Math.max(48, Math.min(900, options.nFreqBins ?? 360));
  const gamma = Math.max(0.003, Math.min(1.0, options.broadeningGHz ?? 0.04));
  const gammaSq = gamma * gamma;
  const kernel = options.kernel ?? "lorentzian";
  const dynamicRangeDb = Math.max(10, Math.min(60, options.dynamicRangeDb ?? 35));
  const selectedComp = options.component && options.component !== "total" ? options.component : null;
  let missingComponentModeCount = 0;

  const freqAxisGHz: number[] = new Array(nF);
  for (let jf = 0; jf < nF; jf++) {
    freqAxisGHz[jf] = fMinGHz + ((fMaxGHz - fMinGHz) * jf) / (nF - 1);
  }

  const rawGrid = new Float64Array(nK * nF);
  const modePeaks: FourierDispersionModePeak[] = [];
  const simulated1DPoints: Dispersion1DSimulatedPoint[] = [];

  for (let m = 0; m < payload.modes.length; m++) {
    const mode = payload.modes[m]!;
    const componentWeights = selectedComp ? mode.intensityByComponent[selectedComp] : undefined;
    if (selectedComp && (!componentWeights || componentWeights.length !== nK)) {
      missingComponentModeCount += 1;
    }
    const weights = selectedComp
      ? componentWeights && componentWeights.length === nK
        ? componentWeights
        : new Array<number>(nK).fill(0)
      : mode.intensityTotal;
    const f0 = mode.frequencyGHz;

    let bestIdx = 0;
    let bestVal = -1;
    let integratedIntensityRadPerUm = 0;
    for (let displayIndex = 0; displayIndex < nK; displayIndex++) {
      const sourceIndex = orderedIndices[displayIndex]!;
      const w = weights[sourceIndex] ?? 0;
      const cellWidth = Math.max(0, kCellEdgesRadPerUm[displayIndex + 1]! - kCellEdgesRadPerUm[displayIndex]!);
      integratedIntensityRadPerUm += w * cellWidth;
      if (w > bestVal) {
        bestVal = w;
        bestIdx = displayIndex;
      }
    }
    const peakK = kAxisRadPerUm[bestIdx] ?? 0;
    // Mirror matching uses full physical vectors, independent of sample order.
    const bestVec = kVectorsRadPerM[bestIdx]!;
    const bestVecNorm = Math.hypot(bestVec[0], bestVec[1], bestVec[2]);
    const oppositeTol = Math.max(1e-6 * bestVecNorm, 1e-3);
    let mirrorIdx = -1;
    let bestOppDist = oppositeTol;
    if (bestVecNorm > 1e-3) {
      for (let ik = 0; ik < nK; ik++) {
        if (ik === bestIdx) continue;
        const cand = kVectorsRadPerM[ik]!;
        const dist = Math.hypot(
          cand[0] + bestVec[0],
          cand[1] + bestVec[1],
          cand[2] + bestVec[2],
        );
        if (dist <= bestOppDist) {
          bestOppDist = dist;
          mirrorIdx = ik;
        }
      }
    }
    const mirrorVal = mirrorIdx >= 0 && mirrorIdx < nK ? (weights[orderedIndices[mirrorIdx]!] ?? 0) : 0;
    const mirrorIntensityRatio =
      bestVal > 0 && mirrorIdx >= 0 ? Math.min(1, Math.max(0, mirrorVal / bestVal)) : 0;
    const mirrorKCoordRadPerUm =
      path.coordinatesKind === "signed_projection" && Math.abs(peakK) > 0.25 &&
      mirrorIdx >= 0 && mirrorIntensityRatio >= 0.35
        ? (kAxisRadPerUm[mirrorIdx] ?? null)
        : null;
    const mirrorVector = mirrorKCoordRadPerUm !== null ? kVectorsRadPerM[mirrorIdx]! : null;
    modePeaks.push({
      modeIndex: mode.modeIndex,
      frequencyGHz: f0,
      kCoordRadPerUm: peakK,
      peakIntensity: Math.max(0, bestVal),
      kVectorRadPerM: bestVec,
      mirrorKVectorRadPerM: mirrorVector,
      integratedIntensityRadPerUm,
      mirrorKCoordRadPerUm,
      mirrorIntensityRatio,
    });
    if (bestVal > 0) {
      simulated1DPoints.push({
        kCoordRadPerUm: peakK,
        kxRadPerUm: bestVec[0] * 1e-6,
        kzRadPerUm: bestVec[2] * 1e-6,
        kyRadPerUm: bestVec[1] * 1e-6,
        freqGHz: f0,
        intensity: bestVal,
      });
      if (mirrorKCoordRadPerUm !== null && mirrorIntensityRatio >= 0.6) {
        simulated1DPoints.push({
          kCoordRadPerUm: mirrorKCoordRadPerUm,
          kxRadPerUm: mirrorVector![0] * 1e-6,
          kzRadPerUm: mirrorVector![2] * 1e-6,
          kyRadPerUm: mirrorVector![1] * 1e-6,
          freqGHz: f0,
          intensity: mirrorVal,
        });
      }
    }

    // Precompute frequency lineshape profile for this mode (Gaussian or Lorentzian)
    const profile = new Float64Array(nF);
    if (kernel === "gaussian") {
      const invTwoSigmaSq = 0.5 / gammaSq;
      for (let jf = 0; jf < nF; jf++) {
        const df = freqAxisGHz[jf]! - f0;
        profile[jf] = Math.exp(-df * df * invTwoSigmaSq);
      }
    } else {
      for (let jf = 0; jf < nF; jf++) {
        const df = freqAxisGHz[jf]! - f0;
        profile[jf] = gammaSq / (df * df + gammaSq);
      }
    }
    for (let displayIndex = 0; displayIndex < nK; displayIndex++) {
      const sourceIndex = orderedIndices[displayIndex]!;
      const w = weights[sourceIndex] ?? 0;
      if (w <= 0) continue;
      const rowOffset = displayIndex * nF;
      for (let jf = 0; jf < nF; jf++) {
        rawGrid[rowOffset + jf] = rawGrid[rowOffset + jf]! + w * profile[jf]!;
      }
    }
  }

  let maxRawIntensity = 0;
  for (let i = 0; i < rawGrid.length; i++) {
    const v = rawGrid[i]!;
    if (v > maxRawIntensity) maxRawIntensity = v;
  }

  const linearValues = new Float64Array(nK * nF);
  const logValues = new Float64Array(nK * nF);
  const invMax = maxRawIntensity > 0 ? 1 / maxRawIntensity : 0;
  const floorLin = Math.pow(10, -dynamicRangeDb / 10);

  for (let i = 0; i < rawGrid.length; i++) {
    const norm = Math.max(0, Math.min(1, rawGrid[i]! * invMax));
    linearValues[i] = norm;
    if (norm <= floorLin) {
      logValues[i] = 0;
    } else {
      const db = 10 * Math.log10(norm);
      logValues[i] = Math.max(0, Math.min(1, (db + dynamicRangeDb) / dynamicRangeDb));
    }
  }

  return {
    kAxisRadPerUm,
    kCellEdgesRadPerUm,
    kCoordinatesKind: path.coordinatesKind,
    kAxisDirection: path.directionUnit,
    kAxisOriginRadPerM: path.originRadPerM,
    kVectorsRadPerM,
    kSampleIndices: orderedIndices,
    axisLabel,
    freqAxisGHz,
    linearValues,
    logValues,
    nK,
    nF,
    fMinGHz,
    fMaxGHz,
    kMinRadPerUm: kMin,
    kMaxRadPerUm: kMax,
    maxRawIntensity,
    dynamicRangeDb,
    missingComponentModeCount,
    modePeaks,
    heatmap1D: {
      kAxisRadPerUm,
      freqAxisGHz,
      values: logValues,
      nK,
      nF,
      label: `FEM Fourier (${payload.modes.length} modes)`,
    },
    simulated1DPoints,
  };
}

/**
 * Resolves the nearest physical eigenmode peak in `(k, f)` for a FEM Fourier
 * dispersion heatmap. Only mirrors a mode peak to `-k` when the actual Fourier
 * spectrum has significant symmetric twin weight (`mirrorKCoordRadPerUm !== null`),
 * preventing asymmetric / nonreciprocal `+k` vs `-k` modes from falsely collapsing
 * onto one another, while tagging symmetric `k=0` standing-wave twin peaks.
 */
export function pickNearestFourierMode(
  grid: FourierDispersionSpectrumGrid,
  kRadPerUm: number,
  freqGHz: number,
  options: {
    readonly payload?: NativeEigenFourierSpectrumPayload | null;
    readonly viewKMin?: number;
    readonly viewKMax?: number;
    readonly viewFMin?: number;
    readonly viewFMax?: number;
    readonly axisLabel?: WavevectorAxisLabel;
    readonly axisUnit?: readonly [number, number, number];
  } = {},
): SelectedFourierMode | null {
  const kMin = options.viewKMin ?? grid.kMinRadPerUm;
  const kMax = options.viewKMax ?? grid.kMaxRadPerUm;
  const fMin = options.viewFMin ?? grid.fMinGHz;
  const fMax = options.viewFMax ?? grid.fMaxGHz;
  const kSpan = Math.max(1e-6, kMax - kMin);
  const fSpan = Math.max(1e-6, fMax - fMin);

  const gridAxisLabel: WavevectorAxisLabel = grid.kCoordinatesKind === "path_arclength"
    ? "k-path s"
    : grid.axisLabel.startsWith("k_x")
      ? "k_x"
      : grid.axisLabel.startsWith("k_y")
        ? "k_y"
        : grid.axisLabel.startsWith("k_z")
          ? "k_z"
          : "k";
  const axisLabel: WavevectorAxisLabel = options.axisLabel ?? gridAxisLabel;

  let best: { mode: SelectedFourierMode; distSq: number } | null = null;
  for (let i = 0; i < grid.modePeaks.length; i++) {
    const pk = grid.modePeaks[i]!;
    if (pk.peakIntensity <= 0) continue;
    const df = (pk.frequencyGHz - freqGHz) / fSpan;

    // Candidate 1: primary global Fourier peak of this eigenmode
    const dkPrimary = (pk.kCoordRadPerUm - kRadPerUm) / kSpan;
    let dk = dkPrimary;
    let pickedK = pk.kCoordRadPerUm;
    let pickedVector = pk.kVectorRadPerM;
    let partnerK = pk.mirrorKCoordRadPerUm;
    let partnerVector = pk.mirrorKVectorRadPerM;

    // Candidate 2: symmetric twin peak ONLY when the mode actually carries
    // significant standing-wave power on the opposite side of k = 0.
    if (pk.mirrorKCoordRadPerUm !== null) {
      const dkMirror = (pk.mirrorKCoordRadPerUm - kRadPerUm) / kSpan;
      if (Math.abs(dkMirror) < Math.abs(dkPrimary)) {
        dk = dkMirror;
        pickedK = pk.mirrorKCoordRadPerUm;
        pickedVector = pk.mirrorKVectorRadPerM ?? pk.kVectorRadPerM;
        partnerK = pk.kCoordRadPerUm;
        partnerVector = pk.kVectorRadPerM;
      }
    }

    const distSq = dk * dk + df * df;
    if (!best || distSq < best.distSq) {
      const sourceMode = options.payload?.modes.find((m) => m.modeIndex === pk.modeIndex);
      best = {
        distSq,
        mode: {
          modeIndex: pk.modeIndex,
          modeId:
            sourceMode?.modeId ??
            `mode-${String(Math.max(0, Math.round(pk.modeIndex))).padStart(4, "0")}`,
          frequencyGHz: pk.frequencyGHz,
          kCoordRadPerUm: pickedK,
          peakIntensity: pk.peakIntensity,
          ...(options.payload?.runId ? { runId: options.payload.runId } : {}),
          ...(options.payload?.generationId
            ? { generationId: options.payload.generationId }
            : {}),
          ...(options.payload?.stageId ? { stageId: options.payload.stageId } : {}),
          ...(typeof sourceMode?.fieldAvailable === "boolean"
            ? { fieldAvailable: sourceMode.fieldAvailable }
            : {}),
          axisLabel,
          kVectorRadPerM: pickedVector,
          mirrorKCoordRadPerUm: partnerK,
          mirrorKVectorRadPerM: partnerVector,
          isSymmetricStandingWave: pk.mirrorKCoordRadPerUm !== null,
        },
      };
    }
  }
  return best ? best.mode : null;
}

/**
 * Ranks all eigenmode candidates and near-degenerate clusters at a requested
 * 3D wavevector `k_*` (rad/m), explicitly distinguishing exact grid hits from
 * nearest-grid-sample lookups and preserving signed `+k` vs `-k`, stable mode
 * IDs, missing-field flags, and run/generation identity. Frequency groups use
 * sums of sampled modal powers. The exact field query can use a Gram metric.
 */
export function rankFourierModesAtK(
  payload: NativeEigenFourierSpectrumPayload,
  targetKRadPerM: readonly [number, number, number],
  options: {
    readonly component?: string;
    readonly fMinGHz?: number | null;
    readonly fMaxGHz?: number | null;
    readonly clusterTolGHz?: number;
  } = {},
): FourierKRankingResult | null {
  const kVecs = payload.kVectorsRadPerM;
  if (kVecs.length === 0 || payload.modes.length === 0) return null;

  let bestIdx = 0;
  let bestDistSq = Number.POSITIVE_INFINITY;
  for (let i = 0; i < kVecs.length; i++) {
    const k = kVecs[i]!;
    const dx = k[0] - targetKRadPerM[0];
    const dy = k[1] - targetKRadPerM[1];
    const dz = k[2] - targetKRadPerM[2];
    const d2 = dx * dx + dy * dy + dz * dz;
    if (d2 < bestDistSq) {
      bestDistSq = d2;
      bestIdx = i;
    }
  }
  const resolvedK = kVecs[bestIdx]!;
  const kDistance = Math.sqrt(bestDistSq);
  const kScale = Math.max(
    1,
    Math.hypot(targetKRadPerM[0], targetKRadPerM[1], targetKRadPerM[2]),
  );
  const samplingMode: "exact_grid_sample" | "nearest_grid_sample" =
    kDistance <= 1e-6 * kScale ? "exact_grid_sample" : "nearest_grid_sample";

  const comp = options.component && options.component !== "total" ? options.component : "total";
  const clusterTolGHz = Math.max(0, options.clusterTolGHz ?? 0.005);

  const filtered: {
    readonly modeIndex: number;
    readonly modeId: string;
    readonly frequencyGHz: number;
    readonly frequencyImagGHz: number | null;
    readonly weight: number;
    readonly phaseAlignmentRad: number;
    readonly fieldAvailable?: boolean;
  }[] = [];

  for (let i = 0; i < payload.modes.length; i++) {
    const m = payload.modes[i]!;
    if (options.fMinGHz != null && m.frequencyGHz < options.fMinGHz) continue;
    if (options.fMaxGHz != null && m.frequencyGHz > options.fMaxGHz) continue;
    const series = comp === "total" ? m.intensityTotal : m.intensityByComponent[comp];
    const sampledPower = series?.[bestIdx];
    if (series?.length !== kVecs.length || sampledPower == null || !Number.isFinite(sampledPower)) {
      continue;
    }
    const weight = Math.max(0, sampledPower);
    let phaseAlignmentRad = 0;
    let largestAmplitude = 1e-15;
    for (const axis of comp === "total" ? ["x", "y", "z"] : [comp]) {
      const re = m.amplitudesRealByComponent?.[axis]?.[bestIdx];
      const im = m.amplitudesImagByComponent?.[axis]?.[bestIdx];
      if (re === undefined || im === undefined) continue;
      const amplitude = Math.hypot(re, im);
      if (amplitude > largestAmplitude) {
        largestAmplitude = amplitude;
        phaseAlignmentRad = -Math.atan2(im, re);
      }
    }
    const fieldAvailable =
      m.fieldAvailable;
    filtered.push({
      modeIndex: m.modeIndex,
      modeId:
        m.modeId ??
        `mode-${String(Math.max(0, Math.round(m.modeIndex))).padStart(4, "0")}`,
      frequencyGHz: m.frequencyGHz,
      frequencyImagGHz: m.frequencyImagGHz ?? null,
      weight,
      phaseAlignmentRad,
      fieldAvailable,
    });
  }

  // Group near-degenerate modes by frequency within clusterTolGHz
  const freqSorted = filtered.map((_, idx) => idx).sort((a, b) => {
    const fa = filtered[a]!.frequencyGHz;
    const fb = filtered[b]!.frequencyGHz;
    return fa !== fb ? fa - fb : filtered[a]!.modeIndex - filtered[b]!.modeIndex;
  });
  const groups: number[][] = [];
  for (const idx of freqSorted) {
    const last = groups[groups.length - 1];
    if (last && Math.abs(filtered[idx]!.frequencyGHz - filtered[last[0]!]!.frequencyGHz) <= clusterTolGHz) {
      last.push(idx);
    } else {
      groups.push([idx]);
    }
  }

  const clusterInfo = new Map<number, { clusterId: number; size: number; sampledPowerSum: number }>();
  const clusters: RankedFourierKCluster[] = groups.map((group, clusterId) => {
    let fSum = 0;
    let wSum = 0;
    const modeIndices: number[] = [];
    const modeIds: string[] = [];
    for (const idx of group) {
      const m = filtered[idx]!;
      fSum += m.frequencyGHz;
      wSum += m.weight;
      modeIndices.push(m.modeIndex);
      modeIds.push(m.modeId);
    }
    for (const idx of group) {
      clusterInfo.set(idx, { clusterId, size: group.length, sampledPowerSum: wSum });
    }
    return {
      clusterId,
      modeIndices,
      modeIds,
      centerFrequencyGHz: fSum / group.length,
      sampledPowerSum: wSum,
    };
  });

  const candidates: RankedFourierKModeCandidate[] = filtered
    .map((m, idx) => {
      const ci = clusterInfo.get(idx)!;
      return {
        modeIndex: m.modeIndex,
        modeId: m.modeId,
        frequencyGHz: m.frequencyGHz,
        frequencyImagGHz: m.frequencyImagGHz,
        weight: m.weight,
        phaseAlignmentRad: m.phaseAlignmentRad,
        clusterId: ci.clusterId,
        clusterSize: ci.size,
        clusterSampledPowerSum: ci.sampledPowerSum,
        fieldAvailable: m.fieldAvailable,
      };
    })
    .sort((a, b) =>
      b.weight !== a.weight
        ? b.weight - a.weight
        : a.frequencyGHz !== b.frequencyGHz
          ? a.frequencyGHz - b.frequencyGHz
          : a.modeIndex - b.modeIndex,
    );

  return {
    requestedKRadPerM: targetKRadPerM,
    resolvedKRadPerM: resolvedK,
    resolvedKIndex: bestIdx,
    kDistanceRadPerM: kDistance,
    samplingMode,
    normalization: payload.normalization ?? payload.weighting,
    schemaVersion: payload.schemaVersion ?? "eigen_fourier_spectrum.v1",
    ...(payload.runId ? { runId: payload.runId } : {}),
    ...(payload.generationId ? { generationId: payload.generationId } : {}),
    component: comp,
    candidates,
    clusters,
  };
}

/**
 * Pure TypeScript view-model, DerivedDataset adapter, virtual antenna re-weighting,
 * inline A/B cursor Lorentzian/Dyson fitting, Kittel field-frequency map + lock-in dP/dH,
 * Gilbert + TMS linewidth engine, and Decision 2B ANALYTIC MODEL overlays
 * for the `analysis.resonance` Mauve Analyze Studio plugin.
 *
 * Strictly zero cross-plugin imports, zero WebGL, zero raw hex/rgb literals,
 * and zero Math.min/max(...arr) spreads.
 */

import {
  buildDerivedDatasetOwnerKey,
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
  type AnalysisContextStore,
  type AnalysisSource,
  type DerivedDataset,
  type DerivedDatasetRegistry,
  type FolderBatchOverlayBundlePayload,
  type FolderBatchOverlaySeries,
  type FolderBatchSweepMapPayload,
} from "@/kernel/analysis";
import type { ControlRoomApiTargetLike } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import {
  DEFAULT_GAMMA_GHZ_PER_T,
  DEFAULT_PERMALLOY_PARAMS,
  evalDispersionFreqGHz,
  evalModeEllipticity,
  MU0,
  resolveGammaGHzPerT,
  type DispersionRegime,
  type MagnonicsMaterialParams,
} from "@/shared/domain/analysis/magnonicsPhysics";
import {
  computeAntennaCouplingWeights,
  evalKittelCurveGHz,
  evalKittelEllipticity,
  extractComplexSusceptibility,
  fitGilbertLinewidth,
  fitKittelCurve,
  fitResonancePeak,
  type AntennaCouplingModeInput,
  type AntennaCouplingResult,
  type ComplexSusceptibilitySpectrum,
  type GilbertLinewidthFitResult,
  type KittelFitResult,
  type ResonanceFitModel,
  type ResonancePeakFitResult,
  type VirtualAntennaConfig,
  type VirtualAntennaPreset,
} from "@/shared/domain/analysis/spectroscopyFitting";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export const BOHR_MAGNETON_GHZ_PER_T = 13.9962449;
export const UNICODE_MINUS = "\u2212";
export const THIN_SPACE = "\u2009";

export function formatResonanceNumber(
  value: number,
  decimals = 2,
  unit?: string,
): string {
  if (!Number.isFinite(value)) return "—";
  const rounded = Math.abs(value) < Math.pow(10, -(decimals + 1)) ? 0 : value;
  const formatted = rounded.toFixed(decimals).replace(/^-/, UNICODE_MINUS);
  return unit ? `${formatted}${THIN_SPACE}${unit}` : formatted;
}

export interface ResonanceMaterialConfig {
  readonly Ms: number;
  readonly Hk_T: number;
  readonly Ku_perp_kJpm3: number;
  readonly H0_mT: number;
  readonly alpha: number;
  readonly df0GHz: number;
  readonly gamma: number;
  readonly geometry: "in_plane" | "oop";
  readonly ellipticity: number;
  readonly useExactEllipticity: boolean;
  readonly fitGamma: boolean;
  readonly Aex: number;
  readonly d_nm: number;
  readonly showPssw: boolean;
}

export const DEFAULT_RESONANCE_MATERIAL: Readonly<ResonanceMaterialConfig> = Object.freeze({
  Ms: DEFAULT_PERMALLOY_PARAMS.Ms,
  Hk_T: 0.0,
  Ku_perp_kJpm3: 0.0,
  H0_mT: DEFAULT_PERMALLOY_PARAMS.H0_mT,
  alpha: DEFAULT_PERMALLOY_PARAMS.alpha,
  df0GHz: 0.04,
  gamma: DEFAULT_GAMMA_GHZ_PER_T,
  geometry: "in_plane",
  ellipticity: 1.15,
  useExactEllipticity: true,
  fitGamma: false,
  Aex: DEFAULT_PERMALLOY_PARAMS.Aex,
  d_nm: DEFAULT_PERMALLOY_PARAMS.d_nm,
  showPssw: false,
});

/**
 * Computes effective magnetization mu_0 * M_eff = mu_0 * M_s - 2 * K_u,perp / M_s (in Tesla).
 * Negative values correspond to perpendicular magnetic anisotropy (PMA) films.
 */
export function resolveEffectiveMeffT(material: ResonanceMaterialConfig): number {
  const ms = Math.max(1e3, material.Ms);
  const hPmaT = (2 * (material.Ku_perp_kJpm3 ?? 0) * 1e3) / ms;
  return MU0 * ms - hPmaT;
}

/**
 * Resolves the active LLG Kittel precession ellipticity factor epsilon(H) >= 1.
 * Uses exact analytical Kittel ellipticity when `useExactEllipticity` is enabled,
 * or falls back to the manual user-specified `ellipticity` override.
 */
export function resolveActiveEllipticity(
  material: ResonanceMaterialConfig,
  fieldT?: number,
): number {
  if (material.useExactEllipticity === false) {
    return Math.max(1.0, material.ellipticity);
  }
  const hT = fieldT != null && Number.isFinite(fieldT) ? fieldT : Math.max(0.005, material.H0_mT * 1e-3);
  return evalKittelEllipticity(hT, {
    Ms: material.Ms,
    Meff_T: resolveEffectiveMeffT(material),
    Hk_T: material.Hk_T,
    gamma: material.gamma,
    geometry: material.geometry,
  });
}

export type FieldMapDisplayMode = "power" | "lockin_dpdh";
export type GilbertLinewidthAxisMode = "freq_ghz" | "field_mt";
export type SweepFieldQuantityKind = "flux_density_B" | "field_strength_H" | "non_field";

export interface ParsedSweepAxis {
  readonly isMagneticFieldAxis: boolean;
  readonly fieldQuantityKind: SweepFieldQuantityKind;
  readonly isNumericAxis: boolean;
  /** Physical field in Tesla (mu_0 * H or B), or NaN entries when axis is non-magnetic. */
  readonly fieldsT: readonly number[];
  /** Physical display values in the original sweep unit (or 0..N-1 for categorical sweeps). */
  readonly paramAxisDisplay: readonly number[];
  /** Multiplicative scale converting Tesla -> sweep display unit (NaN for non-magnetic axes). */
  readonly displayScaleFromT: number;
  /** Optional category labels when sweep values are non-numeric strings. */
  readonly categoryLabels?: readonly string[];
}

export interface FieldFrequencyMapData {
  readonly sweepParamName: string;
  readonly sweepParamUnit: string;
  readonly isMagneticFieldAxis: boolean;
  readonly fieldQuantityKind: SweepFieldQuantityKind;
  readonly isNumericAxis: boolean;
  readonly displayScaleFromT: number;
  readonly categoryLabels?: readonly string[];
  readonly hasValidLockIn: boolean;
  readonly fieldsT: readonly number[];
  readonly paramAxisDisplay: readonly number[];
  readonly freqsGHz: readonly number[];
  /** Row-major `[nField, nFreq]` intensity matrix P(param, f). */
  readonly powerMatrix: Float64Array;
  /** Row-major `[nField, nFreq]` lock-in derivative dP/dH (NaN when unavailable or duplicate fields). */
  readonly lockInMatrix: Float64Array;
  readonly nFields: number;
  readonly nFreqs: number;
  readonly ridgeFieldsT: readonly number[];
  readonly ridgeFreqsGHz: readonly number[];
  readonly ridgeFwhmGHz: readonly number[];
  readonly isSimulated: boolean;
  readonly sourceLabel: string;
}

export interface ResolvedResonanceBundle {
  readonly spectrum: ComplexSusceptibilitySpectrum;
  readonly isAnalyticSpectrum: boolean;
  readonly spectrumBadge: "ANALYTIC MODEL" | "SIMULATED" | "ANTENNA RE-WEIGHTED";
  /** True only when the active simulated response sweep provenance confirms cuDSS / gpu_sparse_direct. */
  readonly isCudssProvenance: boolean;
  readonly antennaResult: AntennaCouplingResult;
  readonly peakFit: ResonancePeakFitResult;
  readonly activeFitChannel: "chi_imag" | "power_abs";
  readonly cursorWindowGHz: readonly [number, number];
  readonly overlaySeries: readonly FolderBatchOverlaySeries[];
  readonly fieldMap: FieldFrequencyMapData;
  readonly effectiveMeffT: number;
  readonly activeEllipticity: number;
  readonly kittelFit: KittelFitResult | null;
  readonly kittelFitGFactor: number | null;
  readonly analyticKittelFieldsT: readonly number[];
  readonly analyticKittelFreqsGHz: readonly number[];
  readonly analyticKittelPsswGHz: readonly number[] | null;
  readonly gilbertPoints: readonly { readonly freqGHz: number; readonly fwhmGHz: number; readonly deltaHmT: number }[];
  readonly gilbertFit: GilbertLinewidthFitResult | null;
  readonly gilbertFitLinearDeltaHmT: readonly number[];
  readonly gilbertFitTmsDeltaHmT: readonly number[];
  readonly analyticGilbertFreqsGHz: readonly number[];
  readonly analyticGilbertFwhmGHz: readonly number[];
  readonly analyticGilbertDeltaHmT: readonly number[];
  readonly analyticOverlayVisible: boolean;
  readonly activeDerivedDataset: DerivedDataset | null;
  readonly availableDerivedDatasets: readonly DerivedDataset[];
}

/** Computes Lande g-factor from gyromagnetic ratio gamma/(2*pi) in GHz/T. */
export function landeGFactorFromGamma(gammaGHzPerT: number): number {
  return resolveGammaGHzPerT(gammaGHzPerT) / BOHR_MAGNETON_GHZ_PER_T;
}

/**
 * Computes central-difference lock-in field derivative dP/dH across rows of a
 * row-major `[nFields, nFreqs]` map.
 *
 * Rows with duplicate adjacent field coordinates (`|dH| < 1e-12 T`) or non-finite
 * field / power inputs emit `NaN` rather than dividing by a fabricated delta.
 */
export function computeLockInDerivative(
  powerMatrix: ArrayLike<number>,
  fieldsT: readonly number[],
  nFields: number,
  nFreqs: number,
): Float64Array {
  const out = new Float64Array(nFields * nFreqs);
  out.fill(Number.NaN);
  if (nFields < 2 || nFreqs < 1) return out;

  for (let r = 0; r < nFields; r++) {
    const rPrev = Math.max(0, r - 1);
    const rNext = Math.min(nFields - 1, r + 1);
    const hPrev = fieldsT[rPrev];
    const hNext = fieldsT[rNext];
    if (hPrev === undefined || hNext === undefined || !Number.isFinite(hPrev) || !Number.isFinite(hNext)) {
      continue;
    }
    const rawDH = hNext - hPrev;
    if (Math.abs(rawDH) < 1e-12) {
      continue;
    }
    const offPrev = rPrev * nFreqs;
    const offNext = rNext * nFreqs;
    const offOut = r * nFreqs;
    for (let c = 0; c < nFreqs; c++) {
      const pPrev = powerMatrix[offPrev + c];
      const pNext = powerMatrix[offNext + c];
      if (pPrev === undefined || pNext === undefined || !Number.isFinite(pPrev) || !Number.isFinite(pNext)) {
        out[offOut + c] = Number.NaN;
      } else {
        out[offOut + c] = (pNext - pPrev) / rawDH;
      }
    }
  }
  return out;
}

/**
 * Builds canonical physics-based analytic benchmark modes (uniform Kittel, propagating DE/FVMSW
 * at the antenna wavevector k_cpw, finite-k BV/2k_cpw mode, and exact k_parallel = 0 PSSW n=1)
 * using Kalinikos–Slavin dispersion and exact Kittel precession ellipticity.
 */
export function buildAnalyticResonanceModes(
  material: ResonanceMaterialConfig,
  antennaConfig?: VirtualAntennaConfig,
): AntennaCouplingModeInput[] {
  const Meff_T = resolveEffectiveMeffT(material);
  const H0_T = Math.max(0.005, material.H0_mT * 1e-3);
  const kittelOpts = {
    Ms: material.Ms,
    Meff_T,
    Hk_T: material.Hk_T,
    gamma: material.gamma,
    geometry: material.geometry,
  };
  const f0 = evalKittelCurveGHz([H0_T], kittelOpts)[0] ?? 10.0;

  const fPssw1 =
    evalKittelCurveGHz([H0_T], {
      ...kittelOpts,
      Aex: material.Aex,
      d_nm: material.d_nm,
      psswOrder: 1,
    })[0] ?? f0 + 3.2;

  const pitchUm = Math.max(0.2, (antennaConfig?.signalWidthUm ?? 2.0) + (antennaConfig?.gapUm ?? 1.0));
  const kCpw = Math.PI / pitchUm;

  const ksParams: MagnonicsMaterialParams = {
    ...DEFAULT_PERMALLOY_PARAMS,
    Ms: material.Ms,
    Aex: material.Aex,
    d_nm: material.d_nm,
    H0_mT: material.H0_mT,
    alpha: material.alpha,
    gamma: material.gamma,
    Hk_inplane_mT: material.Hk_T * 1e3,
    Ku_perp_kJpm3: material.Ku_perp_kJpm3 ?? 0,
    D_int_mJpm2: 0,
    D_bulk_mJpm2: 0,
  };
  const dispRegime: DispersionRegime = material.geometry === "oop" ? "oop_fvmsw" : "dipolar_saddle";
  const fDe1 = evalDispersionFreqGHz(0, kCpw, ksParams, 0, dispRegime);
  const fBv1 = evalDispersionFreqGHz(2 * kCpw, 0, ksParams, 0, dispRegime);

  const eps0 = resolveActiveEllipticity(material, H0_T);
  const epsDe1 =
    material.useExactEllipticity === false
      ? Math.max(1.0, material.ellipticity)
      : evalModeEllipticity(0, kCpw, ksParams, 0, dispRegime);
  const epsBv1 =
    material.useExactEllipticity === false
      ? Math.max(1.0, material.ellipticity)
      : evalModeEllipticity(2 * kCpw, 0, ksParams, 0, dispRegime);
  const epsPssw =
    material.useExactEllipticity === false
      ? Math.max(1.0, material.ellipticity)
      : evalKittelEllipticity(H0_T, {
          ...kittelOpts,
          Aex: material.Aex,
          d_nm: material.d_nm,
          psswOrder: 1,
        });

  const fwhm = (f: number, eps: number) => Math.max(0.03, material.df0GHz + 2 * material.alpha * eps * f);

  return [
    {
      id: "analytic-kittel-0",
      label: "Kittel (k=0, n=0)",
      frequencyGHz: f0,
      fwhmGHz: fwhm(f0, eps0),
      alphaEff: material.alpha * eps0,
      azimuthalIndex: 0,
      radialIndex: 0,
      wavevectorRadPerUm: 0.0,
      veffRatio: 0.92,
    },
    {
      id: "analytic-de-1",
      label:
        material.geometry === "oop"
          ? `FVMSW (k=${kCpw.toFixed(1)} rad/μm)`
          : `DE Mode (k=${kCpw.toFixed(1)} rad/μm)`,
      frequencyGHz: fDe1,
      fwhmGHz: fwhm(fDe1, epsDe1),
      alphaEff: material.alpha * epsDe1,
      azimuthalIndex: 1,
      radialIndex: 0,
      wavevectorRadPerUm: kCpw,
      veffRatio: 0.56,
    },
    {
      id: "analytic-bv-1",
      label:
        material.geometry === "oop"
          ? `FVMSW (2k=${(2 * kCpw).toFixed(1)} rad/μm)`
          : `BVMSW (2k=${(2 * kCpw).toFixed(1)} rad/μm)`,
      frequencyGHz: fBv1,
      fwhmGHz: fwhm(fBv1, epsBv1),
      alphaEff: material.alpha * epsBv1,
      azimuthalIndex: 0,
      radialIndex: 1,
      wavevectorRadPerUm: 2 * kCpw,
      veffRatio: 0.42,
    },
    {
      id: "analytic-pssw-1",
      label: "PSSW (k∥=0, n=1)",
      frequencyGHz: fPssw1,
      fwhmGHz: fwhm(fPssw1, epsPssw),
      alphaEff: material.alpha * epsPssw,
      azimuthalIndex: 0,
      radialIndex: 1,
      wavevectorRadPerUm: 0.0,
      veffRatio: 0.35,
    },
  ];
}

const MAGNETIC_FIELD_UNIT_SPECS: Readonly<
  Record<string, { readonly scaleToT: number; readonly kind: SweepFieldQuantityKind }>
> = Object.freeze({
  t: { scaleToT: 1, kind: "flux_density_B" },
  tesla: { scaleToT: 1, kind: "flux_density_B" },
  mt: { scaleToT: 1e-3, kind: "flux_density_B" },
  millitesla: { scaleToT: 1e-3, kind: "flux_density_B" },
  ut: { scaleToT: 1e-6, kind: "flux_density_B" },
  "µt": { scaleToT: 1e-6, kind: "flux_density_B" },
  "μt": { scaleToT: 1e-6, kind: "flux_density_B" },
  microtesla: { scaleToT: 1e-6, kind: "flux_density_B" },
  g: { scaleToT: 1e-4, kind: "flux_density_B" },
  gauss: { scaleToT: 1e-4, kind: "flux_density_B" },
  kg: { scaleToT: 1e-1, kind: "flux_density_B" },
  kgauss: { scaleToT: 1e-1, kind: "flux_density_B" },
  kilogauss: { scaleToT: 1e-1, kind: "flux_density_B" },
  oe: { scaleToT: 1e-4, kind: "field_strength_H" },
  oersted: { scaleToT: 1e-4, kind: "field_strength_H" },
  koe: { scaleToT: 1e-1, kind: "field_strength_H" },
  kiloersted: { scaleToT: 1e-1, kind: "field_strength_H" },
  "a/m": { scaleToT: MU0, kind: "field_strength_H" },
  "amp/m": { scaleToT: MU0, kind: "field_strength_H" },
  "ka/m": { scaleToT: MU0 * 1e3, kind: "field_strength_H" },
  "ma/m": { scaleToT: MU0 * 1e6, kind: "field_strength_H" },
});

const NON_FIELD_NAME_PATTERN =
  /\b(temp(?:erature)?|t_?k|thick(?:ness)?|width|length|angle|theta|phi|alpha|damping|freq(?:uency)?|time|voltage|current|strain|pressure|index|category|label|run)\b/i;

/**
 * Strictly validates whether a sweep parameter axis represents a magnetic field
 * (flux density B or field strength H) with a compatible physical unit and purely
 * numeric coordinates. Never fabricates field steps for temperature, geometry,
 * unknown units, or categorical string axes.
 */
export function parseMagneticFieldSweepAxis(
  paramName: string,
  values: readonly (number | string)[],
  unit: string,
): ParsedSweepAxis {
  const normUnit = unit.trim().toLowerCase().replace(/\s+/g, "");
  const unitSpec = MAGNETIC_FIELD_UNIT_SPECS[normUnit];

  let allNumeric = values.length > 0;
  const numericVals: number[] = new Array(values.length);
  const categoryLabels: string[] = new Array(values.length);

  for (let i = 0; i < values.length; i++) {
    const raw = values[i];
    categoryLabels[i] = String(raw ?? "");
    if (typeof raw === "number") {
      if (Number.isFinite(raw)) {
        numericVals[i] = raw;
      } else {
        allNumeric = false;
        numericVals[i] = i;
      }
    } else if (typeof raw === "string") {
      const trimmed = raw.trim();
      const parsed = trimmed.length > 0 ? Number(trimmed) : Number.NaN;
      if (Number.isFinite(parsed)) {
        numericVals[i] = parsed;
      } else {
        allNumeric = false;
        numericVals[i] = i;
      }
    } else {
      allNumeric = false;
      numericVals[i] = i;
    }
  }

  const nameLooksNonField =
    NON_FIELD_NAME_PATTERN.test(paramName.trim()) &&
    !/\b(h0|h_0|h_ext|hext|b0|b_0|b_ext|bext|field|h_bias|hbias)\b/i.test(paramName.trim());

  const isMagneticFieldAxis = Boolean(unitSpec) && allNumeric && !nameLooksNonField;

  if (!isMagneticFieldAxis || !unitSpec) {
    return {
      isMagneticFieldAxis: false,
      fieldQuantityKind: "non_field",
      isNumericAxis: allNumeric,
      fieldsT: values.map(() => Number.NaN),
      paramAxisDisplay: allNumeric ? numericVals : values.map((_, idx) => idx),
      displayScaleFromT: Number.NaN,
      ...(allNumeric ? {} : { categoryLabels }),
    };
  }

  return {
    isMagneticFieldAxis: true,
    fieldQuantityKind: unitSpec.kind,
    isNumericAxis: true,
    fieldsT: numericVals.map((v) => v * unitSpec.scaleToT),
    paramAxisDisplay: numericVals,
    displayScaleFromT: 1 / unitSpec.scaleToT,
  };
}

/**
 * Computes physical pixel intervals `[pxLo, pxHi]` and exact data-value centers `centerPx`
 * for each sorted column on the Field-Frequency heatmap so irregularly spaced sweeps
 * (e.g. `[0, 10, 100] mT`) render at their true physical positions rather than uniform bins.
 */
export function computeFieldMapColumnBoundsPx(
  paramAxisDisplay: readonly number[],
  padLeft: number,
  plotW: number,
): readonly { readonly centerPx: number; readonly pxLo: number; readonly pxHi: number }[] {
  const n = paramAxisDisplay.length;
  if (n === 0) return [];
  const extrema = minMaxFinite(paramAxisDisplay);
  const xMin = extrema?.min ?? 0;
  const xMax = extrema?.max ?? xMin + 1;
  const span = xMax - xMin;
  const toX = (val: number) =>
    span > 1e-12 ? padLeft + ((val - xMin) / span) * plotW : padLeft + 0.5 * plotW;

  if (n === 1 || span <= 1e-12) {
    const colW = plotW / n;
    return paramAxisDisplay.map((_, r) => ({
      centerPx: padLeft + (r + 0.5) * colW,
      pxLo: padLeft + r * colW,
      pxHi: padLeft + (r + 1) * colW,
    }));
  }

  const out: { centerPx: number; pxLo: number; pxHi: number }[] = new Array(n);
  for (let r = 0; r < n; r++) {
    const cur = paramAxisDisplay[r]!;
    const xLo = r === 0 ? xMin : 0.5 * (paramAxisDisplay[r - 1]! + cur);
    const xHi = r === n - 1 ? xMax : 0.5 * (cur + paramAxisDisplay[r + 1]!);
    const pxLo = toX(xLo);
    const pxHi = toX(xHi);
    out[r] = {
      centerPx: toX(cur),
      pxLo: Math.min(pxLo, pxHi),
      pxHi: Math.max(pxLo, pxHi),
    };
  }
  return out;
}

/**
 * Extracts per-field resonance ridge `(H, f_r, FWHM)` from a `[nFields, nFreqs]` power map.
 *
 * Uses local baseline subtraction (`b + 0.5 * (yPeak - b)`), requires BOTH left and right
 * finite half-maximum crossings (missing crossings produce `NaN` so truncated peaks never
 * contaminate Gilbert damping regressions), and refines resolved peaks with a baseline-aware
 * Lorentzian fit.
 */
export function extractRidgeFromMatrix(
  fieldsT: readonly number[],
  freqsGHz: readonly number[],
  matrix: Float64Array,
  nFields: number,
  nFreqs: number,
): { ridgeFieldsT: number[]; ridgeFreqsGHz: number[]; ridgeFwhmGHz: number[] } {
  const ridgeFieldsT: number[] = [];
  const ridgeFreqsGHz: number[] = [];
  const ridgeFwhmGHz: number[] = [];
  if (nFields < 1 || nFreqs < 3) {
    return { ridgeFieldsT, ridgeFreqsGHz, ridgeFwhmGHz };
  }

  for (let r = 0; r < nFields; r++) {
    const hT = fieldsT[r];
    if (hT === undefined || !Number.isFinite(hT)) continue;
    const off = r * nFreqs;

    let maxVal = Number.NEGATIVE_INFINITY;
    let maxCol = -1;
    let firstFiniteCol = -1;
    let lastFiniteCol = -1;
    const finiteVals: number[] = [];
    for (let c = 0; c < nFreqs; c++) {
      const v = matrix[off + c];
      const f = freqsGHz[c];
      if (v === undefined || f === undefined || !Number.isFinite(v) || !Number.isFinite(f)) continue;
      if (firstFiniteCol < 0) firstFiniteCol = c;
      lastFiniteCol = c;
      finiteVals.push(v);
      if (v > maxVal) {
        maxVal = v;
        maxCol = c;
      }
    }
    if (maxCol < 0 || finiteVals.length < 3 || maxVal <= 0) continue;

    // Estimate local baseline robustly from lower tail & band edges
    const sortedVals = [...finiteVals].sort((a, b) => a - b);
    const p10Idx = Math.max(0, Math.min(sortedVals.length - 1, Math.floor(0.05 * (sortedVals.length - 1))));
    const edgeLo = Math.min(matrix[off + firstFiniteCol]!, matrix[off + lastFiniteCol]!);
    const baselineEst = Math.min(sortedVals[p10Idx]!, edgeLo);

    // Sub-bin parabolic peak interpolation
    let fPeak = freqsGHz[maxCol]!;
    let yPeak = maxVal;
    if (
      maxCol > 0 &&
      maxCol < nFreqs - 1 &&
      Number.isFinite(matrix[off + maxCol - 1]) &&
      Number.isFinite(matrix[off + maxCol + 1])
    ) {
      const yL = matrix[off + maxCol - 1]!;
      const yC = maxVal;
      const yR = matrix[off + maxCol + 1]!;
      const denom = yL - 2 * yC + yR;
      if (denom < -1e-12) {
        const delta = Math.max(-0.5, Math.min(0.5, (0.5 * (yL - yR)) / denom));
        const dfStep =
          delta >= 0
            ? freqsGHz[maxCol + 1]! - freqsGHz[maxCol]!
            : freqsGHz[maxCol]! - freqsGHz[maxCol - 1]!;
        fPeak = freqsGHz[maxCol]! + delta * dfStep;
        yPeak = Math.max(maxVal, yC - 0.25 * (yL - yR) * delta);
      }
    }

    const prominence = yPeak - baselineEst;
    if (!Number.isFinite(prominence) || prominence <= 1e-12) {
      ridgeFieldsT.push(hT);
      ridgeFreqsGHz.push(fPeak);
      ridgeFwhmGHz.push(Number.NaN);
      continue;
    }

    // Baseline-subtracted half-maximum threshold; BOTH crossings must exist cleanly
    const halfMax = baselineEst + 0.5 * prominence;
    let leftF = Number.NaN;
    for (let c = maxCol; c >= 1; c--) {
      const yCur = matrix[off + c];
      const yPrev = matrix[off + c - 1];
      if (yCur === undefined || yPrev === undefined || !Number.isFinite(yCur) || !Number.isFinite(yPrev)) {
        break;
      }
      if (yPrev <= halfMax) {
        const span = Math.max(1e-12, yCur - yPrev);
        const frac = Math.max(0, Math.min(1, (halfMax - yPrev) / span));
        leftF = freqsGHz[c - 1]! + frac * (freqsGHz[c]! - freqsGHz[c - 1]!);
        break;
      }
    }

    let rightF = Number.NaN;
    for (let c = maxCol; c < nFreqs - 1; c++) {
      const yCur = matrix[off + c];
      const yNext = matrix[off + c + 1];
      if (yCur === undefined || yNext === undefined || !Number.isFinite(yCur) || !Number.isFinite(yNext)) {
        break;
      }
      if (yNext <= halfMax) {
        const span = Math.max(1e-12, yCur - yNext);
        const frac = Math.max(0, Math.min(1, (yCur - halfMax) / span));
        rightF = freqsGHz[c]! + frac * (freqsGHz[c + 1]! - freqsGHz[c]!);
        break;
      }
    }

    let fwhm = Number.NaN;
    if (Number.isFinite(leftF) && Number.isFinite(rightF) && rightF > leftF) {
      const crossingFwhm = rightF - leftF;
      fwhm = crossingFwhm;

      // Refine FWHM & fPeak using baseline-aware Lorentzian fit on local window when row count is moderate
      if (nFields <= 64) {
        const rowFreqsHz: number[] = [];
        const rowVals: number[] = [];
        const halfWin = Math.max(4 * crossingFwhm, 0.25);
        const wLoGHz = fPeak - halfWin;
        const wHiGHz = fPeak + halfWin;
        for (let c = 0; c < nFreqs; c++) {
          const f = freqsGHz[c];
          const v = matrix[off + c];
          if (f === undefined || v === undefined || !Number.isFinite(f) || !Number.isFinite(v)) continue;
          if (f >= wLoGHz && f <= wHiGHz) {
            rowFreqsHz.push(f * 1e9);
            rowVals.push(v);
          }
        }
        if (rowFreqsHz.length >= 5) {
          const fit = fitResonancePeak(
            rowFreqsHz,
            rowVals,
            [rowFreqsHz[0]!, rowFreqsHz[rowFreqsHz.length - 1]!],
            "lorentzian",
          );
          const fittedFwhmGHz = fit.fwhmHz * 1e-9;
          const fittedFResGHz = fit.fResHz * 1e-9;
          if (
            fit.converged &&
            fit.amplitude > 0 &&
            fit.rSquared >= 0.85 &&
            Number.isFinite(fittedFwhmGHz) &&
            fittedFwhmGHz > 0 &&
            fittedFwhmGHz <= crossingFwhm * 3.0 &&
            Number.isFinite(fittedFResGHz)
          ) {
            fwhm = fittedFwhmGHz;
            fPeak = fittedFResGHz;
          }
        }
      }
    }

    ridgeFieldsT.push(hT);
    ridgeFreqsGHz.push(fPeak);
    ridgeFwhmGHz.push(fwhm);
  }
  return { ridgeFieldsT, ridgeFreqsGHz, ridgeFwhmGHz };
}

function buildAnalyticFieldMap(material: ResonanceMaterialConfig): FieldFrequencyMapData {
  const nFields = 96;
  const nFreqs = 192;
  const Meff_T = resolveEffectiveMeffT(material);
  const satThresholdT = Math.max(0, Meff_T - material.Hk_T);
  const hMinT =
    material.geometry === "oop"
      ? Math.max(0.02, satThresholdT - 0.12)
      : 0.02;
  const hMaxT =
    material.geometry === "oop"
      ? Math.max(hMinT + 0.45, satThresholdT + 0.55, material.H0_mT * 1e-3 * 1.35)
      : Math.max(0.35, material.H0_mT * 1e-3 * 1.8);
  const fieldsT: number[] = new Array(nFields);
  const paramAxisDisplay: number[] = new Array(nFields);
  for (let r = 0; r < nFields; r++) {
    const hT = hMinT + (r / (nFields - 1)) * (hMaxT - hMinT);
    fieldsT[r] = hT;
    paramAxisDisplay[r] = hT * 1e3;
  }

  const kittelFreqs = evalKittelCurveGHz(fieldsT, {
    Ms: material.Ms,
    Meff_T,
    Hk_T: material.Hk_T,
    gamma: material.gamma,
    geometry: material.geometry,
  });
  const psswFreqs = material.showPssw
    ? evalKittelCurveGHz(fieldsT, {
        Ms: material.Ms,
        Meff_T,
        Hk_T: material.Hk_T,
        gamma: material.gamma,
        geometry: material.geometry,
        Aex: material.Aex,
        d_nm: material.d_nm,
        psswOrder: 1,
      })
    : null;
  const kExtrema = minMaxFinite(kittelFreqs);
  const pExtrema = psswFreqs ? minMaxFinite(psswFreqs) : null;
  const fLo = Math.max(0.5, (kExtrema?.min ?? 2) - 1.5);
  const fHi = Math.max(
    fLo + 6.0,
    Math.max(kExtrema?.max ?? 20, pExtrema?.max ?? 0) + 2.5,
  );

  const freqsGHz: number[] = new Array(nFreqs);
  for (let c = 0; c < nFreqs; c++) {
    freqsGHz[c] = fLo + (c / (nFreqs - 1)) * (fHi - fLo);
  }

  const powerMatrix = new Float64Array(nFields * nFreqs);
  for (let r = 0; r < nFields; r++) {
    const hT = fieldsT[r]!;
    const fr = kittelFreqs[r]!;
    const epsR = resolveActiveEllipticity(material, hT);
    const halfW = Math.max(0.06, 0.5 * (material.df0GHz + 2 * material.alpha * epsR * fr));
    const g2 = halfW * halfW;
    const fPssw = psswFreqs ? psswFreqs[r]! : -1;
    const halfWPssw =
      fPssw > 0 ? Math.max(0.06, 0.5 * (material.df0GHz + 2 * material.alpha * epsR * fPssw)) : 0.1;
    const g2Pssw = halfWPssw * halfWPssw;
    const off = r * nFreqs;
    for (let c = 0; c < nFreqs; c++) {
      const f = freqsGHz[c]!;
      let val = 0;
      if (fr > 0.05) {
        const df = f - fr;
        val += g2 / (df * df + g2);
      }
      if (fPssw > 0.05) {
        const dfP = f - fPssw;
        val += 0.35 * (g2Pssw / (dfP * dfP + g2Pssw));
      }
      powerMatrix[off + c] = val;
    }
  }

  const lockInMatrix = computeLockInDerivative(powerMatrix, fieldsT, nFields, nFreqs);
  return {
    sweepParamName: "μ₀H₀",
    sweepParamUnit: "mT",
    isMagneticFieldAxis: true,
    fieldQuantityKind: "flux_density_B",
    isNumericAxis: true,
    displayScaleFromT: 1e3,
    hasValidLockIn: true,
    fieldsT,
    paramAxisDisplay,
    freqsGHz,
    powerMatrix,
    lockInMatrix,
    nFields,
    nFreqs,
    ridgeFieldsT: [],
    ridgeFreqsGHz: [],
    ridgeFwhmGHz: [],
    isSimulated: false,
    sourceLabel: "ANALYTIC MODEL (Kittel)",
  };
}

export interface ResolveResonanceBundleInput {
  readonly activeSource: AnalysisSource | null;
  readonly activeDerivedDatasetId: string | null;
  readonly registry: DerivedDatasetRegistry;
  readonly material: ResonanceMaterialConfig;
  readonly analyticOverlayEnabled: boolean;
  readonly antennaPreset: VirtualAntennaPreset;
  readonly antennaConfig: VirtualAntennaConfig;
  readonly useAntennaReweighting: boolean;
  readonly fitModel: ResonanceFitModel;
  readonly fitChannel: "chi_imag" | "power_abs";
  readonly cursorWindowGHz: readonly [number, number] | null;
  readonly simulatedModes?: readonly AntennaCouplingModeInput[];
  readonly nativeResponseSweepPayload?: unknown | null;
  readonly nativeSolverDiagnosticsPayload?: unknown | null;
  readonly api?: ControlRoomApiTargetLike | null;
  readonly sessionScopeKey?: string | null;
  readonly ownerKey?: string | null;
}

function hasCudssSolverProvenance(payload: unknown): boolean {
  if (!payload || typeof payload !== "object") return false;
  const rec = payload as Record<string, unknown>;
  const diagnostics =
    rec.diagnostics && typeof rec.diagnostics === "object"
      ? (rec.diagnostics as Record<string, unknown>)
      : null;
  const provenance =
    rec.provenance && typeof rec.provenance === "object"
      ? (rec.provenance as Record<string, unknown>)
      : null;
  const candidates = [
    rec.solver_method,
    rec.resolved_solver_method,
    rec.direct_solver_package,
    rec.solver_algorithm,
    rec.linear_solver,
    rec.solver_backend,
    diagnostics?.solver_method,
    diagnostics?.resolved_solver_method,
    diagnostics?.direct_solver_package,
    diagnostics?.solver_algorithm,
    diagnostics?.linear_solver,
    provenance?.solver_method,
    provenance?.resolved_solver_method,
    provenance?.direct_solver_package,
    provenance?.solver_algorithm,
  ];
  return candidates.some((val) => {
    if (typeof val !== "string") return false;
    const lower = val.trim().toLowerCase();
    return lower.includes("cudss") || lower === "gpu_sparse_direct";
  });
}

function isSyntheticResonancePayload(payload: unknown): boolean {
  if (!payload || typeof payload !== "object") return false;
  const rec = payload as { synthetic_fallback?: unknown; isSynthetic?: unknown };
  return rec.synthetic_fallback === true || rec.isSynthetic === true;
}

/**
 * Extracts `AntennaCouplingModeInput[]` from a scoped `eigen_spectrum` derived dataset
 * or native solver modal manifest payload, preserving `spatialField` when available so
 * Virtual Antenna / mu-BLS re-weighting integrates true spatial eigenvectors.
 */
export interface ExtractAntennaModesOptions {
  /** Explicit sample index to extract from multi-sample `spectrum.v2` payloads. */
  readonly sampleIndex?: number;
  /** Target bias field in Tesla used to pick the closest sample from a field-sweep `spectrum.v2`. */
  readonly targetFieldT?: number;
}

function extractSampleBiasFieldT(sample: Record<string, unknown>): number | null {
  for (const key of [
    "bias_field_t",
    "field_t",
    "b_ext_t",
    "h0_t",
    "magnetic_field_t",
    "external_field_t",
  ]) {
    const val = sample[key];
    if (typeof val === "number" && Number.isFinite(val)) {
      return val;
    }
  }
  const params = sample.parameters;
  if (params && typeof params === "object") {
    const p = params as Record<string, unknown>;
    for (const key of ["bias_field_t", "field_t", "b_ext_t", "h0_t", "B_ext", "H0"]) {
      const val = p[key];
      if (typeof val === "number" && Number.isFinite(val)) {
        return val;
      }
    }
  }
  return null;
}

export function extractAntennaModesFromEigenPayload(
  payload: unknown,
  options?: ExtractAntennaModesOptions,
): AntennaCouplingModeInput[] {
  if (!payload || typeof payload !== "object") return [];
  const rec = payload as Record<string, unknown>;
  const rawList: unknown[] = [];
  if (Array.isArray(rec.modes)) {
    rawList.push(...rec.modes);
  } else if (Array.isArray(rec.eigenmodes)) {
    rawList.push(...rec.eigenmodes);
  } else if (Array.isArray(rec.items)) {
    // Keep only items belonging to a single sample so multi-sample field sweeps
    // are never collapsed into a single-field FMR susceptibility curve.
    const eigenItems: Record<string, unknown>[] = [];
    for (const item of rec.items) {
      if (!item || typeof item !== "object") continue;
      const it = item as Record<string, unknown>;
      if (it.item_kind && it.item_kind !== "eigen_mode") continue;
      eigenItems.push(it);
    }
    const targetSampleId =
      options?.sampleIndex !== undefined
        ? eigenItems.find(
            (it) =>
              it.sample_index === options.sampleIndex ||
              it.sample_id === `sample-${String(options.sampleIndex).padStart(4, "0")}`,
          )?.sample_id ?? null
        : (eigenItems.find((it) => typeof it.sample_id === "string")?.sample_id ?? null);
    for (const it of eigenItems) {
      if (targetSampleId && typeof it.sample_id === "string" && it.sample_id !== targetSampleId) {
        continue;
      }
      if (
        options?.sampleIndex !== undefined &&
        typeof it.sample_index === "number" &&
        it.sample_index !== options.sampleIndex
      ) {
        continue;
      }
      rawList.push(it);
    }
  } else if (Array.isArray(rec.samples)) {
    const validSamples = rec.samples.filter(
      (sample): sample is Record<string, unknown> =>
        Boolean(sample && typeof sample === "object" && Array.isArray((sample as Record<string, unknown>).modes)),
    );
    if (validSamples.length > 0) {
      let chosen: Record<string, unknown> | undefined;
      if (options?.sampleIndex !== undefined) {
        chosen =
          validSamples.find((s) => s.sample_index === options.sampleIndex) ??
          validSamples[options.sampleIndex];
      } else if (
        options?.targetFieldT !== undefined &&
        Number.isFinite(options.targetFieldT)
      ) {
        let bestDelta = Number.POSITIVE_INFINITY;
        for (const s of validSamples) {
          const f = extractSampleBiasFieldT(s);
          if (f !== null) {
            const delta = Math.abs(f - options.targetFieldT);
            if (delta < bestDelta) {
              bestDelta = delta;
              chosen = s;
            }
          }
        }
      }
      if (!chosen) {
        chosen =
          validSamples.find((s) => s.sample_index === 0) ?? validSamples[0];
      }
      const sampleModes = chosen?.modes;
      if (Array.isArray(sampleModes)) {
        rawList.push(...sampleModes);
      }
    }
  } else if (Array.isArray(payload)) {
    rawList.push(...payload);
  }
  const out: AntennaCouplingModeInput[] = [];
  for (let i = 0; i < rawList.length; i++) {
    const item = rawList[i];
    if (!item || typeof item !== "object") continue;
    const m = item as Record<string, unknown>;
    const freqGHzRaw =
      typeof m.frequencyGHz === "number"
        ? m.frequencyGHz
        : typeof m.frequency_ghz === "number"
          ? m.frequency_ghz
          : typeof m.frequency_real_hz === "number"
            ? m.frequency_real_hz * 1e-9
            : typeof m.frequency_hz === "number"
              ? m.frequency_hz * 1e-9
              : Number.NaN;
    if (!Number.isFinite(freqGHzRaw) || freqGHzRaw <= 0) continue;

    const imagGHz =
      typeof m.imaginaryFrequencyGHz === "number"
        ? m.imaginaryFrequencyGHz
        : typeof m.frequency_imag_hz === "number"
          ? m.frequency_imag_hz * 1e-9
          : Number.NaN;
    const fwhmGHz =
      typeof m.fwhmGHz === "number" && Number.isFinite(m.fwhmGHz) && m.fwhmGHz > 0
        ? m.fwhmGHz
        : typeof m.linewidth_ghz === "number" && Number.isFinite(m.linewidth_ghz) && m.linewidth_ghz > 0
          ? m.linewidth_ghz
          : typeof m.linewidth_hz === "number" && Number.isFinite(m.linewidth_hz) && m.linewidth_hz > 0
            ? m.linewidth_hz * 1e-9
            : Number.isFinite(imagGHz) && Math.abs(imagGHz) > 0
              ? 2 * Math.abs(imagGHz)
              : undefined;
    const alphaEff =
      typeof m.alphaEff === "number" && Number.isFinite(m.alphaEff)
        ? m.alphaEff
        : typeof m.effective_damping === "number" && Number.isFinite(m.effective_damping)
          ? m.effective_damping
          : typeof m.alpha_eff === "number" && Number.isFinite(m.alpha_eff)
            ? m.alpha_eff
            : Number.isFinite(imagGHz) && freqGHzRaw > 0
              ? Math.abs(imagGHz) / freqGHzRaw
              : undefined;

    const id =
      typeof m.id === "string" || typeof m.id === "number"
        ? m.id
        : typeof m.mode_index === "number"
          ? m.mode_index
          : typeof m.raw_mode_index === "number"
            ? m.raw_mode_index
            : typeof m.index === "number"
              ? m.index
              : `mode-${i}`;
    const label =
      typeof m.label === "string"
        ? m.label
        : typeof m.name === "string"
          ? m.name
          : `Mode ${id}`;

    const entry: AntennaCouplingModeInput = {
      id,
      label,
      frequencyGHz: freqGHzRaw,
      ...(fwhmGHz !== undefined ? { fwhmGHz } : {}),
      ...(alphaEff !== undefined ? { alphaEff } : {}),
      ...(typeof m.azimuthalIndex === "number" ? { azimuthalIndex: m.azimuthalIndex } : {}),
      ...(typeof m.radialIndex === "number" ? { radialIndex: m.radialIndex } : {}),
      ...(typeof m.wavevectorRadPerUm === "number"
        ? { wavevectorRadPerUm: m.wavevectorRadPerUm }
        : {}),
      ...(typeof m.veffRatio === "number" ? { veffRatio: m.veffRatio } : {}),
      ...(m.spatialField && typeof m.spatialField === "object"
        ? { spatialField: m.spatialField as NonNullable<AntennaCouplingModeInput["spatialField"]> }
        : {}),
    };
    out.push(entry);
  }
  return out;
}

/**
 * Resolves complex susceptibility spectrum, Virtual Antenna re-weighting,
 * inline A/B cursor Lorentzian/Dyson peak fit, clickable 2D P(H_0, f) / dP/dH heatmap,
 * Kittel fit + Decision 2B ANALYTIC MODEL Kittel curve, and Gilbert alpha + TMS fit.
 */
export function resolveResonanceBundle(
  input: ResolveResonanceBundleInput,
): ResolvedResonanceBundle {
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
      ? input.registry.listForModule("analysis.resonance", activeSourceId, effectiveOwnerKey)
      : input.registry.listForModule("analysis.resonance", undefined, effectiveOwnerKey);
  const availableDerivedDatasets = rawModuleDatasets.filter((d) => {
    if (d.isSynthetic === true) return false;
    return !isSyntheticResonancePayload(input.registry.getPayload(d.payloadLeaseId));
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
      direct.compatibleModules.includes("analysis.resonance") &&
      !isSyntheticResonancePayload(input.registry.getPayload(direct.payloadLeaseId))
    ) {
      activeDerivedDataset = direct;
    }
  }
  if (!activeDerivedDataset && availableDerivedDatasets.length > 0) {
    activeDerivedDataset = availableDerivedDatasets[availableDerivedDatasets.length - 1] ?? null;
  }

  // Locate sweep map (`folder_sweep_map` or `fmr_field_map`), overlay bundle, FMR spectrum, and eigen spectrum if registered
  const sweepDataset =
    (activeDerivedDataset &&
    (activeDerivedDataset.datasetKind === "folder_sweep_map" ||
      activeDerivedDataset.datasetKind === "fmr_field_map")
      ? activeDerivedDataset
      : availableDerivedDatasets.find(
          (d) => d.datasetKind === "folder_sweep_map" || d.datasetKind === "fmr_field_map",
        )) ?? null;

  const overlayDataset =
    availableDerivedDatasets.find((d) => d.datasetKind === "folder_overlay_bundle") ?? null;
  const fmrSpectrumDataset =
    (activeDerivedDataset && activeDerivedDataset.datasetKind === "fmr_spectrum"
      ? activeDerivedDataset
      : availableDerivedDatasets.find((d) => d.datasetKind === "fmr_spectrum")) ?? null;
  const eigenSpectrumDataset =
    (activeDerivedDataset && activeDerivedDataset.datasetKind === "eigen_spectrum"
      ? activeDerivedDataset
      : availableDerivedDatasets.find((d) => d.datasetKind === "eigen_spectrum")) ?? null;

  // 1. Parse overlay series if available
  const overlayPayload = overlayDataset
    ? input.registry.getPayload<FolderBatchOverlayBundlePayload>(overlayDataset.payloadLeaseId)
    : undefined;
  const overlaySeries = overlayPayload?.series ?? [];

  // 2. Parse 2D Sweep Map (`folder_sweep_map` or `fmr_field_map`) with strict physical axis validation & ascending row sort
  let fieldMap: FieldFrequencyMapData = buildAnalyticFieldMap(input.material);
  const sweepPayload = sweepDataset
    ? input.registry.getPayload<FolderBatchSweepMapPayload | Record<string, unknown>>(
        sweepDataset.payloadLeaseId,
      )
    : undefined;

  if (sweepPayload && typeof sweepPayload === "object") {
    const sp = sweepPayload as Partial<FolderBatchSweepMapPayload>;
    if (
      Array.isArray(sp.paramValues) &&
      Array.isArray(sp.frequenciesHz) &&
      sp.values &&
      sp.shape &&
      sp.shape[0] >= 1 &&
      sp.shape[1] >= 2
    ) {
      const nFields = sp.shape[0];
      const nFreqs = sp.shape[1];
      const paramName = sp.sweepParamName ?? "Parameter";
      const unit = sp.sweepParamUnit ?? "";
      const parsedAxis = parseMagneticFieldSweepAxis(paramName, sp.paramValues, unit);
      const rawMatrix = Float64Array.from(sp.values);

      // Sort rows strictly in ascending order of numeric sweep coordinate so descending sweeps render & fit cleanly
      const rowOrder: number[] = Array.from({ length: nFields }, (_, i) => i);
      if (parsedAxis.isNumericAxis) {
        rowOrder.sort((a, b) => {
          const va = parsedAxis.paramAxisDisplay[a] ?? a;
          const vb = parsedAxis.paramAxisDisplay[b] ?? b;
          return va === vb ? a - b : va - vb;
        });
      }

      const sortedFieldsT = rowOrder.map((idx) => parsedAxis.fieldsT[idx] ?? Number.NaN);
      const sortedDisplay = rowOrder.map((idx) => parsedAxis.paramAxisDisplay[idx] ?? idx);
      const sortedCategories = parsedAxis.categoryLabels
        ? rowOrder.map((idx) => parsedAxis.categoryLabels![idx] ?? "")
        : undefined;
      const sortedPower = new Float64Array(nFields * nFreqs);
      for (let dst = 0; dst < nFields; dst++) {
        const src = rowOrder[dst]!;
        const srcOff = src * nFreqs;
        const dstOff = dst * nFreqs;
        for (let c = 0; c < nFreqs; c++) {
          sortedPower[dstOff + c] = rawMatrix[srcOff + c] ?? Number.NaN;
        }
      }

      const freqsGHz = sp.frequenciesHz.map((f) => f * 1e-9);
      const lockInMatrix = parsedAxis.isMagneticFieldAxis
        ? computeLockInDerivative(sortedPower, sortedFieldsT, nFields, nFreqs)
        : new Float64Array(nFields * nFreqs).fill(Number.NaN);
      let hasValidLockIn = false;
      if (parsedAxis.isMagneticFieldAxis) {
        for (let i = 0; i < lockInMatrix.length; i++) {
          if (Number.isFinite(lockInMatrix[i])) {
            hasValidLockIn = true;
            break;
          }
        }
      }
      const extracted = parsedAxis.isMagneticFieldAxis
        ? extractRidgeFromMatrix(sortedFieldsT, freqsGHz, sortedPower, nFields, nFreqs)
        : { ridgeFieldsT: [], ridgeFreqsGHz: [], ridgeFwhmGHz: [] };

      fieldMap = {
        sweepParamName: paramName,
        sweepParamUnit: unit,
        isMagneticFieldAxis: parsedAxis.isMagneticFieldAxis,
        fieldQuantityKind: parsedAxis.fieldQuantityKind,
        isNumericAxis: parsedAxis.isNumericAxis,
        displayScaleFromT: parsedAxis.displayScaleFromT,
        ...(sortedCategories ? { categoryLabels: sortedCategories } : {}),
        hasValidLockIn,
        fieldsT: sortedFieldsT,
        paramAxisDisplay: sortedDisplay,
        freqsGHz,
        powerMatrix: sortedPower,
        lockInMatrix,
        nFields,
        nFreqs,
        ridgeFieldsT: extracted.ridgeFieldsT,
        ridgeFreqsGHz: extracted.ridgeFreqsGHz,
        ridgeFwhmGHz: extracted.ridgeFwhmGHz,
        isSimulated: true,
        sourceLabel: sweepDataset?.label ?? "Sweep Map",
      };
    }
  }

  // 3. Parse simulated FMR complex susceptibility spectrum (if available)
  let simulatedSpectrum: ComplexSusceptibilitySpectrum | null = null;
  let simulatedPayloadForProvenance: unknown = null;
  if (fmrSpectrumDataset) {
    const rawSpec = input.registry.getPayload(fmrSpectrumDataset.payloadLeaseId);
    const parsed = extractComplexSusceptibility(rawSpec);
    if (parsed.freqsHz.length > 0) {
      simulatedSpectrum = parsed;
      simulatedPayloadForProvenance = rawSpec;
    }
  } else if (input.nativeResponseSweepPayload != null) {
    const parsed = extractComplexSusceptibility(input.nativeResponseSweepPayload);
    if (parsed.freqsHz.length > 0) {
      simulatedSpectrum = parsed;
      simulatedPayloadForProvenance = input.nativeResponseSweepPayload;
    }
  } else if (overlaySeries.length > 0) {
    const first = overlaySeries[0]!;
    const parsed = extractComplexSusceptibility(
      {
        freqsHz: first.frequenciesHz,
        chiReal: first.chiReal,
        chiImag: first.chiImag,
      },
      {
        isCalibratedSusceptibility: false,
        quantityLabel: "m̃(f) (uncalibrated FFT, arb.)",
      },
    );
    if (parsed.freqsHz.length > 0) {
      simulatedSpectrum = parsed;
    }
  } else if (activeDerivedDataset) {
    const raw = input.registry.getPayload<Partial<TrajectoryPostprocessResult>>(
      activeDerivedDataset.payloadLeaseId,
    );
    if (raw && Array.isArray(raw.frequencies_hz) && Array.isArray(raw.chi_real) && Array.isArray(raw.chi_imag)) {
      const parsed = extractComplexSusceptibility(
        {
          freqsHz: raw.frequencies_hz,
          chiReal: raw.chi_real,
          chiImag: raw.chi_imag,
        },
        {
          isCalibratedSusceptibility: false,
          quantityLabel: "m̃(f) (uncalibrated FFT, arb.)",
        },
      );
      if (parsed.freqsHz.length > 0) {
        simulatedSpectrum = parsed;
      }
    }
  }

  // 4. Virtual Antenna / mu-BLS re-weighting (prefer explicit simulatedModes, then scoped eigen_spectrum dataset, else analytic modes)
  const scopedEigenModes: AntennaCouplingModeInput[] =
    eigenSpectrumDataset
      ? extractAntennaModesFromEigenPayload(
          input.registry.getPayload(eigenSpectrumDataset.payloadLeaseId),
        )
      : [];
  const effectiveSimulatedModes: readonly AntennaCouplingModeInput[] =
    input.simulatedModes && input.simulatedModes.length > 0
      ? input.simulatedModes
      : scopedEigenModes;
  const hasSimulatedModes = effectiveSimulatedModes.length > 0;

  const antennaModes: readonly AntennaCouplingModeInput[] = hasSimulatedModes
    ? effectiveSimulatedModes
    : buildAnalyticResonanceModes(input.material, input.antennaConfig);

  const resolvedTimeConvention =
    simulatedSpectrum?.timeConvention ?? input.antennaConfig.timeConvention;

  const antennaResult = computeAntennaCouplingWeights(
    antennaModes,
    input.antennaPreset,
    {
      ...input.antennaConfig,
      fallbackAlpha: input.material.alpha,
      ...(resolvedTimeConvention ? { timeConvention: resolvedTimeConvention } : {}),
    },
  );

  // Build active susceptibility spectrum (simulated, antenna-reweighted, or Decision 2B analytic)
  const useAntennaCurve = input.useAntennaReweighting || simulatedSpectrum === null;
  let spectrum: ComplexSusceptibilitySpectrum;
  let isAnalyticSpectrum: boolean;
  let spectrumBadge: "ANALYTIC MODEL" | "SIMULATED" | "ANTENNA RE-WEIGHTED";

  if (!useAntennaCurve && simulatedSpectrum) {
    spectrum = simulatedSpectrum;
    isAnalyticSpectrum = false;
    spectrumBadge = "SIMULATED";
  } else {
    const freqsHz = antennaResult.freqsGHz.map((f) => f * 1e9);
    const phaseRad = antennaResult.chiReal.map((re, i) =>
      Math.atan2(antennaResult.chiImag[i] ?? 0, re),
    );
    spectrum = {
      freqsHz,
      freqsGHz: antennaResult.freqsGHz,
      chiReal: antennaResult.chiReal,
      chiImag: antennaResult.chiImag,
      chiAbs: antennaResult.chiAbs,
      phaseRad,
      powerAbs: antennaResult.powerAbs,
      sourceKind: "complex_arrays",
      isCalibratedSusceptibility: false,
      quantityLabel: "χ′, χ″ (rel.)",
      powerAbsKind: "relative_omega_chi_imag",
      powerAbsUnit: "arb.",
      ...(resolvedTimeConvention ? { timeConvention: resolvedTimeConvention } : {}),
    };
    isAnalyticSpectrum = !hasSimulatedModes;
    spectrumBadge = isAnalyticSpectrum ? "ANALYTIC MODEL" : "ANTENNA RE-WEIGHTED";
  }
  const isCudssProvenance =
    !useAntennaCurve &&
    simulatedSpectrum !== null &&
    (hasCudssSolverProvenance(simulatedPayloadForProvenance) ||
      hasCudssSolverProvenance(input.nativeSolverDiagnosticsPayload));

  // 5. Inline non-modal A/B cursor resonance peak fit (Lorentzian or Dyson)
  const fExtrema = minMaxFinite(spectrum.freqsGHz);
  const fMin = fExtrema?.min ?? 0;
  const fMax = fExtrema?.max ?? 20;
  const defaultWindowGHz: readonly [number, number] = [
    fMin + 0.15 * (fMax - fMin),
    fMax - 0.15 * (fMax - fMin),
  ];
  const cursorWindowGHz: readonly [number, number] = input.cursorWindowGHz
    ? [
        Math.max(fMin, Math.min(input.cursorWindowGHz[0], input.cursorWindowGHz[1])),
        Math.min(fMax, Math.max(input.cursorWindowGHz[0], input.cursorWindowGHz[1])),
      ]
    : defaultWindowGHz;

  const fitValues =
    input.fitChannel === "power_abs" ? spectrum.powerAbs : spectrum.chiImag;
  const peakFit = fitResonancePeak(
    spectrum.freqsHz,
    fitValues,
    [cursorWindowGHz[0] * 1e9, cursorWindowGHz[1] * 1e9],
    input.fitModel,
  );

  // 6. Kittel fit on simulated magnetic-field map ridges + Decision 2B ANALYTIC MODEL Kittel curve
  const effectiveMeffT = resolveEffectiveMeffT(input.material);
  const activeEllipticity = resolveActiveEllipticity(input.material);
  const gammaGHzPerT = resolveGammaGHzPerT(input.material.gamma);

  const kittelFit =
    fieldMap.isSimulated && fieldMap.isMagneticFieldAxis && fieldMap.ridgeFieldsT.length >= 2
      ? fitKittelCurve(fieldMap.ridgeFieldsT, fieldMap.ridgeFreqsGHz, {
          Ms: input.material.Ms,
          Meff_T: effectiveMeffT,
          Hk_T: input.material.Hk_T,
          gamma: input.material.gamma,
          geometry: input.material.geometry,
          fitGamma: input.material.fitGamma,
        })
      : null;
  const kittelFitGFactor = kittelFit ? landeGFactorFromGamma(kittelFit.gammaGHzPerT) : null;

  const analyticKittelFieldsT = fieldMap.isMagneticFieldAxis ? fieldMap.fieldsT : [];
  const analyticKittelFreqsGHz =
    analyticKittelFieldsT.length > 0
      ? evalKittelCurveGHz(analyticKittelFieldsT, {
          Ms: input.material.Ms,
          Meff_T: effectiveMeffT,
          Hk_T: input.material.Hk_T,
          gamma: input.material.gamma,
          geometry: input.material.geometry,
        })
      : [];
  const analyticKittelPsswGHz =
    input.material.showPssw && analyticKittelFieldsT.length > 0
      ? evalKittelCurveGHz(analyticKittelFieldsT, {
          Ms: input.material.Ms,
          Meff_T: effectiveMeffT,
          Hk_T: input.material.Hk_T,
          gamma: input.material.gamma,
          geometry: input.material.geometry,
          Aex: input.material.Aex,
          d_nm: input.material.d_nm,
          psswOrder: 1,
        })
      : null;

  // 7. Gilbert linewidth Delta f(f) & field-swept mu_0 Delta H(f) + Arias-Mills TMS fit
  const fitMeffT = kittelFit?.Meff_T ?? effectiveMeffT;
  const fitHkT = kittelFit?.Hk_T ?? input.material.Hk_T;
  const fitGammaGHzPerT = kittelFit?.gammaGHzPerT ?? gammaGHzPerT;
  const gilbertPoints: { freqGHz: number; fwhmGHz: number; deltaHmT: number }[] = [];
  const gilbertPointEllipticities: number[] = [];

  if (fieldMap.isSimulated && fieldMap.isMagneticFieldAxis && fieldMap.ridgeFreqsGHz.length >= 2) {
    for (let i = 0; i < fieldMap.ridgeFreqsGHz.length; i++) {
      const f = fieldMap.ridgeFreqsGHz[i]!;
      const w = fieldMap.ridgeFwhmGHz[i]!;
      const hT = fieldMap.ridgeFieldsT[i]!;
      // Strictly exclude peaks without valid finite FWHM crossings (e.g. truncated windows)
      if (!Number.isFinite(f) || !Number.isFinite(w) || w <= 0 || !Number.isFinite(hT)) {
        continue;
      }
      const eps =
        input.material.useExactEllipticity === false
          ? Math.max(1.0, input.material.ellipticity)
          : evalKittelEllipticity(hT, {
              Ms: input.material.Ms,
              Meff_T: fitMeffT,
              Hk_T: fitHkT,
              gamma: fitGammaGHzPerT,
              geometry: input.material.geometry,
            });
      gilbertPointEllipticities.push(eps);
      const deltaHmT = (w / Math.max(1e-6, fitGammaGHzPerT * eps)) * 1e3;
      gilbertPoints.push({ freqGHz: f, fwhmGHz: w, deltaHmT });
    }
  } else if (hasSimulatedModes && effectiveSimulatedModes.length >= 2) {
    for (const m of effectiveSimulatedModes) {
      // Never fabricate linewidth points from user material.alpha when the solver did not publish FWHM.
      const fwhm = m.fwhmGHz;
      if (fwhm == null || !Number.isFinite(m.frequencyGHz) || !Number.isFinite(fwhm) || fwhm <= 0) continue;
      const eps = activeEllipticity;
      gilbertPointEllipticities.push(eps);
      const deltaHmT = (fwhm / Math.max(1e-6, gammaGHzPerT * eps)) * 1e3;
      gilbertPoints.push({ freqGHz: m.frequencyGHz, fwhmGHz: fwhm, deltaHmT });
    }
  }

  const gilbertFit =
    gilbertPoints.length >= 2
      ? fitGilbertLinewidth(
          gilbertPoints.map((p) => p.freqGHz),
          gilbertPoints.map((p) => p.fwhmGHz),
          {
            ellipticity: activeEllipticity,
            ...(input.material.useExactEllipticity !== false && gilbertPointEllipticities.length === gilbertPoints.length
              ? { fieldEllipticities: gilbertPointEllipticities }
              : {}),
            Meff_T: fitMeffT,
            gamma: fitGammaGHzPerT,
            geometry: input.material.geometry,
          },
        )
      : null;

  const gilbertFitLinearDeltaHmT = gilbertFit
    ? gilbertFit.linearCurveGHz.map((df, i) => {
        const eps = gilbertPointEllipticities[i] ?? activeEllipticity;
        return (df / Math.max(1e-6, fitGammaGHzPerT * eps)) * 1e3;
      })
    : [];
  const gilbertFitTmsDeltaHmT = gilbertFit
    ? gilbertFit.tmsCurveGHz.map((df, i) => {
        const eps = gilbertPointEllipticities[i] ?? activeEllipticity;
        return (df / Math.max(1e-6, fitGammaGHzPerT * eps)) * 1e3;
      })
    : [];

  const analyticGilbertFreqsGHz: number[] = [];
  const analyticGilbertFwhmGHz: number[] = [];
  const analyticGilbertDeltaHmT: number[] = [];
  for (let i = 0; i < analyticKittelFreqsGHz.length; i++) {
    const f = analyticKittelFreqsGHz[i]!;
    if (!Number.isFinite(f) || f <= 0.05) continue;
    const hT = analyticKittelFieldsT[i]!;
    if (!Number.isFinite(hT)) continue;
    const eps = resolveActiveEllipticity(input.material, hT);
    const fwhm = input.material.df0GHz + 2 * input.material.alpha * eps * f;
    const dHmT = (fwhm / Math.max(1e-6, gammaGHzPerT * eps)) * 1e3;
    analyticGilbertFreqsGHz.push(f);
    analyticGilbertFwhmGHz.push(fwhm);
    analyticGilbertDeltaHmT.push(dHmT);
  }

  return {
    spectrum,
    isAnalyticSpectrum,
    spectrumBadge,
    isCudssProvenance,
    antennaResult,
    peakFit,
    activeFitChannel: input.fitChannel,
    cursorWindowGHz,
    overlaySeries,
    fieldMap,
    effectiveMeffT,
    activeEllipticity,
    kittelFit,
    kittelFitGFactor,
    analyticKittelFieldsT,
    analyticKittelFreqsGHz,
    analyticKittelPsswGHz,
    gilbertPoints,
    gilbertFit,
    gilbertFitLinearDeltaHmT,
    gilbertFitTmsDeltaHmT,
    analyticGilbertFreqsGHz,
    analyticGilbertFwhmGHz,
    analyticGilbertDeltaHmT,
    analyticOverlayVisible: input.analyticOverlayEnabled,
    activeDerivedDataset,
    availableDerivedDatasets,
  };
}

/** Handles clicking a `(fieldT, freqGHz)` pixel in the Field-Frequency heatmap. */
export function handleFieldMapPointPick(
  fieldT: number | null,
  freqGHz: number,
  bundle: ResolvedResonanceBundle,
  store: AnalysisContextStore,
): void {
  store.patchFocus({
    ...(fieldT !== null && Number.isFinite(fieldT) ? { fieldValueT: fieldT } : {}),
    frequencyHz: freqGHz * 1e9,
  });
  if (!bundle.fieldMap.isSimulated) {
    store.setAnalyticOnlyNotice(true, DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE);
  }
}

// Numeric Inferno & RdBu colormap stops for pure ImageData rendering (0 raw hex/rgb literals)
const INFERNO_LUT: readonly (readonly [number, number, number])[] = [
  [11, 8, 28],
  [54, 15, 102],
  [120, 28, 109],
  [187, 55, 84],
  [237, 105, 37],
  [251, 180, 26],
  [252, 255, 164],
];

const RDBU_LUT: readonly (readonly [number, number, number])[] = [
  [44, 102, 204],
  [120, 174, 232],
  [232, 236, 244],
  [238, 150, 128],
  [208, 46, 74],
];

function sampleLut(
  lut: readonly (readonly [number, number, number])[],
  t: number,
): readonly [number, number, number] {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
  const scaled = clamped * (lut.length - 1);
  const idx0 = Math.min(lut.length - 2, Math.floor(scaled));
  const frac = scaled - idx0;
  const c0 = lut[idx0]!;
  const c1 = lut[idx0 + 1]!;
  return [
    Math.round(c0[0] + frac * (c1[0] - c0[0])),
    Math.round(c0[1] + frac * (c1[1] - c0[1])),
    Math.round(c0[2] + frac * (c1[2] - c0[2])),
  ];
}

/**
 * Generates an RGBA pixel buffer for the 2D Field-Frequency heatmap (`P(param, f)` or lock-in `dP/dH`)
 * using pure numeric LUT interpolation (0 raw hex/rgb literals, 0 WebGL).
 * Non-finite (`NaN`) cells render transparently (`alpha = 0`) rather than clamping to minimum color.
 */
export function buildFieldMapPixels(
  fieldMap: FieldFrequencyMapData,
  mode: FieldMapDisplayMode,
): { readonly width: number; readonly height: number; readonly rgba: Uint8ClampedArray } {
  const width = fieldMap.nFields;
  const height = fieldMap.nFreqs;
  const rgba = new Uint8ClampedArray(width * height * 4);
  const matrix = mode === "lockin_dpdh" ? fieldMap.lockInMatrix : fieldMap.powerMatrix;
  const extrema = minMaxFinite(matrix);

  if (mode === "lockin_dpdh") {
    const absMax = Math.max(
      1e-9,
      Math.abs(extrema?.min ?? 0),
      Math.abs(extrema?.max ?? 0),
    );
    for (let c = 0; c < height; c++) {
      // Top row = highest frequency
      const freqIdx = height - 1 - c;
      for (let r = 0; r < width; r++) {
        const val = matrix[r * height + freqIdx];
        const out = (c * width + r) * 4;
        if (val === undefined || !Number.isFinite(val)) {
          rgba[out + 3] = 0;
          continue;
        }
        const t = 0.5 + 0.5 * (val / absMax);
        const [cr, cg, cb] = sampleLut(RDBU_LUT, t);
        rgba[out] = cr;
        rgba[out + 1] = cg;
        rgba[out + 2] = cb;
        rgba[out + 3] = 255;
      }
    }
  } else {
    const lo = extrema?.min ?? 0;
    const span = Math.max(1e-9, (extrema?.max ?? 1) - lo);
    for (let c = 0; c < height; c++) {
      const freqIdx = height - 1 - c;
      for (let r = 0; r < width; r++) {
        const val = matrix[r * height + freqIdx];
        const out = (c * width + r) * 4;
        if (val === undefined || !Number.isFinite(val)) {
          rgba[out + 3] = 0;
          continue;
        }
        const t = (val - lo) / span;
        const [cr, cg, cb] = sampleLut(INFERNO_LUT, t);
        rgba[out] = cr;
        rgba[out + 1] = cg;
        rgba[out + 2] = cb;
        rgba[out + 3] = 255;
      }
    }
  }

  return { width, height, rgba };
}

/** Generates a reproducible Python script for FMR Kittel / Smit–Beljers & Gilbert spectroscopy analysis. */
export function generateResonancePythonSnippet(
  material: ResonanceMaterialConfig,
  antennaPreset: VirtualAntennaPreset,
  fitModel: ResonanceFitModel,
  fitSummary: ResonancePeakFitResult,
): string {
  const meffT = resolveEffectiveMeffT(material);
  const thetaHDeg = material.geometry === "oop" ? 90.0 : 0.0;

  return [
    "# Fullmag Analyze Studio — FMR Susceptibility, Smit–Beljers Kittel & Gilbert Fit",
    "import numpy as np",
    "",
    `geometry = "${material.geometry}"`,
    `theta_H_deg = ${thetaHDeg}`,
    `Ms = ${material.Ms}  # A/m`,
    `Ku_perp_kJpm3 = ${material.Ku_perp_kJpm3 ?? 0}  # kJ/m^3`,
    `Hk_T = ${material.Hk_T}  # T`,
    `H0_mT = ${material.H0_mT}  # mT`,
    `Aex = ${material.Aex}  # J/m`,
    `d_nm = ${material.d_nm}  # nm`,
    `alpha = ${material.alpha}`,
    `df0_GHz = ${material.df0GHz}`,
    `gamma_GHz_T = ${material.gamma}`,
    `use_exact_ellipticity = ${material.useExactEllipticity === false ? "False" : "True"}`,
    `manual_ellipticity = ${material.ellipticity}`,
    `antenna_preset = "${antennaPreset}"`,
    `fit_model = "${fitModel}"`,
    `fitted_fr_GHz = ${(fitSummary.fResHz * 1e-9).toFixed(4)}`,
    `fitted_fwhm_GHz = ${(fitSummary.fwhmHz * 1e-9).toFixed(4)}`,
    `fitted_Q = ${fitSummary.qFactor.toFixed(2)}`,
    "",
    "mu0 = 4e-7 * np.pi",
    `Meff_T = mu0 * Ms - 2.0 * (Ku_perp_kJpm3 * 1e3) / Ms  # = ${meffT.toFixed(4)} T`,
    "def eval_smit_beljers(H_arr, theta_H_deg, Meff_T, Hk_T, gamma_GHz_T):",
    "    th_H = np.deg2rad(theta_H_deg)",
    "    th_grid = np.linspace(0.0, 0.5 * np.pi, 361)",
    "    f_out, eps_out = np.zeros_like(H_arr), np.ones_like(H_arr)",
    "    for idx, B0 in enumerate(H_arr):",
    "        E = -B0 * np.cos(th_grid - th_H) + 0.5 * Meff_T * np.sin(th_grid) ** 2 - 0.5 * Hk_T * np.cos(th_grid) ** 2",
    "        th_M = float(th_grid[int(np.argmin(E))])",
    "        for _ in range(16):",
    "            g = B0 * np.sin(th_M - th_H) + 0.5 * (Meff_T + Hk_T) * np.sin(2.0 * th_M)",
    "            h = B0 * np.cos(th_M - th_H) + (Meff_T + Hk_T) * np.cos(2.0 * th_M)",
    "            if h <= 1e-9: break",
    "            th_M = float(np.clip(th_M - g / h, 0.0, 0.5 * np.pi))",
    "        h_th = max(0.0, B0 * np.cos(th_M - th_H) + (Meff_T + Hk_T) * np.cos(2.0 * th_M))",
    "        h_ph = max(0.0, B0 * np.cos(th_M - th_H) + Hk_T * np.cos(th_M) ** 2 - Meff_T * np.sin(th_M) ** 2)",
    "        prod = h_th * h_ph",
    "        f_out[idx] = gamma_GHz_T * np.sqrt(prod)",
    "        eps_out[idx] = (0.5 * (h_th + h_ph) / np.sqrt(prod)) if (use_exact_ellipticity and prod > 1e-18) else (1.0 if use_exact_ellipticity else manual_ellipticity)",
    "    return f_out, eps_out",
    "",
    material.geometry === "oop"
      ? `H_T = np.linspace(${Math.max(0.02, meffT - material.Hk_T - 0.1).toFixed(3)}, ${Math.max(0.5, meffT - material.Hk_T + 0.5).toFixed(3)}, 200)`
      : "H_T = np.linspace(0.02, 0.40, 200)",
    "f_kittel_GHz, eps_H = eval_smit_beljers(H_T, theta_H_deg, Meff_T, Hk_T, gamma_GHz_T)",
    "df_gilbert_GHz = df0_GHz + 2.0 * alpha * eps_H * f_kittel_GHz",
    "dH_gilbert_mT = (df_gilbert_GHz / (gamma_GHz_T * eps_H)) * 1e3",
    'print(f"Meff = {Meff_T*1e3:.1f} mT, f_max = {f_kittel_GHz[-1]:.3f} GHz, dH_max = {dH_gilbert_mT[-1]:.2f} mT")',
  ].join("\n");
}

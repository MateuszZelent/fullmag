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
  DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE,
  type AnalysisContextStore,
  type AnalysisSource,
  type DerivedDataset,
  type DerivedDatasetRegistry,
  type FolderBatchOverlayBundlePayload,
  type FolderBatchOverlaySeries,
  type FolderBatchSweepMapPayload,
} from "@/kernel/analysis";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import {
  DEFAULT_GAMMA_GHZ_PER_T,
  DEFAULT_PERMALLOY_PARAMS,
  MU0,
  resolveGammaGHzPerT,
} from "@/shared/domain/analysis/magnonicsPhysics";
import {
  computeAntennaCouplingWeights,
  evalKittelCurveGHz,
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
  readonly H0_mT: number;
  readonly alpha: number;
  readonly df0GHz: number;
  readonly gamma: number;
  readonly geometry: "in_plane" | "oop";
  readonly ellipticity: number;
  readonly Aex: number;
  readonly d_nm: number;
  readonly showPssw: boolean;
}

export const DEFAULT_RESONANCE_MATERIAL: Readonly<ResonanceMaterialConfig> = Object.freeze({
  Ms: DEFAULT_PERMALLOY_PARAMS.Ms,
  Hk_T: 0.0,
  H0_mT: DEFAULT_PERMALLOY_PARAMS.H0_mT,
  alpha: DEFAULT_PERMALLOY_PARAMS.alpha,
  df0GHz: 0.04,
  gamma: DEFAULT_GAMMA_GHZ_PER_T,
  geometry: "in_plane",
  ellipticity: 1.15,
  Aex: DEFAULT_PERMALLOY_PARAMS.Aex,
  d_nm: DEFAULT_PERMALLOY_PARAMS.d_nm,
  showPssw: false,
});

export type FieldMapDisplayMode = "power" | "lockin_dpdh";

export interface FieldFrequencyMapData {
  readonly sweepParamName: string;
  readonly sweepParamUnit: string;
  readonly fieldsT: readonly number[];
  readonly paramAxisDisplay: readonly number[];
  readonly freqsGHz: readonly number[];
  /** Row-major `[nField, nFreq]` intensity matrix P(H, f). */
  readonly powerMatrix: Float64Array;
  /** Row-major `[nField, nFreq]` lock-in derivative dP/dH. */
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
  readonly antennaResult: AntennaCouplingResult;
  readonly peakFit: ResonancePeakFitResult;
  readonly activeFitChannel: "chi_imag" | "power_abs";
  readonly cursorWindowGHz: readonly [number, number];
  readonly overlaySeries: readonly FolderBatchOverlaySeries[];
  readonly fieldMap: FieldFrequencyMapData;
  readonly kittelFit: KittelFitResult | null;
  readonly kittelFitGFactor: number | null;
  readonly analyticKittelFieldsT: readonly number[];
  readonly analyticKittelFreqsGHz: readonly number[];
  readonly analyticKittelPsswGHz: readonly number[] | null;
  readonly gilbertPoints: readonly { readonly freqGHz: number; readonly fwhmGHz: number }[];
  readonly gilbertFit: GilbertLinewidthFitResult | null;
  readonly analyticGilbertFreqsGHz: readonly number[];
  readonly analyticGilbertFwhmGHz: readonly number[];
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
 */
export function computeLockInDerivative(
  powerMatrix: ArrayLike<number>,
  fieldsT: readonly number[],
  nFields: number,
  nFreqs: number,
): Float64Array {
  const out = new Float64Array(nFields * nFreqs);
  if (nFields < 2 || nFreqs < 1) return out;

  for (let r = 0; r < nFields; r++) {
    const rPrev = Math.max(0, r - 1);
    const rNext = Math.min(nFields - 1, r + 1);
    const dH = Math.max(1e-6, Math.abs((fieldsT[rNext] ?? 0) - (fieldsT[rPrev] ?? 0)));
    const offPrev = rPrev * nFreqs;
    const offNext = rNext * nFreqs;
    const offOut = r * nFreqs;
    for (let c = 0; c < nFreqs; c++) {
      out[offOut + c] = ((powerMatrix[offNext + c] ?? 0) - (powerMatrix[offPrev + c] ?? 0)) / dH;
    }
  }
  return out;
}

/**
 * Builds canonical analytic benchmark modes (uniform Kittel + radial/azimuthal/PSSW modes)
 * from known material parameters for Decision 2B pre-run visualization and antenna re-weighting.
 */
export function buildAnalyticResonanceModes(
  material: ResonanceMaterialConfig,
): AntennaCouplingModeInput[] {
  const H0_T = Math.max(0.005, material.H0_mT * 1e-3);
  const f0 =
    evalKittelCurveGHz([H0_T], {
      Ms: material.Ms,
      Hk_T: material.Hk_T,
      gamma: material.gamma,
      geometry: material.geometry,
    })[0] ?? 10.0;

  const fPssw1 =
    evalKittelCurveGHz([H0_T], {
      Ms: material.Ms,
      Hk_T: material.Hk_T,
      gamma: material.gamma,
      geometry: material.geometry,
      Aex: material.Aex,
      d_nm: material.d_nm,
      psswOrder: 1,
    })[0] ?? f0 + 3.2;

  const alphaEff = material.alpha * Math.max(1, material.ellipticity);
  const fwhm = (f: number) => Math.max(0.04, material.df0GHz + 2 * alphaEff * f);

  return [
    {
      id: "analytic-kittel-0",
      label: "Kittel (m=0, n=0)",
      frequencyGHz: f0,
      fwhmGHz: fwhm(f0),
      alphaEff,
      azimuthalIndex: 0,
      radialIndex: 0,
      wavevectorRadPerUm: 0.0,
      veffRatio: 0.92,
    },
    {
      id: "analytic-de-1",
      label: "Dipole-Exchange (m=1, n=0)",
      frequencyGHz: f0 + 0.85,
      fwhmGHz: fwhm(f0 + 0.85),
      alphaEff: alphaEff * 1.06,
      azimuthalIndex: 1,
      radialIndex: 0,
      wavevectorRadPerUm: 1.5,
      veffRatio: 0.56,
    },
    {
      id: "analytic-radial-1",
      label: "Radial (m=0, n=1)",
      frequencyGHz: f0 + 1.9,
      fwhmGHz: fwhm(f0 + 1.9),
      alphaEff: alphaEff * 1.12,
      azimuthalIndex: 0,
      radialIndex: 1,
      wavevectorRadPerUm: 2.8,
      veffRatio: 0.42,
    },
    {
      id: "analytic-pssw-1",
      label: "PSSW (n=1)",
      frequencyGHz: fPssw1,
      fwhmGHz: fwhm(fPssw1),
      alphaEff: alphaEff * 1.18,
      azimuthalIndex: 0,
      radialIndex: 2,
      wavevectorRadPerUm: 3.6,
      veffRatio: 0.35,
    },
  ];
}

function convertSweepAxisToTesla(
  values: readonly (number | string)[],
  unit: string,
): number[] {
  const normUnit = unit.trim().toLowerCase();
  const scale =
    normUnit === "mt"
      ? 1e-3
      : normUnit === "oe" || normUnit === "g"
        ? 1e-4
        : normUnit === "ka/m"
          ? MU0 * 1e3
          : 1;
  return values.map((v, idx) => {
    const num = typeof v === "number" ? v : Number(v);
    return Number.isFinite(num) ? num * scale : (idx + 1) * 0.02;
  });
}

function extractRidgeFromMatrix(
  fieldsT: readonly number[],
  freqsGHz: readonly number[],
  matrix: Float64Array,
  nFields: number,
  nFreqs: number,
): { ridgeFieldsT: number[]; ridgeFreqsGHz: number[]; ridgeFwhmGHz: number[] } {
  const ridgeFieldsT: number[] = [];
  const ridgeFreqsGHz: number[] = [];
  const ridgeFwhmGHz: number[] = [];
  for (let r = 0; r < nFields; r++) {
    const off = r * nFreqs;
    let maxVal = -1;
    let maxCol = -1;
    for (let c = 0; c < nFreqs; c++) {
      const v = matrix[off + c] ?? 0;
      if (Number.isFinite(v) && v > maxVal) {
        maxVal = v;
        maxCol = c;
      }
    }
    if (maxCol < 0 || maxVal <= 0) continue;
    const fPeak = freqsGHz[maxCol]!;
    // Estimate FWHM via half-maximum crossings
    const halfMax = 0.5 * maxVal;
    let leftF = freqsGHz[0]!;
    for (let c = maxCol; c >= 0; c--) {
      if ((matrix[off + c] ?? 0) <= halfMax) {
        leftF = freqsGHz[c]!;
        break;
      }
    }
    let rightF = freqsGHz[nFreqs - 1]!;
    for (let c = maxCol; c < nFreqs; c++) {
      if ((matrix[off + c] ?? 0) <= halfMax) {
        rightF = freqsGHz[c]!;
        break;
      }
    }
    const fwhm = Math.max(0.02, rightF - leftF);
    ridgeFieldsT.push(fieldsT[r]!);
    ridgeFreqsGHz.push(fPeak);
    ridgeFwhmGHz.push(fwhm);
  }
  return { ridgeFieldsT, ridgeFreqsGHz, ridgeFwhmGHz };
}

function buildAnalyticFieldMap(material: ResonanceMaterialConfig): FieldFrequencyMapData {
  const nFields = 28;
  const nFreqs = 64;
  const hMaxT = Math.max(0.35, material.H0_mT * 1e-3 * 1.8);
  const fieldsT: number[] = new Array(nFields);
  const paramAxisDisplay: number[] = new Array(nFields);
  for (let r = 0; r < nFields; r++) {
    const hT = 0.02 + (r / (nFields - 1)) * (hMaxT - 0.02);
    fieldsT[r] = hT;
    paramAxisDisplay[r] = hT * 1e3;
  }

  const kittelFreqs = evalKittelCurveGHz(fieldsT, {
    Ms: material.Ms,
    Hk_T: material.Hk_T,
    gamma: material.gamma,
    geometry: material.geometry,
  });
  const kExtrema = minMaxFinite(kittelFreqs);
  const fLo = Math.max(0.5, (kExtrema?.min ?? 2) - 2.0);
  const fHi = Math.max(fLo + 6.0, (kExtrema?.max ?? 20) + 3.0);

  const freqsGHz: number[] = new Array(nFreqs);
  for (let c = 0; c < nFreqs; c++) {
    freqsGHz[c] = fLo + (c / (nFreqs - 1)) * (fHi - fLo);
  }

  const powerMatrix = new Float64Array(nFields * nFreqs);
  const alphaEff = material.alpha * Math.max(1, material.ellipticity);
  for (let r = 0; r < nFields; r++) {
    const fr = kittelFreqs[r]!;
    const halfW = Math.max(0.08, 0.5 * (material.df0GHz + 2 * alphaEff * fr));
    const g2 = halfW * halfW;
    const off = r * nFreqs;
    for (let c = 0; c < nFreqs; c++) {
      const df = freqsGHz[c]! - fr;
      powerMatrix[off + c] = g2 / (df * df + g2);
    }
  }

  const lockInMatrix = computeLockInDerivative(powerMatrix, fieldsT, nFields, nFreqs);
  return {
    sweepParamName: "μ₀H₀",
    sweepParamUnit: "mT",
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
}

/**
 * Resolves complex susceptibility spectrum, Virtual Antenna re-weighting,
 * inline A/B cursor Lorentzian/Dyson peak fit, clickable 2D P(H_0, f) / dP/dH heatmap,
 * Kittel fit + Decision 2B ANALYTIC MODEL Kittel curve, and Gilbert alpha + TMS fit.
 */
export function resolveResonanceBundle(
  input: ResolveResonanceBundleInput,
): ResolvedResonanceBundle {
  const scopedDatasets = input.registry.listForModule(
    "analysis.resonance",
    input.activeSource?.id,
  );
  const availableDerivedDatasets =
    scopedDatasets.length > 0
      ? scopedDatasets
      : input.registry.listForModule("analysis.resonance");

  let activeDerivedDataset: DerivedDataset | null = null;
  if (input.activeDerivedDatasetId) {
    const direct = input.registry.get(input.activeDerivedDatasetId);
    if (direct && direct.compatibleModules.includes("analysis.resonance")) {
      activeDerivedDataset = direct;
    }
  }
  if (!activeDerivedDataset && availableDerivedDatasets.length > 0) {
    activeDerivedDataset = availableDerivedDatasets[availableDerivedDatasets.length - 1] ?? null;
  }

  // Locate sweep map (`folder_sweep_map` or `fmr_field_map`) & overlay bundle if registered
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

  // 1. Parse overlay series if available
  const overlayPayload = overlayDataset
    ? input.registry.getPayload<FolderBatchOverlayBundlePayload>(overlayDataset.payloadLeaseId)
    : undefined;
  const overlaySeries = overlayPayload?.series ?? [];

  // 2. Parse 2D Field-Frequency Map (`folder_sweep_map` or `fmr_field_map`)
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
      const unit = sp.sweepParamUnit ?? "mT";
      const fieldsT = convertSweepAxisToTesla(sp.paramValues, unit);
      const paramAxisDisplay = sp.paramValues.map((v, idx) => {
        const n = typeof v === "number" ? v : Number(v);
        return Number.isFinite(n) ? n : idx;
      });
      const freqsGHz = sp.frequenciesHz.map((f) => f * 1e-9);
      const powerMatrix = Float64Array.from(sp.values);
      const lockInMatrix = computeLockInDerivative(powerMatrix, fieldsT, nFields, nFreqs);
      const extracted = extractRidgeFromMatrix(fieldsT, freqsGHz, powerMatrix, nFields, nFreqs);
      fieldMap = {
        sweepParamName: sp.sweepParamName ?? "H₀",
        sweepParamUnit: unit,
        fieldsT,
        paramAxisDisplay,
        freqsGHz,
        powerMatrix,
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
  if (fmrSpectrumDataset) {
    const rawSpec = input.registry.getPayload(fmrSpectrumDataset.payloadLeaseId);
    const parsed = extractComplexSusceptibility(rawSpec);
    if (parsed.freqsHz.length > 0) {
      simulatedSpectrum = parsed;
    }
  } else if (overlaySeries.length > 0) {
    const first = overlaySeries[0]!;
    const parsed = extractComplexSusceptibility({
      freqsHz: first.frequenciesHz,
      chiReal: first.chiReal,
      chiImag: first.chiImag,
    });
    if (parsed.freqsHz.length > 0) {
      simulatedSpectrum = parsed;
    }
  } else if (activeDerivedDataset) {
    const raw = input.registry.getPayload<Partial<TrajectoryPostprocessResult>>(
      activeDerivedDataset.payloadLeaseId,
    );
    if (raw && Array.isArray(raw.frequencies_hz) && Array.isArray(raw.chi_real) && Array.isArray(raw.chi_imag)) {
      const parsed = extractComplexSusceptibility({
        freqsHz: raw.frequencies_hz,
        chiReal: raw.chi_real,
        chiImag: raw.chi_imag,
      });
      if (parsed.freqsHz.length > 0) {
        simulatedSpectrum = parsed;
      }
    }
  }

  // 4. Virtual Antenna / mu-BLS re-weighting
  const antennaModes: readonly AntennaCouplingModeInput[] =
    input.simulatedModes && input.simulatedModes.length > 0
      ? input.simulatedModes
      : buildAnalyticResonanceModes(input.material);

  const antennaResult = computeAntennaCouplingWeights(
    antennaModes,
    input.antennaPreset,
    {
      ...input.antennaConfig,
      fallbackAlpha: input.material.alpha,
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
    };
    isAnalyticSpectrum = !(input.simulatedModes && input.simulatedModes.length > 0);
    spectrumBadge = isAnalyticSpectrum ? "ANALYTIC MODEL" : "ANTENNA RE-WEIGHTED";
  }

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

  // 6. Kittel fit on simulated field map ridges + Decision 2B ANALYTIC MODEL Kittel curve
  const kittelFit =
    fieldMap.isSimulated && fieldMap.ridgeFieldsT.length >= 2
      ? fitKittelCurve(fieldMap.ridgeFieldsT, fieldMap.ridgeFreqsGHz, {
          Ms: input.material.Ms,
          Hk_T: input.material.Hk_T,
          gamma: input.material.gamma,
          geometry: input.material.geometry,
        })
      : null;
  const kittelFitGFactor = kittelFit ? landeGFactorFromGamma(kittelFit.gammaGHzPerT) : null;

  const analyticKittelFieldsT = fieldMap.fieldsT;
  const analyticKittelFreqsGHz = evalKittelCurveGHz(analyticKittelFieldsT, {
    Ms: input.material.Ms,
    Hk_T: input.material.Hk_T,
    gamma: input.material.gamma,
    geometry: input.material.geometry,
  });
  const analyticKittelPsswGHz = input.material.showPssw
    ? evalKittelCurveGHz(analyticKittelFieldsT, {
        Ms: input.material.Ms,
        Hk_T: input.material.Hk_T,
        gamma: input.material.gamma,
        geometry: input.material.geometry,
        Aex: input.material.Aex,
        d_nm: input.material.d_nm,
        psswOrder: 1,
      })
    : null;

  // 7. Gilbert linewidth Delta f(f) + TMS fit + Decision 2B ANALYTIC MODEL guide
  const gilbertPoints: { freqGHz: number; fwhmGHz: number }[] = [];
  if (fieldMap.isSimulated && fieldMap.ridgeFreqsGHz.length >= 2) {
    for (let i = 0; i < fieldMap.ridgeFreqsGHz.length; i++) {
      gilbertPoints.push({
        freqGHz: fieldMap.ridgeFreqsGHz[i]!,
        fwhmGHz: fieldMap.ridgeFwhmGHz[i]!,
      });
    }
  } else if (input.simulatedModes && input.simulatedModes.length >= 2) {
    for (const m of input.simulatedModes) {
      const fwhm =
        m.fwhmGHz ?? 2 * (m.alphaEff ?? input.material.alpha) * m.frequencyGHz;
      gilbertPoints.push({ freqGHz: m.frequencyGHz, fwhmGHz: fwhm });
    }
  }

  const gilbertFit =
    gilbertPoints.length >= 2
      ? fitGilbertLinewidth(
          gilbertPoints.map((p) => p.freqGHz),
          gilbertPoints.map((p) => p.fwhmGHz),
          { ellipticity: input.material.ellipticity },
        )
      : null;

  const analyticGilbertFreqsGHz = analyticKittelFreqsGHz;
  const analyticGilbertFwhmGHz = analyticGilbertFreqsGHz.map(
    (f) => input.material.df0GHz + 2 * input.material.alpha * input.material.ellipticity * f,
  );

  return {
    spectrum,
    isAnalyticSpectrum,
    spectrumBadge,
    antennaResult,
    peakFit,
    activeFitChannel: input.fitChannel,
    cursorWindowGHz,
    overlaySeries,
    fieldMap,
    kittelFit,
    kittelFitGFactor,
    analyticKittelFieldsT,
    analyticKittelFreqsGHz,
    analyticKittelPsswGHz,
    gilbertPoints,
    gilbertFit,
    analyticGilbertFreqsGHz,
    analyticGilbertFwhmGHz,
    analyticOverlayVisible: input.analyticOverlayEnabled,
    activeDerivedDataset,
    availableDerivedDatasets,
  };
}

/** Handles clicking a `(fieldT, freqGHz)` pixel in the Field-Frequency heatmap. */
export function handleFieldMapPointPick(
  fieldT: number,
  freqGHz: number,
  bundle: ResolvedResonanceBundle,
  store: AnalysisContextStore,
): void {
  store.patchFocus({
    fieldValueT: fieldT,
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
 * Generates an RGBA pixel buffer for the 2D Field-Frequency heatmap (`P(H_0, f)` or lock-in `dP/dH`)
 * using pure numeric LUT interpolation (0 raw hex/rgb literals, 0 WebGL).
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
        const val = matrix[r * height + freqIdx] ?? 0;
        const t = 0.5 + 0.5 * (val / absMax);
        const [cr, cg, cb] = sampleLut(RDBU_LUT, t);
        const out = (c * width + r) * 4;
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
        const val = matrix[r * height + freqIdx] ?? lo;
        const t = (val - lo) / span;
        const [cr, cg, cb] = sampleLut(INFERNO_LUT, t);
        const out = (c * width + r) * 4;
        rgba[out] = cr;
        rgba[out + 1] = cg;
        rgba[out + 2] = cb;
        rgba[out + 3] = 255;
      }
    }
  }

  return { width, height, rgba };
}

/** Generates a reproducible Python script for FMR Kittel & Gilbert spectroscopy analysis. */
export function generateResonancePythonSnippet(
  material: ResonanceMaterialConfig,
  antennaPreset: VirtualAntennaPreset,
  fitModel: ResonanceFitModel,
  fitSummary: ResonancePeakFitResult,
): string {
  return [
    "# Fullmag Analyze Studio — FMR Susceptibility, Kittel & Gilbert Fit",
    "import numpy as np",
    "",
    `Ms = ${material.Ms}  # A/m`,
    `Hk_T = ${material.Hk_T}  # T`,
    `H0_mT = ${material.H0_mT}  # mT`,
    `alpha = ${material.alpha}`,
    `df0_GHz = ${material.df0GHz}`,
    `gamma_GHz_T = ${material.gamma}`,
    `ellipticity = ${material.ellipticity}`,
    `antenna_preset = "${antennaPreset}"`,
    `fit_model = "${fitModel}"`,
    `fitted_fr_GHz = ${(fitSummary.fResHz * 1e-9).toFixed(4)}`,
    `fitted_fwhm_GHz = ${(fitSummary.fwhmHz * 1e-9).toFixed(4)}`,
    `fitted_Q = ${fitSummary.qFactor.toFixed(2)}`,
    "",
    "mu0 = 4e-7 * np.pi",
    "H_T = np.linspace(0.02, 0.40, 100)",
    "f_kittel_GHz = gamma_GHz_T * np.sqrt(np.maximum(0.0, (H_T + Hk_T) * (H_T + Hk_T + mu0 * Ms)))",
    "df_gilbert_GHz = df0_GHz + 2.0 * alpha * ellipticity * f_kittel_GHz",
    'print(f"Kittel f({H0_mT:.1f} mT) = {gamma_GHz_T * np.sqrt((H0_mT*1e-3 + Hk_T)*(H0_mT*1e-3 + Hk_T + mu0*Ms)):.3f} GHz")',
  ].join("\n");
}

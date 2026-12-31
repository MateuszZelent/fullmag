import type {
  AnalysisSource,
  DerivedDataset,
} from "@/kernel/analysis/analysisContextTypes";
import type { DerivedDatasetRegistry } from "@/kernel/analysis/derivedDatasetRegistry";
import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisInstanceStatus,
  type AnalysisPresentationSettings,
  type AnalysisTargetScope,
  type AnalysisViewNode,
  type AnalyticalReferenceBinding,
  type AnalyticalReferencePresentation,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import { modeChannelAxes } from "./fftModeChannels";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import {
  generateTrajectoryPythonScript,
  type TrajectoryBaseline,
  type TrajectoryComponent,
  type TrajectoryComputeDevice,
  type TrajectoryDetrend,
  type TrajectoryFemMode,
  type TrajectoryFftMethod,
  type TrajectoryModeSlice2D,
  type TrajectoryModeVolume3D,
  type TrajectoryPostprocessingClient,
  type TrajectoryWindow,
} from "./trajectoryPostprocessingApi";
import {
  createDefaultTargetScopeFromCatalog,
  extractWireIndexRoi,
  formatTargetScopeSummary,
  isFemNodalCatalog,
  toWireTargetScope,
  validateTargetScope,
  type TrajectoryInspectWithTarget,
  type TrajectoryPipelineSpecWithTarget,
  type TrajectoryPostprocessResultWithTarget,
} from "./targetScopeModel";

export type FftDisplayQuantity = "psd" | "amplitude" | "power";

export interface FftSpectrumDraftParams {
  readonly arrayName: string | null;
  readonly tStartS: number | null;
  readonly tEndS: number | null;
  readonly frameStart: number | null;
  readonly frameEnd: number | null;
  readonly baseline: TrajectoryBaseline;
  readonly referenceM0Path: string | null;
  readonly detrend: TrajectoryDetrend;
  readonly roiCropAbsorber: boolean;
  readonly absorberMarginCells: number | null;
  readonly window: TrajectoryWindow;
  readonly windowParam: number | null;
  readonly removeDcBin: boolean;
  readonly fMinHz: number | null;
  readonly fMaxHz: number | null;
  readonly zeroPadFactor: 1 | 2 | 4 | 8;
  readonly component: TrajectoryComponent;
  readonly fftMethod: TrajectoryFftMethod;
  readonly applyAlsBaseline: boolean;
  readonly alsLambda: number | null;
  readonly alsP: number | null;
  readonly computeDevice: TrajectoryComputeDevice;
  readonly vramBudgetMb: number | null;
  readonly persistToResults: boolean;
  readonly extractMode3d: boolean;
}

export const DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS: FftSpectrumDraftParams = Object.freeze({
  arrayName: null,
  tStartS: null,
  tEndS: null,
  frameStart: null,
  frameEnd: null,
  baseline: "initial",
  referenceM0Path: null,
  detrend: "none",
  roiCropAbsorber: false,
  absorberMarginCells: 6,
  window: "hann",
  windowParam: null,
  removeDcBin: false,
  fMinHz: null,
  fMaxHz: null,
  zeroPadFactor: 2,
  component: "mz",
  fftMethod: "coherent_mean",
  applyAlsBaseline: false,
  alsLambda: null,
  alsP: null,
  computeDevice: "auto",
  vramBudgetMb: null,
  persistToResults: false,
  extractMode3d: false,
});

export interface FftPeakItem {
  /** Carbon #2 stable identity anchored to the peak frequency bin (never array index or rounded GHz string). */
  readonly sampleId: string;
  readonly binIndex: number;
  readonly frequencyHz: number;
  readonly power: number;
  readonly amplitude: number | null;
  readonly fwhmHz: number | null;
  readonly qFactor: number | null;
}

export interface FftCachedSpatialMode {
  readonly sampleId: string;
  readonly frequencyHz: number;
  readonly resultRevision: number;
  readonly modeSlice2D?: TrajectoryModeSlice2D | null;
  readonly modeVolume3D?: TrajectoryModeVolume3D | null;
  readonly femMode?: TrajectoryFemMode | null;
  readonly extractedAtIso: string;
}

export interface FftSpectrumInvocationSnapshot {
  readonly sourceId: string | null;
  readonly sourcePath: string;
  readonly targetScope: AnalysisTargetScope;
  readonly draftParams: FftSpectrumDraftParams;
}

export interface FftSpectrumInstanceState {
  readonly instanceId: string;
  readonly label: string;
  readonly source: AnalysisSource | null;
  readonly sourcePath: string;
  readonly inspectMeta: TrajectoryInspectWithTarget | null;
  readonly inspectLoading: boolean;
  readonly inspectError: string | null;
  readonly targetScope: AnalysisTargetScope;
  readonly draftParams: FftSpectrumDraftParams;
  readonly committedSnapshot: FftSpectrumInvocationSnapshot | null;
  readonly activeAttemptId: string | null;
  readonly status: AnalysisInstanceStatus;
  readonly staleReason: string | null;
  readonly lastError: string | null;
  readonly result: TrajectoryPostprocessResultWithTarget | null;
  readonly resultRevision: number;
  readonly derivedDatasetId: string | null;
  readonly peaks: readonly FftPeakItem[];
  readonly selectedPeakSampleId: string | null;
  readonly cachedModesBySampleId: Readonly<Record<string, FftCachedSpatialMode>>;
  readonly extractingPeakSampleId: string | null;
  readonly modeExtractionError: string | null;
  readonly views: readonly AnalysisViewNode[];
  readonly activeViewId: string;
  readonly analyticalRefs: readonly AnalyticalReferenceBinding[];
  readonly presentation: AnalysisPresentationSettings & {
    readonly displayQuantity: FftDisplayQuantity;
  };
}

export function buildFftPeakSampleId(frequencyHz: number, binIndex: number): string {
  const microHz = Math.round(frequencyHz * 1e-3);
  return `fft-peak:b${binIndex}:khz${microHz}`;
}

export function extractStableFftPeaks(
  result: TrajectoryPostprocessResultWithTarget | null,
): readonly FftPeakItem[] {
  if (!result || !result.peaks?.length) return [];
  const freqs = result.frequencies_hz ?? [];
  const amps = result.amplitude_spectrum;

  const findNearestBin = (targetHz: number): number => {
    if (freqs.length === 0) return 0;
    let bestIdx = 0;
    let bestDist = Number.POSITIVE_INFINITY;
    for (let i = 0; i < freqs.length; i += 1) {
      const dist = Math.abs(freqs[i]! - targetHz);
      if (dist < bestDist) {
        bestDist = dist;
        bestIdx = i;
      }
    }
    return bestIdx;
  };

  return result.peaks.map((peak, idx) => {
    const binIndex = freqs.length > 0 ? findNearestBin(peak.frequency_hz) : idx;
    const amplitude =
      amps && binIndex < amps.length && Number.isFinite(amps[binIndex]!)
        ? amps[binIndex]!
        : null;
    return {
      sampleId: buildFftPeakSampleId(peak.frequency_hz, binIndex),
      binIndex,
      frequencyHz: peak.frequency_hz,
      power: peak.power,
      amplitude,
      fwhmHz: peak.fwhm_hz ?? null,
      qFactor: peak.q_factor ?? null,
    };
  });
}

export interface FftDisplaySeries {
  readonly frequenciesGHz: readonly number[];
  readonly values: readonly number[];
  readonly yLabel: string;
  readonly yUnit: string;
  readonly minVal: number;
  readonly maxVal: number;
  readonly isUncalibrated: boolean;
}

export function computeFftDisplaySeries(
  result: TrajectoryPostprocessResultWithTarget | null,
  displayQuantity: FftDisplayQuantity,
  yScale: "linear" | "log",
): FftDisplaySeries {
  if (!result || !result.frequencies_hz?.length) {
    return {
      frequenciesGHz: [],
      values: [],
      yLabel: "PSD",
      yUnit: "1/Hz",
      minVal: 0,
      maxVal: 1,
      isUncalibrated: true,
    };
  }

  let rawValues: readonly number[];
  let yLabel: string;
  let yUnit: string;

  if (displayQuantity === "amplitude" && result.amplitude_spectrum?.length) {
    rawValues = result.amplitude_spectrum;
    yLabel = "Coherent amplitude |m̃(f)|";
    yUnit = "dimensionless";
  } else if (displayQuantity === "power" && result.power_spectrum?.length) {
    rawValues = result.power_spectrum;
    yLabel = "Mean-square power";
    yUnit = "m² (dimensionless)";
  } else {
    rawValues = result.psd;
    yLabel = "Power spectral density (PSD)";
    yUnit = result.psd_unit || "1/Hz";
  }

  const n = Math.min(result.frequencies_hz.length, rawValues.length);
  const frequenciesGHz = new Array<number>(n);
  const values = new Array<number>(n);
  const floorVal = 1e-30;

  for (let i = 0; i < n; i += 1) {
    frequenciesGHz[i] = result.frequencies_hz[i]! / 1e9;
    const raw = rawValues[i]!;
    const safe = Number.isFinite(raw) ? raw : 0;
    values[i] = yScale === "log" ? Math.max(floorVal, safe) : safe;
  }

  const extrema = minMaxFinite(values) ?? { min: 0, max: 1 };
  return {
    frequenciesGHz,
    values,
    yLabel,
    yUnit,
    minVal: extrema.min,
    maxVal: extrema.max > extrema.min ? extrema.max : extrema.min + 1e-12,
    isUncalibrated:
      !result.spectrum_quantity ||
      result.spectrum_quantity === "magnetization_fft_uncalibrated",
  };
}

export function buildFftSpectrumPipelineSpec(params: {
  readonly sourcePath: string;
  readonly draftParams: FftSpectrumDraftParams;
  readonly targetScope: AnalysisTargetScope;
  readonly inspectMeta?: TrajectoryInspectWithTarget | null;
  readonly focusFrequencyHz?: number | null;
}): TrajectoryPipelineSpecWithTarget {
  const catalog = params.inspectMeta?.target_catalog ?? null;
  const axisOrder = params.inspectMeta?.axis_order ?? null;
  const femNodal = isFemNodalCatalog(catalog, axisOrder);
  const indexRoi = extractWireIndexRoi(params.targetScope, catalog, axisOrder);

  return {
    path: params.sourcePath,
    array_name: params.draftParams.arrayName ?? params.inspectMeta?.selected_array ?? null,
    t_start_s: params.draftParams.tStartS,
    t_end_s: params.draftParams.tEndS,
    frame_start: params.draftParams.frameStart,
    frame_end: params.draftParams.frameEnd,
    baseline: params.draftParams.baseline,
    reference_m0_path: params.draftParams.referenceM0Path,
    detrend: params.draftParams.detrend,
    roi_crop_absorber: femNodal ? false : params.draftParams.roiCropAbsorber,
    absorber_margin_cells: params.draftParams.absorberMarginCells,
    roi_box: indexRoi.roi_box,
    z_range: indexRoi.z_range,
    strides: null,
    downsample_shape: null,
    window: params.draftParams.window,
    window_param: params.draftParams.windowParam,
    remove_dc_bin: params.draftParams.removeDcBin,
    f_min_hz: params.draftParams.fMinHz,
    f_max_hz: params.draftParams.fMaxHz,
    zero_pad_factor: params.draftParams.zeroPadFactor,
    component: params.draftParams.component,
    fft_method: params.draftParams.fftMethod,
    operation: "temporal_fft",
    axis_angle_deg: null,
    focus_frequency_hz: params.focusFrequencyHz ?? null,
    focus_frequencies_hz: [],
    extract_mode_3d:
      params.focusFrequencyHz != null ? params.draftParams.extractMode3d : false,
    apply_als_baseline: params.draftParams.applyAlsBaseline,
    als_lambda: params.draftParams.alsLambda,
    als_p: params.draftParams.alsP,
    compute_device: params.draftParams.computeDevice,
    vram_budget_mb: params.draftParams.vramBudgetMb,
    persist_to_results: params.draftParams.persistToResults,
    target_scope: toWireTargetScope(params.targetScope, catalog),
  };
}

export function buildFftSpectrumPythonScript(
  state: FftSpectrumInstanceState,
): string {
  const markerLines: string[] = [];
  for (const ref of state.analyticalRefs) {
    if (!ref.presentation.visible || ref.quantityKind !== "f0_scalar") continue;
    const evalData = ref.pinnedSnapshot?.evaluatedData as
      | { readonly value_si?: number }
      | undefined;
    const modelId =
      ref.pinnedSnapshot?.provenance.modelId ??
      ref.copiedConfig?.modelId ??
      ref.targetModelInstanceId ??
      "analytical_model";
    const f0Text =
      evalData && typeof evalData.value_si === "number" && Number.isFinite(evalData.value_si)
        ? ` · f0 = ${(evalData.value_si / 1e9).toFixed(4)} GHz`
        : "";
    markerLines.push(
      `# Analytical reference: ${ref.label} [${ref.bindingMode}] (${modelId})${f0Text}`,
    );
  }

  if (state.result?.python_script && state.result.python_script.trim().length > 0) {
    return markerLines.length > 0
      ? [state.result.python_script, "", ...markerLines].join("\n")
      : state.result.python_script;
  }
  const spec = buildFftSpectrumPipelineSpec({
    sourcePath: state.sourcePath,
    draftParams: state.draftParams,
    targetScope: state.targetScope,
    inspectMeta: state.inspectMeta,
  });
  const baseScript = generateTrajectoryPythonScript(spec);
  const targetJson = JSON.stringify(spec.target_scope ?? null);
  return [
    `# Instance: ${state.label} (${state.instanceId})`,
    `# Target scope: ${formatTargetScopeSummary(state.targetScope, state.inspectMeta?.target_catalog)}`,
    `TARGET_SCOPE = ${targetJson.replace(/\bnull\b/g, "None").replace(/\btrue\b/g, "True").replace(/\bfalse\b/g, "False")}`,
    baseScript,
    ...(markerLines.length > 0 ? ["", ...markerLines] : []),
  ].join("\n");
}

export function resolveSourcePathForFft(
  source: AnalysisSource | null | undefined,
  draftParams?: Readonly<Record<string, unknown>> | null,
  inspectedTrajectoryPath?: string | null,
): string {
  const paramPath =
    typeof draftParams?.sourcePath === "string" && draftParams.sourcePath.trim()
      ? draftParams.sourcePath.trim()
      : typeof draftParams?.path === "string" && draftParams.path.trim()
        ? draftParams.path.trim()
        : "";
  if (paramPath) return paramPath;
  if (typeof inspectedTrajectoryPath === "string" && inspectedTrajectoryPath.trim()) {
    return inspectedTrajectoryPath.trim();
  }
  if (!source) return "";
  if (source.kind === "standalone-file") return source.path;
  if (source.kind === "folder-batch") {
    return source.memberPaths[0] ?? source.rootPath;
  }
  if (source.kind === "saved-run") return source.folderPath ?? "";
  return "";
}

export function normalizeFftDraftParams(
  raw: Readonly<Record<string, unknown>> | null | undefined,
): FftSpectrumDraftParams {
  if (!raw) return { ...DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS };
  const padRaw = raw.zeroPadFactor;
  const zeroPadFactor: 1 | 2 | 4 | 8 =
    padRaw === 1 || padRaw === 2 || padRaw === 4 || padRaw === 8
      ? padRaw
      : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.zeroPadFactor;
  const baselineRaw = raw.baseline ?? raw.baselineMode;
  const windowRaw = raw.window ?? raw.windowFunction;
  return {
    arrayName: typeof raw.arrayName === "string" ? raw.arrayName : null,
    tStartS: typeof raw.tStartS === "number" && Number.isFinite(raw.tStartS) ? raw.tStartS : null,
    tEndS: typeof raw.tEndS === "number" && Number.isFinite(raw.tEndS) ? raw.tEndS : null,
    frameStart: typeof raw.frameStart === "number" && Number.isFinite(raw.frameStart) ? raw.frameStart : null,
    frameEnd: typeof raw.frameEnd === "number" && Number.isFinite(raw.frameEnd) ? raw.frameEnd : null,
    baseline:
      baselineRaw === "initial" ||
      baselineRaw === "mean" ||
      baselineRaw === "raw" ||
      baselineRaw === "initial_and_mean" ||
      baselineRaw === "reference_m0"
        ? baselineRaw
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.baseline,
    referenceM0Path: typeof raw.referenceM0Path === "string" ? raw.referenceM0Path : null,
    detrend:
      raw.detrend === "none" || raw.detrend === "mean" || raw.detrend === "linear"
        ? raw.detrend
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.detrend,
    roiCropAbsorber:
      typeof raw.roiCropAbsorber === "boolean"
        ? raw.roiCropAbsorber
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.roiCropAbsorber,
    absorberMarginCells:
      typeof raw.absorberMarginCells === "number" && Number.isFinite(raw.absorberMarginCells)
        ? raw.absorberMarginCells
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.absorberMarginCells,
    window:
      windowRaw === "hann" ||
      windowRaw === "hamming" ||
      windowRaw === "blackman_harris" ||
      windowRaw === "kaiser" ||
      windowRaw === "tukey" ||
      windowRaw === "flattop" ||
      windowRaw === "rect"
        ? windowRaw
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.window,
    windowParam:
      typeof raw.windowParam === "number" && Number.isFinite(raw.windowParam)
        ? raw.windowParam
        : null,
    removeDcBin:
      typeof raw.removeDcBin === "boolean"
        ? raw.removeDcBin
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.removeDcBin,
    fMinHz: typeof raw.fMinHz === "number" && Number.isFinite(raw.fMinHz) ? raw.fMinHz : null,
    fMaxHz: typeof raw.fMaxHz === "number" && Number.isFinite(raw.fMaxHz) ? raw.fMaxHz : null,
    zeroPadFactor,
    component:
      raw.component === "mx" ||
      raw.component === "my" ||
      raw.component === "mz" ||
      raw.component === "transverse" ||
      raw.component === "all" ||
      raw.component === "mx_my" ||
      raw.component === "mx_mz" ||
      raw.component === "my_mz"
        ? raw.component
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.component,
    fftMethod:
      raw.fftMethod === "coherent_mean" || raw.fftMethod === "incoherent_power"
        ? raw.fftMethod
        : raw.methodId === "temporal_fft_incoherent"
          ? "incoherent_power"
          : raw.methodId === "temporal_fft_coherent"
            ? "coherent_mean"
            : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.fftMethod,
    applyAlsBaseline:
      typeof raw.applyAlsBaseline === "boolean"
        ? raw.applyAlsBaseline
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.applyAlsBaseline,
    alsLambda:
      typeof raw.alsLambda === "number" && Number.isFinite(raw.alsLambda) ? raw.alsLambda : null,
    alsP: typeof raw.alsP === "number" && Number.isFinite(raw.alsP) ? raw.alsP : null,
    computeDevice:
      raw.computeDevice === "auto" || raw.computeDevice === "gpu" || raw.computeDevice === "cpu"
        ? raw.computeDevice
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.computeDevice,
    vramBudgetMb:
      typeof raw.vramBudgetMb === "number" && Number.isFinite(raw.vramBudgetMb)
        ? raw.vramBudgetMb
        : null,
    persistToResults:
      typeof raw.persistToResults === "boolean"
        ? raw.persistToResults
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.persistToResults,
    extractMode3d:
      typeof raw.extractMode3d === "boolean"
        ? raw.extractMode3d
        : DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.extractMode3d,
  };
}

export function buildFftSpatialModeView(
  mode: FftCachedSpatialMode,
  datasetId: string | null,
): AnalysisViewNode {
  return {
    viewId: `mode:${mode.sampleId}`,
    kind: "spatial-mode",
    label: `Mode · ${Number((mode.frequencyHz / 1e9).toPrecision(6))} GHz`,
    outputKey: "spatial_mode",
    requiresCompute: false,
    datasetId,
    outputRevision: String(mode.resultRevision),
    sampleId: mode.sampleId,
    frequencyHz: mode.frequencyHz,
  };
}

function sameFftCoordinate(a: number, b: number): boolean {
  return Number.isFinite(a) && Number.isFinite(b) &&
    Math.abs(a - b) <= 8 * Number.EPSILON * Math.max(Math.abs(a), Math.abs(b));
}

/** A successful FFT response need not contain a spatial field. Never cache an empty response. */
export function hasFftSpatialField(mode: FftCachedSpatialMode): boolean {
  const { modeSlice2D: slice, modeVolume3D: volume, femMode: fem, frequencyHz } = mode;
  if (!Number.isFinite(frequencyHz) || frequencyHz < 0) return false;
  if (fem) {
    const { field, topology } = fem;
    const pointsMatch = field.nodeIndices?.length
      ? field.nodeIndices.length === field.pointCount && field.pointCount <= topology.nodeCount
      : field.pointCount === topology.nodeCount;
    return pointsMatch && field.pointCount > 0 && field.dtype === "complex128" && field.componentCount === 3 &&
      field.values.length === 6 * field.pointCount && field.values.every(Number.isFinite);
  }
  try {
    if (slice?.component) modeChannelAxes([slice.component], slice.m0_dir);
    if (volume) modeChannelAxes(volume.components, volume.m0_dir);
  } catch {
    return false;
  }
  const dimension = (n: number) => Number.isSafeInteger(n) && n > 0;
  if (slice) {
    const count = slice.nx * slice.ny;
    if (!dimension(slice.nx) || !dimension(slice.ny) || !sameFftCoordinate(slice.focus_frequency_hz, frequencyHz) ||
        slice.amplitude?.length !== count || slice.phase?.length !== count ||
        !slice.amplitude.every(Number.isFinite) || !slice.phase.every(Number.isFinite)) return false;
  }
  if (volume) {
    if (!Array.isArray(volume.components) || volume.cell_size_m?.length !== 3 ||
        !volume.cell_size_m.every((v) => Number.isFinite(v) && v > 0)) return false;
    const count = volume.nx * volume.ny * volume.nz * volume.components.length;
    if (![volume.nx, volume.ny, volume.nz, volume.components.length].every(dimension) ||
        !sameFftCoordinate(volume.focus_frequency_hz, frequencyHz) || volume.re?.length !== count || volume.im?.length !== count ||
        !volume.re.every(Number.isFinite) || !volume.im.every(Number.isFinite)) return false;
  }
  return Boolean(slice || volume);
}

export async function extractFftSpatialField(
  client: TrajectoryPostprocessingClient,
  spec: TrajectoryPipelineSpecWithTarget,
  peak: Pick<FftPeakItem, "sampleId" | "frequencyHz">,
  resultRevision: number,
  isFemNodal: boolean,
  signal?: AbortSignal,
  nowIso = () => new Date().toISOString(),
): Promise<FftCachedSpatialMode> {
  const request = { signal };
  const common = { sampleId: peak.sampleId, frequencyHz: peak.frequencyHz, resultRevision };
  let mode: FftCachedSpatialMode;
  if (isFemNodal) {
    if (!client.fetchFemTrajectoryMode) throw new Error("FEM mode extraction requires the nodal mode endpoint.");
    const femMode = await client.fetchFemTrajectoryMode(spec, request);
    mode = { ...common, femMode, extractedAtIso: nowIso() };
  } else {
    const response = await client.runTrajectoryPipeline(spec, request);
    if (response.synthetic_fallback) throw new Error("Synthetic previews cannot be used as spatial FFT modes.");
    const volume = response.mode_volumes_3d?.[0];
    if (spec.extract_mode_3d && (!volume || volume.nz < 2)) {
      throw new Error("No 3D volume was returned for this frequency. Check the selected Z range.");
    }
    // An older API can ignore an unknown request field and return the unfiltered mode.
    const expected = spec.mode_wavevector_rad_per_m;
    const matches = (k?: number[] | null) => expected == null ? k == null :
      k?.length === expected.length && k.every((v, i) => sameFftCoordinate(v, expected[i]));
    if (!matches(response.mode_slice_2d?.mode_wavevector_rad_per_m) ||
        (spec.extract_mode_3d && !matches(volume?.mode_wavevector_rad_per_m)) ||
        (expected && response.operation !== "temporal_fft")) {
      throw new Error("The returned field does not match the selected wavevector.");
    }
    mode = {
      ...common,
      modeSlice2D: response.mode_slice_2d,
      modeVolume3D: spec.extract_mode_3d ? volume : undefined,
      extractedAtIso: nowIso(),
    };
  }
  if (!hasFftSpatialField(mode)) {
    throw new Error("No usable spatial field was returned for the selected FFT frequency.");
  }
  return mode;
}

export function buildDefaultFftViews(
  resultRevision: number,
  derivedDatasetId: string | null,
  cachedModesBySampleId: Readonly<Record<string, FftCachedSpatialMode>>,
): readonly AnalysisViewNode[] {
  const rev = String(resultRevision);
  const base: AnalysisViewNode[] = [
    {
      viewId: "spectrum",
      kind: "spectrum",
      label: "Spectrum",
      outputKey: "spectrum",
      requiresCompute: resultRevision === 0,
      datasetId: derivedDatasetId,
      outputRevision: resultRevision > 0 ? rev : null,
    },
    {
      viewId: "peaks",
      kind: "peaks",
      label: "Peaks",
      outputKey: "peaks",
      requiresCompute: resultRevision === 0,
      datasetId: derivedDatasetId,
      outputRevision: resultRevision > 0 ? rev : null,
    },
  ];
  for (const cached of Object.values(cachedModesBySampleId)) {
    if (cached.resultRevision !== resultRevision) continue;
    if (hasFftSpatialField(cached)) base.push(buildFftSpatialModeView(cached, derivedDatasetId));
  }
  return base;
}

export function createInitialFftSpectrumInstance(params: {
  readonly instanceId: string;
  readonly label?: string;
  readonly source?: AnalysisSource | null;
  readonly sourcePath?: string;
  readonly targetScope?: AnalysisTargetScope;
  readonly draftParams?: Partial<FftSpectrumDraftParams>;
}): FftSpectrumInstanceState {
  const inferredPath =
    params.sourcePath ??
    (params.source?.kind === "standalone-file"
      ? params.source.path
      : params.source?.kind === "folder-batch"
        ? (params.source.memberPaths[0] ?? "")
        : "");
  return {
    instanceId: params.instanceId,
    label: params.label ?? "FFT Spectrum",
    source: params.source ?? null,
    sourcePath: inferredPath,
    inspectMeta: null,
    inspectLoading: false,
    inspectError: null,
    targetScope: params.targetScope ?? ENTIRE_DOMAIN_TARGET_SCOPE,
    draftParams: {
      ...DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS,
      ...params.draftParams,
    },
    committedSnapshot: null,
    activeAttemptId: null,
    status: "draft",
    staleReason: null,
    lastError: null,
    result: null,
    resultRevision: 0,
    derivedDatasetId: null,
    peaks: [],
    selectedPeakSampleId: null,
    cachedModesBySampleId: {},
    extractingPeakSampleId: null,
    modeExtractionError: null,
    views: buildDefaultFftViews(0, null, {}),
    activeViewId: "spectrum",
    analyticalRefs: [],
    presentation: {
      yScale: "log",
      displayQuantity: "psd",
    },
  };
}

// ============================================================================
// MULTI-INSTANCE ISOLATED FFT SPECTRUM CONTROLLER (STAGE 1D)
// ============================================================================

export interface FftSpectrumControllerDeps {
  readonly client: TrajectoryPostprocessingClient;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  readonly nowIso?: () => string;
}

type ControllerListener = () => void;

/**
 * Per-`instanceId` isolated controller for `FFT Spectrum` (Stage 1D):
 * - 2 independent FFT instances maintain completely separate drafts, targets,
 *   attempts, results, peaks, and extracted spatial modes.
 * - Switching `Spectrum`/`Peaks` views or clicking peaks executes ZERO computes.
 * - Extracting a spatial mode for a peak without cached mode executes exactly 1
 *   extraction call scoped to that peak & instance's committed `target_scope`.
 * - Cancelling, changing source, or receiving a late response NEVER overwrites
 *   another instance or a newer attempt.
 */
export class FftSpectrumController {
  private readonly instances = new Map<string, FftSpectrumInstanceState>();
  private readonly activeAbortByInstance = new Map<string, AbortController>();
  private readonly modeAbortByInstance = new Map<string, AbortController>();
  private readonly inspectAbortByInstance = new Map<string, AbortController>();
  private readonly listeners = new Set<ControllerListener>();
  private readonly deps: FftSpectrumControllerDeps;
  private attemptSeq = 0;

  constructor(deps: FftSpectrumControllerDeps) {
    this.deps = deps;
  }

  subscribe(listener: ControllerListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private emit(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  private nowIso(): string {
    return this.deps.nowIso ? this.deps.nowIso() : new Date().toISOString();
  }

  getInstance(instanceId: string): FftSpectrumInstanceState | undefined {
    return this.instances.get(instanceId);
  }

  listInstances(): readonly FftSpectrumInstanceState[] {
    return Array.from(this.instances.values());
  }

  ensureInstance(params: {
    readonly instanceId: string;
    readonly label?: string;
    readonly source?: AnalysisSource | null;
    readonly sourcePath?: string;
    readonly targetScope?: AnalysisTargetScope;
    readonly draftParams?: Partial<FftSpectrumDraftParams>;
  }): FftSpectrumInstanceState {
    const existing = this.instances.get(params.instanceId);
    if (existing) return existing;
    const created = createInitialFftSpectrumInstance(params);
    this.instances.set(params.instanceId, created);
    this.emit();
    return created;
  }

  duplicateInstance(
    sourceInstanceId: string,
    newInstanceId: string,
    newLabel?: string,
  ): FftSpectrumInstanceState | null {
    const original = this.instances.get(sourceInstanceId);
    if (!original) return null;
    const duplicated: FftSpectrumInstanceState = {
      ...original,
      instanceId: newInstanceId,
      label: newLabel ?? `${original.label} (Copy)`,
      targetScope: JSON.parse(JSON.stringify(original.targetScope)) as AnalysisTargetScope,
      draftParams: { ...original.draftParams },
      committedSnapshot: null,
      activeAttemptId: null,
      status: "draft",
      staleReason: null,
      lastError: null,
      result: null,
      resultRevision: 0,
      derivedDatasetId: null,
      peaks: [],
      selectedPeakSampleId: null,
      cachedModesBySampleId: {},
      extractingPeakSampleId: null,
      modeExtractionError: null,
      views: buildDefaultFftViews(0, null, {}),
      activeViewId: "spectrum",
      analyticalRefs: original.analyticalRefs.map((ref) => ({
        ...ref,
        presentation: { ...ref.presentation },
      })),
      presentation: { ...original.presentation },
    };
    this.instances.set(newInstanceId, duplicated);
    this.emit();
    return duplicated;
  }

  removeInstance(instanceId: string): void {
    this.abortInstanceOperations(instanceId, "Instance removed");
    this.instances.delete(instanceId);
    this.emit();
  }

  private abortInstanceOperations(instanceId: string, reason: string): void {
    for (const map of [
      this.activeAbortByInstance,
      this.modeAbortByInstance,
      this.inspectAbortByInstance,
    ]) {
      const ctrl = map.get(instanceId);
      if (ctrl && !ctrl.signal.aborted) {
        ctrl.abort(reason);
      }
      map.delete(instanceId);
    }
  }

  private updateInstance(
    instanceId: string,
    updater: (prev: FftSpectrumInstanceState) => FftSpectrumInstanceState,
  ): FftSpectrumInstanceState | null {
    const prev = this.instances.get(instanceId);
    if (!prev) return null;
    const next = updater(prev);
    if (next === prev) return prev;
    this.instances.set(instanceId, next);
    this.emit();
    return next;
  }

  /**
   * Read-only metadata inspection (ZERO compute calls!). Populates `target_catalog`
   * and `simulation_provenance` for this instance only.
   */
  async inspectSource(
    instanceId: string,
    path?: string,
    arrayName?: string | null,
  ): Promise<TrajectoryInspectWithTarget | null> {
    const current = this.instances.get(instanceId);
    if (!current) return null;
    const resolvedPath = (path ?? current.sourcePath).trim();
    if (!resolvedPath) return null;

    const prevAbort = this.inspectAbortByInstance.get(instanceId);
    if (prevAbort && !prevAbort.signal.aborted) {
      prevAbort.abort("Superseded inspect");
    }
    const abortCtrl = new AbortController();
    this.inspectAbortByInstance.set(instanceId, abortCtrl);

    this.updateInstance(instanceId, (prev) => ({
      ...prev,
      sourcePath: resolvedPath,
      inspectLoading: true,
      inspectError: null,
    }));

    try {
      const inspected = (await this.deps.client.inspectTrajectory(
        { path: resolvedPath, array_name: arrayName ?? current.draftParams.arrayName },
        { signal: abortCtrl.signal },
      )) as TrajectoryInspectWithTarget;

      // Ignore late inspect if superseded or source path changed.
      const latest = this.instances.get(instanceId);
      if (
        !latest ||
        this.inspectAbortByInstance.get(instanceId) !== abortCtrl ||
        latest.sourcePath !== resolvedPath
      ) {
        return null;
      }

      const defaultScope =
        latest.result === null &&
        latest.targetScope.kind === "entire_domain" &&
        inspected.target_catalog
          ? createDefaultTargetScopeFromCatalog(inspected.target_catalog)
          : latest.targetScope;

      this.updateInstance(instanceId, (prev) => ({
        ...prev,
        inspectMeta: inspected,
        inspectLoading: false,
        inspectError: null,
        targetScope: defaultScope,
      }));
      return inspected;
    } catch (error) {
      if (abortCtrl.signal.aborted) return null;
      const msg = error instanceof Error ? error.message : String(error);
      this.updateInstance(instanceId, (prev) => ({
        ...prev,
        inspectLoading: false,
        inspectError: msg,
      }));
      return null;
    }
  }

  changeSource(
    instanceId: string,
    nextSource: AnalysisSource | null,
    nextSourcePath?: string,
  ): void {
    this.abortInstanceOperations(instanceId, "Source changed");
    const resolvedPath =
      nextSourcePath ??
      (nextSource?.kind === "standalone-file"
        ? nextSource.path
        : nextSource?.kind === "folder-batch"
          ? (nextSource.memberPaths[0] ?? "")
          : "");
    this.updateInstance(instanceId, (prev) => ({
      ...prev,
      source: nextSource,
      sourcePath: resolvedPath,
      inspectMeta: null,
      inspectLoading: false,
      inspectError: null,
      activeAttemptId: null,
      extractingPeakSampleId: null,
      modeExtractionError: null,
      status: prev.result ? "stale" : "draft",
      staleReason: prev.result ? "Input source changed since last Compute." : null,
      lastError: null,
    }));
  }

  patchDraftParams(
    instanceId: string,
    patch: Partial<FftSpectrumDraftParams>,
  ): void {
    this.updateInstance(instanceId, (prev) => {
      const nextParams: FftSpectrumDraftParams = {
        ...prev.draftParams,
        ...patch,
      };
      const nextStatus: AnalysisInstanceStatus =
        prev.status === "running"
          ? "running"
          : prev.result
            ? "stale"
            : "draft";
      return {
        ...prev,
        draftParams: nextParams,
        status: nextStatus,
        staleReason:
          nextStatus === "stale"
            ? "FFT parameters changed since last Compute."
            : prev.staleReason,
      };
    });
  }

  setTargetScope(instanceId: string, targetScope: AnalysisTargetScope): void {
    this.updateInstance(instanceId, (prev) => {
      const nextStatus: AnalysisInstanceStatus =
        prev.status === "running"
          ? "running"
          : prev.result
            ? "stale"
            : "draft";
      return {
        ...prev,
        targetScope,
        status: nextStatus,
        staleReason:
          nextStatus === "stale"
            ? "Target scope changed since last Compute."
            : prev.staleReason,
      };
    });
  }

  /**
   * Pure view switching (`Spectrum` / `Peaks` / `Mode · …`).
   * GUARANTEED 0 compute calls!
   */
  selectView(instanceId: string, viewId: string): void {
    this.updateInstance(instanceId, (prev) =>
      prev.activeViewId === viewId ? prev : { ...prev, activeViewId: viewId },
    );
  }

  /**
   * Pure peak selection. GUARANTEED 0 compute calls!
   * Does NOT trigger spatial mode extraction; UI shows `＋ Extract Spatial Mode (Compute)`
   * if `cachedModesBySampleId[sampleId]` is missing for the current revision.
   */
  selectPeak(instanceId: string, peakSampleId: string | null): void {
    this.updateInstance(instanceId, (prev) =>
      prev.selectedPeakSampleId === peakSampleId
        ? prev
        : {
            ...prev,
            selectedPeakSampleId: peakSampleId,
            modeExtractionError: null,
          },
    );
  }

  /**
   * Presentation-only update (linear/log scale, PSD/Amplitude/Power display, colors).
   * NEVER marks the instance `stale` and NEVER invokes compute!
   */
  updatePresentation(
    instanceId: string,
    patch: Partial<FftSpectrumInstanceState["presentation"]>,
  ): void {
    this.updateInstance(instanceId, (prev) => ({
      ...prev,
      presentation: {
        ...prev.presentation,
        ...patch,
      },
    }));
  }

  setAnalyticalRefs(
    instanceId: string,
    refs: readonly AnalyticalReferenceBinding[],
  ): void {
    this.updateInstance(instanceId, (prev) => ({
      ...prev,
      analyticalRefs: [...refs],
    }));
  }

  updateReferencePresentation(
    instanceId: string,
    referenceId: string,
    patch: Partial<AnalyticalReferencePresentation>,
  ): void {
    this.updateInstance(instanceId, (prev) => ({
      ...prev,
      analyticalRefs: prev.analyticalRefs.map((ref) =>
        ref.referenceId === referenceId
          ? { ...ref, presentation: { ...ref.presentation, ...patch } }
          : ref,
      ),
    }));
  }

  revertToCommitted(instanceId: string): void {
    this.updateInstance(instanceId, (prev) => {
      if (!prev.committedSnapshot) {
        return {
          ...prev,
          draftParams: { ...DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS },
          targetScope: prev.inspectMeta?.target_catalog
            ? createDefaultTargetScopeFromCatalog(prev.inspectMeta.target_catalog)
            : ENTIRE_DOMAIN_TARGET_SCOPE,
          status: "draft",
          staleReason: null,
          lastError: null,
        };
      }
      return {
        ...prev,
        sourcePath: prev.committedSnapshot.sourcePath,
        targetScope: JSON.parse(
          JSON.stringify(prev.committedSnapshot.targetScope),
        ) as AnalysisTargetScope,
        draftParams: { ...prev.committedSnapshot.draftParams },
        status: prev.activeAttemptId ? "running" : "ready",
        staleReason: null,
        lastError: null,
      };
    });
  }

  cancelCompute(instanceId: string): void {
    const abortCtrl = this.activeAbortByInstance.get(instanceId);
    if (abortCtrl && !abortCtrl.signal.aborted) {
      abortCtrl.abort("Cancelled by user");
    }
    this.activeAbortByInstance.delete(instanceId);
    this.updateInstance(instanceId, (prev) => {
      if (!prev.activeAttemptId) return prev;
      if (!prev.committedSnapshot) {
        return {
          ...prev,
          activeAttemptId: null,
          status: "draft",
          staleReason: null,
        };
      }
      const matchesCommitted =
        prev.sourcePath === prev.committedSnapshot.sourcePath &&
        JSON.stringify(prev.draftParams) ===
          JSON.stringify(prev.committedSnapshot.draftParams) &&
        JSON.stringify(prev.targetScope) ===
          JSON.stringify(prev.committedSnapshot.targetScope);
      return {
        ...prev,
        activeAttemptId: null,
        status: matchesCommitted ? "ready" : "stale",
        staleReason: matchesCommitted
          ? null
          : "Draft differs from last committed FFT result.",
      };
    });
  }

  /**
   * Explicit user-triggered Compute for a single `FFT Spectrum` instance.
   * Freezes invocation-time snapshot (Carbon #4) and validates `target_scope` fail-closed.
   */
  async computeInstance(
    instanceId: string,
  ): Promise<TrajectoryPostprocessResultWithTarget | null> {
    const current = this.instances.get(instanceId);
    if (!current) return null;

    if (!current.sourcePath.trim()) {
      this.updateInstance(instanceId, (prev) => ({
        ...prev,
        status: "failed",
        lastError: "Select a trajectory data source before running FFT Spectrum.",
      }));
      return null;
    }

    const validation = validateTargetScope(
      current.targetScope,
      current.inspectMeta?.target_catalog,
      "temporal_fft",
      current.inspectMeta?.axis_order,
    );
    if (!validation.valid) {
      this.updateInstance(instanceId, (prev) => ({
        ...prev,
        status: "failed",
        lastError: validation.issues[0]?.message ?? "Invalid target scope.",
      }));
      return null;
    }

    // Cancel any previous in-flight attempt strictly for this instance.
    const prevAbort = this.activeAbortByInstance.get(instanceId);
    if (prevAbort && !prevAbort.signal.aborted) {
      prevAbort.abort("Superseded by new Compute");
    }
    const abortCtrl = new AbortController();
    this.activeAbortByInstance.set(instanceId, abortCtrl);

    const attemptId = `fft-attempt:${instanceId}:${++this.attemptSeq}`;
    const invocationSnapshot: FftSpectrumInvocationSnapshot = {
      sourceId: current.source?.id ?? null,
      sourcePath: current.sourcePath,
      targetScope: JSON.parse(JSON.stringify(current.targetScope)) as AnalysisTargetScope,
      draftParams: { ...current.draftParams },
    };

    this.updateInstance(instanceId, (prev) => ({
      ...prev,
      activeAttemptId: attemptId,
      status: "running",
      lastError: null,
    }));

    const spec = buildFftSpectrumPipelineSpec({
      sourcePath: invocationSnapshot.sourcePath,
      draftParams: invocationSnapshot.draftParams,
      targetScope: invocationSnapshot.targetScope,
      inspectMeta: current.inspectMeta,
      focusFrequencyHz: null,
    });

    try {
      const result = (await this.deps.client.runTrajectoryPipeline(spec, {
        signal: abortCtrl.signal,
      })) as TrajectoryPostprocessResultWithTarget;

      // Carbon #4 late-response & cancellation guard: strictly match attemptId!
      const latest = this.instances.get(instanceId);
      if (
        !latest ||
        latest.activeAttemptId !== attemptId ||
        abortCtrl.signal.aborted
      ) {
        return null;
      }

      const nextRevision = latest.resultRevision + 1;
      const derivedId = `derived:${result.cache_key}`;
      if (this.deps.derivedRegistry) {
        const reg = this.deps.derivedRegistry as DerivedDatasetRegistry & {
          register?: (input: unknown) => DerivedDataset;
        };
        if (typeof reg.register === "function") {
          reg.register({
            id: derivedId,
            cacheKey: result.cache_key,
            label: `${latest.label} (${formatTargetScopeSummary(invocationSnapshot.targetScope, latest.inspectMeta?.target_catalog)})`,
            parentSourceId: invocationSnapshot.sourceId ?? `standalone-file:${invocationSnapshot.sourcePath}`,
            parentSourceKind: latest.source?.kind ?? "standalone-file",
            producerInstanceId: instanceId,
            outputId: "spectrum",
            outputRevision: nextRevision,
            datasetKind: "fmr_spectrum",
            compatibleModules: ["analysis.fft-spectrum", "analysis.comparison", "analysis.resonance"],
            recipe: {
              kind: "single-trajectory",
              spec,
            },
            hasSpatialModeSlice: Boolean(result.mode_slice_2d),
            persistedArtifactPath: result.persisted_artifact_path,
            isSynthetic: Boolean(result.synthetic_fallback),
            payload: result,
          });
        }
      }

      const peaks = extractStableFftPeaks(result);
      const draftStillMatches =
        latest.sourcePath === invocationSnapshot.sourcePath &&
        JSON.stringify(latest.draftParams) ===
          JSON.stringify(invocationSnapshot.draftParams) &&
        JSON.stringify(latest.targetScope) ===
          JSON.stringify(invocationSnapshot.targetScope);

      // Clear cached modes from older revision; preserve only if result included a mode slice
      const cachedModes: Record<string, FftCachedSpatialMode> = {};
      if (result.mode_slice_2d && !result.synthetic_fallback && peaks.length > 0) {
        const matchedPeak = peaks.find(
          (p) => p.frequencyHz === result.mode_slice_2d!.focus_frequency_hz,
        );
        if (matchedPeak) {
          const mode = {
            sampleId: matchedPeak.sampleId,
            frequencyHz: result.mode_slice_2d.focus_frequency_hz,
            resultRevision: nextRevision,
            modeSlice2D: result.mode_slice_2d,
            modeVolume3D: result.mode_volumes_3d?.[0] ?? null,
            extractedAtIso: this.nowIso(),
          };
          if (hasFftSpatialField(mode)) cachedModes[matchedPeak.sampleId] = mode;
        }
      }

      this.activeAbortByInstance.delete(instanceId);
      this.updateInstance(instanceId, (prev) => {
        if (prev.activeAttemptId !== attemptId) return prev;
        return {
          ...prev,
          committedSnapshot: invocationSnapshot,
          activeAttemptId: null,
          status: draftStillMatches ? "ready" : "stale",
          staleReason: draftStillMatches
            ? null
            : "Parameters changed while FFT Compute was running; displayed spectrum reflects invocation-time settings.",
          lastError: null,
          result,
          resultRevision: nextRevision,
          derivedDatasetId: derivedId,
          peaks,
          selectedPeakSampleId: peaks[0]?.sampleId ?? null,
          cachedModesBySampleId: cachedModes,
          modeExtractionError: null,
          views: buildDefaultFftViews(nextRevision, derivedId, cachedModes),
          activeViewId:
            prev.activeViewId === "peaks" ? "peaks" : "spectrum",
        };
      });

      return result;
    } catch (error) {
      const latest = this.instances.get(instanceId);
      if (
        !latest ||
        latest.activeAttemptId !== attemptId ||
        abortCtrl.signal.aborted
      ) {
        return null;
      }
      this.activeAbortByInstance.delete(instanceId);
      const message = error instanceof Error ? error.message : String(error);
      this.updateInstance(instanceId, (prev) => {
        if (prev.activeAttemptId !== attemptId) return prev;
        return {
          ...prev,
          activeAttemptId: null,
          status: "failed",
          lastError: message,
        };
      });
      return null;
    }
  }

  /**
   * Explicit user action: `＋ Extract Spatial Mode (Compute)` for a selected peak.
   * - If the spatial mode for `peakSampleId` is already cached for the current
   *   `resultRevision`, switches straight to its view with **0** backend calls!
   * - Otherwise triggers **exactly 1** backend extraction scoped to the committed
   *   invocation snapshot's `target_scope` and `peak.frequencyHz`.
   */
  async extractSpatialModeForPeak(
    instanceId: string,
    peakSampleId: string,
  ): Promise<FftCachedSpatialMode | null> {
    const current = this.instances.get(instanceId);
    if (!current || !current.result || !current.committedSnapshot || current.result.synthetic_fallback) {
      return null;
    }
    const peak = current.peaks.find((p) => p.sampleId === peakSampleId);
    if (!peak) return null;

    const existingCached = current.cachedModesBySampleId[peakSampleId];
    if (existingCached && existingCached.resultRevision === current.resultRevision) {
      this.selectView(instanceId, `mode:${peakSampleId}`);
      return existingCached;
    }

    if (current.status !== "ready") return null;
    const prevModeAbort = this.modeAbortByInstance.get(instanceId);
    if (prevModeAbort && !prevModeAbort.signal.aborted) {
      prevModeAbort.abort("Superseded spatial mode extraction");
    }
    const abortCtrl = new AbortController();
    this.modeAbortByInstance.set(instanceId, abortCtrl);
    const targetRevision = current.resultRevision;

    this.updateInstance(instanceId, (prev) => ({
      ...prev,
      selectedPeakSampleId: peakSampleId,
      extractingPeakSampleId: peakSampleId,
      modeExtractionError: null,
    }));

    const spec = buildFftSpectrumPipelineSpec({
      sourcePath: current.committedSnapshot.sourcePath,
      draftParams: current.committedSnapshot.draftParams,
      targetScope: current.committedSnapshot.targetScope,
      inspectMeta: current.inspectMeta,
      focusFrequencyHz: peak.frequencyHz,
    });

    const isFemNodal =
      Boolean(current.result.fem_nodal) ||
      isFemNodalCatalog(current.inspectMeta?.target_catalog, current.inspectMeta?.axis_order);

    try {
      const cachedEntry = await extractFftSpatialField(
        this.deps.client, spec, peak, targetRevision, isFemNodal, abortCtrl.signal, () => this.nowIso(),
      );

      const latest = this.instances.get(instanceId);
      if (
        !latest ||
        abortCtrl.signal.aborted ||
        latest.resultRevision !== targetRevision ||
        this.modeAbortByInstance.get(instanceId) !== abortCtrl
      ) {
        return null;
      }

      this.modeAbortByInstance.delete(instanceId);
      this.updateInstance(instanceId, (prev) => {
        if (prev.resultRevision !== targetRevision) return prev;
        const nextCached = {
          ...prev.cachedModesBySampleId,
          [peakSampleId]: cachedEntry,
        };
        return {
          ...prev,
          extractingPeakSampleId: null,
          modeExtractionError: null,
          cachedModesBySampleId: nextCached,
          views: buildDefaultFftViews(
            prev.resultRevision,
            prev.derivedDatasetId,
            nextCached,
          ),
          activeViewId: `mode:${peakSampleId}`,
        };
      });
      return cachedEntry;
    } catch (error) {
      if (abortCtrl.signal.aborted) return null;
      if (this.modeAbortByInstance.get(instanceId) !== abortCtrl ||
          this.instances.get(instanceId)?.resultRevision !== targetRevision) return null;
      this.modeAbortByInstance.delete(instanceId);
      const message = error instanceof Error ? error.message : String(error);
      this.updateInstance(instanceId, (prev) => ({
        ...prev,
        extractingPeakSampleId: null,
        modeExtractionError: message,
      }));
      return null;
    }
  }
}

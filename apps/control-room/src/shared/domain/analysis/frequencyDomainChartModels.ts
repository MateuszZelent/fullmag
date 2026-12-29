import { susceptibilityTensorEntries } from "./susceptibilityTensorEntries";
import { isFemBdmmSpectrum } from "./femBdmm";
import { finiteModalScalar } from "./modalDampingObservables";
import { fieldVectorResourceKey as canonicalFieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";
import type { AnalysisChartResourceRef } from "./chartCursorPoint";
import {
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
} from "@/kernel/api/apiPaths";
import type { FrequencyDomainJsonArtifactResource, FrequencyDomainKPathMetadataResource } from "@/kernel/api/apiTypes";
import type { SelectionRef } from "@/kernel/selection/selectionTypes";
import type {
  AnalysisFieldOverlayKContextKind,
  AnalysisFieldOverlayRepresentation,
  AnalysisFieldOverlaySource,
} from "@/kernel/visualization/AnalysisFieldOverlayController";
import type { AnalysisSubview } from "@/kernel/workspace/analysisViewPreferences";
import type { DecodedComplexFieldVector } from "@/kernel/api/codecs/types";
import {
  classifyFrequencyDomainResult,
  type FrequencyDomainResultClassification,
  type FrequencyDomainResultEvidence,
} from "./frequencyDomainResultClassification";

type ResourceStatus = "idle" | "loading" | "ready" | "stale" | "error";
export type FrequencyDomainCalculationMode =
  | "dispersion_modal"
  | "fmr_modal"
  | "fmr_modal_driven"
  | "fmr_response"
  | "frequency_response"
  | "free_modes"
  | "response_map";

export interface FrequencyDomainChartRoute {
  mode: FrequencyDomainCalculationMode;
  primaryChart:
    | "comparison"
    | "dispersion"
    | "modal-spectrum"
    | "response-map"
    | "response-sweep";
  supportingCharts: string[];
  status: "available" | "unavailable";
  unavailableReason: string | null;
}

export function frequencyDomainResultTitle(
  primaryChart: FrequencyDomainChartRoute["primaryChart"],
  classification: FrequencyDomainResultClassification | null,
): string {
  if (primaryChart === "dispersion") {
    return classification?.resultLabel ?? "Dispersion Relation · fₙ(k)";
  }
  if (primaryChart === "modal-spectrum") {
    return classification?.resultLabel ?? "Eigenfrequency Spectrum";
  }
  if (primaryChart === "response-sweep") {
    return classification?.resultLabel ?? "Harmonic Response Spectrum";
  }
  if (primaryChart === "comparison") {
    return "Modal–Driven Comparison";
  }
  return classification?.resultLabel ?? "Spectral Response Map · A(k,f)";
}

const DISPERSION_MODAL_SELECTION_ROUTE = {
  mode: "dispersion_modal",
  primaryChart: "dispersion",
} as const satisfies Pick<FrequencyDomainChartRoute, "mode" | "primaryChart">;
const FMR_MODAL_SELECTION_ROUTE = {
  mode: "fmr_modal",
  primaryChart: "modal-spectrum",
} as const satisfies Pick<FrequencyDomainChartRoute, "mode" | "primaryChart">;
const FREE_MODES_SELECTION_ROUTE = {
  mode: "free_modes",
  primaryChart: "modal-spectrum",
} as const satisfies Pick<FrequencyDomainChartRoute, "mode" | "primaryChart">;
const FMR_RESPONSE_SELECTION_ROUTE = {
  mode: "fmr_response",
  primaryChart: "response-sweep",
} as const satisfies Pick<FrequencyDomainChartRoute, "mode" | "primaryChart">;
const FREQUENCY_RESPONSE_SELECTION_ROUTE = {
  mode: "frequency_response",
  primaryChart: "response-sweep",
} as const satisfies Pick<FrequencyDomainChartRoute, "mode" | "primaryChart">;
const FMR_MODAL_DRIVEN_SELECTION_ROUTE = {
  mode: "fmr_modal_driven",
  primaryChart: "comparison",
} as const satisfies Pick<FrequencyDomainChartRoute, "mode" | "primaryChart">;
const RESPONSE_MAP_SELECTION_ROUTE = {
  mode: "response_map",
  primaryChart: "response-map",
} as const satisfies Pick<FrequencyDomainChartRoute, "mode" | "primaryChart">;

export function frequencyDomainChartRouteOverrideFromSelection(
  state: import("@/kernel/selection/selectionTypes").Selection | { kind?: string | null; ref?: { kind?: string | null; type?: string | null } | null } | null | undefined,
): Pick<FrequencyDomainChartRoute, "mode" | "primaryChart"> | null {
  if (!state) return null;
  const ref = "ref" in state ? state.ref : undefined;
  if (ref?.type !== "frequency-domain") return null;
  const calculationMode = (ref as { calculationMode?: unknown }).calculationMode;
  switch (calculationMode) {
    case "dispersion_modal":
      return DISPERSION_MODAL_SELECTION_ROUTE;
    case "fmr_modal":
      return FMR_MODAL_SELECTION_ROUTE;
    case "free_modes":
      return FREE_MODES_SELECTION_ROUTE;
    case "fmr_response":
      return FMR_RESPONSE_SELECTION_ROUTE;
    case "frequency_response":
      return FREQUENCY_RESPONSE_SELECTION_ROUTE;
    case "fmr_modal_driven":
      return FMR_MODAL_DRIVEN_SELECTION_ROUTE;
    case "response_map":
      return RESPONSE_MAP_SELECTION_ROUTE;
    default:
      return null;
  }
}

export function frequencyDomainChartRouteOverrideFromSubview(
  subview: AnalysisSubview | null | undefined,
): Pick<FrequencyDomainChartRoute, "mode" | "primaryChart"> | null {
  switch (subview) {
    case "resonance.eigenmodes":
      return { mode: "fmr_modal", primaryChart: "modal-spectrum" };
    case "resonance.frequency-response":
      return { mode: "fmr_response", primaryChart: "response-sweep" };
    case "resonance.modal-driven":
      return { mode: "fmr_modal_driven", primaryChart: "comparison" };
    case "dispersion.modal":
    case "dispersion.branches":
      return { mode: "dispersion_modal", primaryChart: "dispersion" };
    case "dispersion.driven-map":
      return { mode: "response_map", primaryChart: "response-map" };
    default:
      return null;
  }
}

export interface FrequencyDomainResultContext {
  boundaryContext: FrequencyDomainResultEvidence["boundaryContext"] | null;
  classification: FrequencyDomainResultClassification | null;
  contractGaps: string[];
  equilibriumId: string | null;
  evidence: FrequencyDomainResultEvidence | null;
  geometryId: string | null;
  kSampling: FrequencyDomainResultEvidence["kSampling"] | null;
  meshId: string | null;
  normalization?: string | null;
  observables: FrequencyDomainResultEvidence["observables"];
  runId: string | null;
  stageId: string | null;
  studyProduct: FrequencyDomainResultEvidence["studyProduct"] | null;
}

export interface FrequencyDomainResultOwnerContext {
  meshGenerationId?: string | null;
  runId?: string | null;
  stageId?: string | null;
}

export function frequencyDomainResultContextFromManifest(
  manifestPayload: unknown,
  owner: FrequencyDomainResultOwnerContext = {},
): FrequencyDomainResultContext {
  const manifest = record(manifestPayload);
  const requested = record(manifest?.requested_execution);
  const contractGaps: string[] = [];
  const runId = stringValue(manifest?.run_id) ?? stringValue(owner.runId);
  const stageId = stringValue(manifest?.stage_id) ?? stringValue(owner.stageId);
  const equilibriumId = stringValue(
    manifest?.equilibrium_identity ?? manifest?.equilibrium_artifact_sha256,
  );
  const studyProduct = manifest?.study_product === "modal_eigen" || manifest?.study_product === "driven_response"
    ? manifest.study_product
    : null;
  const boundaryContext = requested?.boundary_context === "finite_open" || requested?.boundary_context === "floquet_periodic"
    ? requested.boundary_context
    : manifest?.boundary_context === "finite_open" || manifest?.boundary_context === "floquet_periodic"
      ? manifest.boundary_context
      : null;
  const geometryId = stringValue(manifest?.geometry_identity);
  const physics = record(manifest?.physics);
  const normalization = stringValue(physics?.normalization ?? manifest?.normalization);
  const meshId = stringValue(manifest?.mesh_identity) ?? stringValue(owner.meshGenerationId);
  const observables = typedObservableEvidence(manifest?.observables);
  const kSampling = typedKSampling(manifest?.k_sampling ?? requested?.k_sampling);
  if (!runId) contractGaps.push("run identity unavailable");
  if (!stageId) contractGaps.push("stage identity unavailable");
  if (!equilibriumId) contractGaps.push("equilibrium identity unavailable");
  if (!studyProduct) contractGaps.push("study product unavailable");
  if (!boundaryContext) contractGaps.push("boundary context unavailable");
  if (!geometryId) contractGaps.push("geometry identity unavailable");
  if (!meshId) contractGaps.push("mesh identity unavailable");
  if (!runId || !stageId || !equilibriumId || !studyProduct || !boundaryContext) {
    return {
      boundaryContext,
      classification: null,
      contractGaps,
      equilibriumId,
      evidence: null,
      geometryId,
      kSampling,
      meshId,
      observables,
      normalization,
      runId,
      stageId,
      studyProduct,
    };
  }

  const drive = typedDriveEvidence(manifest?.drive);
  const evidence: FrequencyDomainResultEvidence = {
    boundaryContext,
    ...(drive ? { drive } : {}),
    equilibriumId,
    ...(kSampling ? { kSampling } : {}),
    ...(normalization ? { normalization } : {}),
    observables,
    runId,
    stageId,
    studyProduct,
  };
  try {
    return {
      boundaryContext,
      classification: classifyFrequencyDomainResult(evidence),
      contractGaps,
      equilibriumId,
      evidence,
      geometryId,
      kSampling,
      meshId,
      observables,
      normalization,
      runId,
      stageId,
      studyProduct,
    };
  } catch {
    return {
      boundaryContext,
      classification: null,
      contractGaps: [...contractGaps, "k context unavailable"],
      equilibriumId,
      evidence,
      geometryId,
      kSampling,
      meshId,
      observables,
      normalization,
      runId,
      stageId,
      studyProduct,
    };
  }
}

function typedDriveEvidence(value: unknown): FrequencyDomainResultEvidence["drive"] | null {
  const drive = record(value);
  const identity = stringValue(drive?.identity);
  if (!identity || (drive?.kind !== "magnetic_rf" && drive?.kind !== "other")) return null;
  return { identity, kind: drive.kind };
}

function typedObservableEvidence(value: unknown): FrequencyDomainResultEvidence["observables"] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry): FrequencyDomainResultEvidence["observables"] => {
    const observable = record(entry);
    const identity = stringValue(observable?.identity);
    const unit = stringValue(observable?.unit);
    const kind = observable?.kind;
    if (!identity || !unit || ![
      "absorbed_power",
      "drive_projected_response",
      "response_amplitude",
      "rf_coupling",
      "susceptibility",
    ].includes(String(kind))) return [];
    return [{ identity, kind: kind as FrequencyDomainResultEvidence["observables"][number]["kind"], unit }];
  });
}

function typedKSampling(value: unknown): FrequencyDomainResultEvidence["kSampling"] | null {
  const sampling = record(value);
  if (sampling?.kind === "single" && Array.isArray(sampling.vector_rad_per_m) &&
    sampling.vector_rad_per_m.length === 3 && sampling.vector_rad_per_m.every((item) => typeof item === "number" && Number.isFinite(item))) {
    return { kind: "single", vectorRadPerM: sampling.vector_rad_per_m as [number, number, number] };
  }
  if ((sampling?.kind === "path" || sampling?.kind === "grid") &&
    typeof sampling.sample_count === "number" && Number.isSafeInteger(sampling.sample_count) && sampling.sample_count > 0) {
    if (sampling.kind === "grid") return { kind: "grid", sampleCount: sampling.sample_count };
    const label = stringValue(sampling.label);
    return { kind: "path", sampleCount: sampling.sample_count, ...(label ? { label } : {}) };
  }
  return null;
}

interface FrequencyDomainArtifactOwnershipLike {
  artifact_set_id?: string | null;
  content_digest?: string | null;
  generation_id?: string | null;
  generation_status?: FrequencyDomainJsonArtifactResource["generation_status"];
  revision?: string | null;
  session_id?: string | null;
  run_id?: string | null;
  stage_id?: string | null;
  mesh_generation_id?: string | null;
}

export interface FrequencyDomainJsonArtifactLike extends FrequencyDomainArtifactOwnershipLike {
  artifact_path?: string | null;
  payload?: unknown;
  status: string;
}

export interface FrequencyDomainTextArtifactLike extends FrequencyDomainArtifactOwnershipLike {
  path_metadata?: FrequencyDomainKPathMetadataResource | null;
  status: string;
  text?: string | null;
}

const FREQUENCY_DOMAIN_EIGEN_SPECTRUM_RESOURCE_KEY =
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH;

const NOT_PUBLISHED_UNIT = "not published";
const FREQUENCY_DOMAIN_EIGEN_DISPERSION_RESOURCE_KEY =
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH;
const FREQUENCY_DOMAIN_RESPONSE_SWEEP_RESOURCE_KEY =
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH;

export interface FrequencyDomainChartBuildResult<TPoint> {
  dataSourceVersion: "unknown" | "response.v1" | "response.v2";
  diagnostics: string[];
  droppedPointCount: number;
  points: TPoint[];
  series: FrequencyDomainChartSeries[];
}

export function frequencyResponseSeriesUnit(
  model: Pick<FrequencyDomainChartBuildResult<unknown>, "series">,
  quantity: string,
): string {
  return model.series.find((series) => series.quantity === quantity)?.unit ?? NOT_PUBLISHED_UNIT;
}

export interface FrequencyDomainChartPoint {
  breakBefore?: boolean;
  label?: string | null;
  linewidthHz?: number | null;
  modeHybridizationIndex?: number | null;
  rowIndex: number;
  x: number;
  y: number;
}

export interface FrequencyDomainChartSeries {
  id: string;
  kind?: "line" | "scatter";
  label: string;
  points: readonly FrequencyDomainChartPoint[];
  quantity: string;
  source: AnalysisChartResourceRef;
  status: ResourceStatus;
  unit: string;
  xUnit: string;
}

export interface EigenSpectrumPoint {
  branchId: string | null;
  dampingRateHz: number | null;
  displayModeIndex: number;
  frequencyHz: number;
  imaginaryFrequencyHz: number | null;
  modeFieldId: string | null;
  /**
   * Explicit producer truth for the mode-field handoff. It stays optional
   * on the public model so hand-authored fixtures can omit it; parsed payloads
   * require a published resource key, since an ID alone does not prove a field
   * resource can be loaded.
   */
  modeFieldAvailable?: boolean;
  modeFieldResourceKey: string | null;
  modeHybridizationIndex?: number | null;
  modeId: string | null;
  rawModeIndex: number;
  residualNorm: number | null;
  residualRelativeL2?: number | null;
  sampleIndex: number;
  sampleId?: string | null;
  tangentLeakageMax: number | null;
}

export interface EigenSpectrumPayloadMode {
  branchId: string | null;
  dampingRateHz: number | null;
  displayModeIndex: number;
  frequencyHz: number | null;
  imaginaryFrequencyHz: number | null;
  modeFieldId: string | null;
  modeFieldAvailable?: boolean;
  modeFieldResourceKey: string | null;
  modeHybridizationIndex?: number | null;
  modeId: string | null;
  rawModeIndex: number;
  residualNorm: number | null;
  residualRelativeL2?: number | null;
  sampleIndex: number;
  sampleId: string | null;
  tangentLeakageMax: number | null;
}

export interface EigenSpectrumPayloadModel {
  modes: readonly EigenSpectrumPayloadMode[];
}

/** Read the selected BDMM mode using the raw solver identity used by Inspector selections. */
export function readBdmmSpectrumModeMetadata(payload: unknown, sampleIndex: number | null, rawModeIndex: number | null) {
  const root = record(payload);
  if (root?.solver_model !== "fdm_bdmm" || sampleIndex == null || rawModeIndex == null) return null;
  const sample = array(root.samples).map(record).find((s) => s?.sample_index === sampleIndex);
  const mode = array(sample?.modes).map(record).find((m) => m?.raw_mode_index === rawModeIndex);
  if (!mode) return null;
  const modeIndex = typeof mode.mode_index === "number" && Number.isSafeInteger(mode.mode_index) && mode.mode_index >= 0
    ? mode.mode_index : null;
  const bandIndex = typeof mode.band_index === "number" && Number.isSafeInteger(mode.band_index) && mode.band_index >= 0
    ? mode.band_index : null;
  return {
    modeIndex,
    bandIndex,
    projectedResidual: nonnegativeFiniteNumber(mode.projected_residual_relative_l2),
    phaseConvention: stringValue(root.phase_convention),
  };
}

export interface EigenDispersionPoint {
  analyticFrequencyHz: number | null;
  branchId: string | null;
  frequencyHz: number;
  linewidthHz: number | null;
  modeFieldId: string | null;
  modeFieldAvailable?: boolean;
  modeFieldResourceKey: string | null;
  modeHybridizationIndex?: number | null;
  overlap: number | null;
  pathS: number;
  rawModeIndex: number;
  relativeError: number | null;
  residualNorm: number | null;
  sampleLabel?: string | null;
  sampleIndex: number;
  validationGeometry: string | null;
  sampleId?: string | null;
  modeId?: string | null;
  wavevectorKf?: readonly [number, number, number] | null;
}

export interface EigenBranchPoint {
  frequencyImagHz: number | null;
  frequencyRealHz: number;
  modeId?: string | null;
  modeFieldId: string | null;
  modeFieldAvailable?: boolean;
  modeFieldResourceKey: string | null;
  modeHybridizationIndex?: number | null;
  overlapPrev: number | null;
  pathS?: number | null;
  rawModeIndex: number;
  residualNorm: number | null;
  sampleId?: string | null;
  sampleIndex: number;
  trackingConfidence: number | null;
  wavevectorKf?: readonly [number, number, number] | null;
}

export interface EigenBranch {
  branchId: string;
  frequencyMaxHz: number | null;
  frequencyMinHz: number | null;
  label: string | null;
  overlapPrevMean?: number | null;
  overlapPrevMin: number | null;
  points: EigenBranchPoint[];
  sampleGapCount?: number;
  sampleGapMax?: number | null;
  sampleMax: number | null;
  sampleMin: number | null;
  trackingConfidenceMin: number | null;
  warnings?: string[];
}

export interface EigenBranchesModel {
  artifactOwnership?: FrequencyDomainArtifactOwnershipLike & { status: string };
  branches: EigenBranch[];
  diagnostics: string[];
  droppedBranchCount: number;
  droppedPointCount: number;
}

interface EigenBranchDetailChartPoint {
  label: string;
  sampleIndex: number;
}

interface EigenBranchFrequencyChartPoint
  extends EigenBranchDetailChartPoint {
  valueHz: number;
}

interface EigenBranchOverlapChartPoint
  extends EigenBranchDetailChartPoint {
  value: number;
}

export interface EigenBranchDetailChartModel {
  frequencyRangeHz: { max: number | null; min: number | null };
  frequencySeries: EigenBranchFrequencyChartPoint[];
  overlapSeries: EigenBranchOverlapChartPoint[];
  sampleRange: { max: number | null; min: number | null };
}

export interface FrequencyResponsePoint {
  absorbedPowerDensity: number | null;
  amplitude: number | null;
  fieldId: string | null;
  frequencyIndex: number | null;
  frequencyHz: number;
  observableId: string;
  phaseRad: number | null;
  residualNorm: number | null;
  residualAbsoluteL2?: number | null;
  residualRelativeL2?: number | null;
  susceptibility: readonly number[] | null;
  /** Separated real susceptibility chi'(f) components when published or extractable from complex pairs. */
  susceptibilityReal?: readonly number[] | null;
  /** Separated imaginary susceptibility chi''(f) components when published or extractable from complex pairs. */
  susceptibilityImag?: readonly number[] | null;
  /** Magnitude |chi(f)| components alongside chi'(f) and chi''(f). */
  susceptibilityAbs?: readonly number[] | null;
  overlap?: number | null;
}

export interface FmrPeakPoint {
  amplitude: number | null;
  amplitudeUnit?: string;
  absorbedPowerDensity: number | null;
  absorbedPowerDensityUnit?: string;
  fieldId: string | null;
  fieldResourceKey?: string | null;
  frequencyHz: number;
  frequencyPointIndex: number | null;
  linewidthHz: number | null;
  modeRef: { rawModeIndex: number; sampleIndex: number } | null;
  phaseRad: number | null;
  source: "driven_response" | "modal";
  validationStatus: "fail" | "pass" | "unavailable" | "warn";
  overlap?: number | null;
}

export interface FmrModalDrivenComparisonPoint {
  detuningHz: number;
  drivenPeak: FmrPeakPoint;
  modalPeak: FmrPeakPoint;
}

export interface FmrModalDrivenComparisonModel {
  diagnostics: string[];
  nearestComparison: FmrModalDrivenComparisonPoint | null;
  pairs: FmrModalDrivenComparisonPoint[];
  readiness:
    | "driven-only"
    | "missing-peaks"
    | "modal-and-driven"
    | "modal-only";
}

export interface FrequencyDomainSelectionContext {
  analysisRunId?: string | null;
  analysisStageId?: string | null;
  artifactRevision?: number | string | null;
  datasetId?: string | null;
  datasetRevision?: string | null;
  artifactPath?: string | null;
  calculationMode?: FrequencyDomainCalculationMode | null;
  equilibriumId?: string | null;
  kContextKind?: AnalysisFieldOverlayKContextKind | null;
  nodeId?: string | null;
  normalization?: string | null;
  representation?: AnalysisFieldOverlayRepresentation | null;
  resourceRef?: string | null;
  source?: AnalysisFieldOverlaySource | null;
  studyProduct?: string | null;
  wavevectorKf?: readonly [number, number, number] | null;
}

export interface FrequencyDomainResponseFieldResource {
  fieldResourceId: string;
  frequencyIndex: number;
  payloadPath?: string;
}

type JsonRecord = Record<string, unknown>;
type FrequencyChartUnit = "GHz" | "MHz" | "Hz";

interface FrequencyChartScale {
  divisor: number;
  unit: FrequencyChartUnit;
}

function record(value: unknown): JsonRecord | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

function array(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function finiteNumber(value: unknown): number | null {
  const parsed = typeof value === "number" ? value : Number(value);
  return Number.isFinite(parsed) ? parsed : null;
}

function nonnegativeFiniteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0
    ? value
    : null;
}

function finiteNumberList(value: unknown): number[] {
  return array(value).flatMap((item) => {
    const parsed = finiteNumber(item);
    return parsed == null ? [] : [parsed];
  });
}

function finiteVector3(value: unknown): readonly [number, number, number] | null {
  const values = array(value);
  if (values.length !== 3) return null;
  const x = finiteNumber(values[0]);
  const y = finiteNumber(values[1]);
  const z = finiteNumber(values[2]);
  return x == null || y == null || z == null ? null : [x, y, z];
}

function frequencyChartScale(valuesHz: readonly number[]): FrequencyChartScale {
  let maxAbs = 0;
  for (const value of valuesHz) {
    if (!Number.isFinite(value)) continue;
    maxAbs = Math.max(maxAbs, Math.abs(value));
  }
  if (maxAbs >= 1e9) return { divisor: 1e9, unit: "GHz" };
  if (maxAbs >= 1e6) return { divisor: 1e6, unit: "MHz" };
  return { divisor: 1, unit: "Hz" };
}

function fieldVectorResourceKey(fieldId: string): string {
  return canonicalFieldVectorResourceKey(fieldId, { view: "phase_rotated_real", phase_rad: 0 });
}

export interface SeparatedSusceptibilityValues {
  abs: number[];
  real: number[];
  imag: number[];
}

export function susceptibilityValues(value: unknown): SeparatedSusceptibilityValues {
  const abs: number[] = [];
  const real: number[] = [];
  const imag: number[] = [];

  const rec = record(value);
  if (rec) {
    const directRe = finiteNumberList(rec.real ?? rec.re ?? rec.chi_real);
    const directIm = finiteNumberList(rec.imag ?? rec.im ?? rec.chi_imag);
    if (directRe.length > 0 || directIm.length > 0) {
      const len = Math.max(directRe.length, directIm.length);
      for (let i = 0; i < len; i += 1) {
        const re = directRe[i] ?? 0;
        const im = directIm[i] ?? 0;
        real.push(re);
        imag.push(im);
        abs.push(Math.hypot(re, im));
      }
      return { abs, real, imag };
    }
    const scalarRe = finiteNumber(rec.real ?? rec.re);
    const scalarIm = finiteNumber(rec.imag ?? rec.im);
    if (scalarRe != null || scalarIm != null) {
      const re = scalarRe ?? 0;
      const im = scalarIm ?? 0;
      return { abs: [Math.hypot(re, im)], real: [re], imag: [im] };
    }
  }

  const direct = finiteNumberList(value);
  if (direct.length > 0) {
    for (const entry of direct) {
      abs.push(Math.abs(entry));
      real.push(entry);
      imag.push(0);
    }
    return { abs, real, imag };
  }

  for (const pair of susceptibilityTensorEntries(array(value))) {
    const pairRec = record(pair);
    if (pairRec) {
      const re = finiteNumber(pairRec.real ?? pairRec.re);
      const im = finiteNumber(pairRec.imag ?? pairRec.im);
      if (re != null || im != null) {
        const r = re ?? 0;
        const imv = im ?? 0;
        real.push(r);
        imag.push(imv);
        abs.push(Math.hypot(r, imv));
        continue;
      }
    }
    const pairValues = finiteNumberList(pair);
    if (pairValues.length >= 2) {
      const re = pairValues[0] ?? 0;
      const im = pairValues[1] ?? 0;
      real.push(re);
      imag.push(im);
      abs.push(Math.hypot(re, im));
    } else if (pairValues.length === 1) {
      const entry = pairValues[0]!;
      real.push(entry);
      imag.push(0);
      abs.push(Math.abs(entry));
    }
  }
  return { abs, real, imag };
}

function finiteInteger(value: unknown, fallback = 0): number {
  const parsed = finiteNumber(value);
  return parsed == null ? fallback : Math.trunc(parsed);
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function booleanValue(value: unknown): boolean | null {
  if (typeof value === "boolean") return value;
  if (typeof value === "number" && (value === 0 || value === 1)) {
    return value === 1;
  }
  if (typeof value !== "string") return null;
  switch (value.trim().toLowerCase()) {
    case "true":
    case "1":
    case "yes":
      return true;
    case "false":
    case "0":
    case "no":
      return false;
    default:
      return null;
  }
}

export function eigenModeFieldAvailable(
  point: Pick<
    EigenSpectrumPoint | EigenDispersionPoint | EigenBranchPoint,
    "modeFieldAvailable" | "modeFieldId" | "modeFieldResourceKey"
  >,
): boolean {
  return point.modeFieldAvailable !== false &&
    Boolean(point.modeFieldId && point.modeFieldResourceKey);
}

function parsedModeFieldAvailability(
  value: JsonRecord,
  modeFieldId: string | null,
  modeFieldResourceKey: string | null,
): boolean {
  return booleanValue(value.mode_field_available ?? value.modeFieldAvailable) !== false &&
    Boolean(modeFieldId && modeFieldResourceKey);
}

export function frequencyDomainManifestPayload(manifestResource: unknown): unknown {
  const resource = record(manifestResource);
  const resultManifest = record(resource?.result_manifest);
  return resultManifest && "payload" in resultManifest
    ? resultManifest.payload
    : manifestResource;
}

export function routeFrequencyDomainCalculationMode(
  manifestPayload: unknown,
): FrequencyDomainChartRoute {
  const manifest = record(manifestPayload);
  const requested = record(manifest?.requested_execution);
  const physics = record(manifest?.physics);
  const artifacts = record(manifest?.artifacts);
  const rawMode =
    stringValue(requested?.calculation_mode) ??
    calculationModeFromStageKind(stringValue(manifest?.stage_kind));
  const mode = normalizeCalculationMode(rawMode);

  if (mode === "dispersion_modal") {
    return {
      mode,
      primaryChart: "dispersion",
      supportingCharts: ["branch-table", "selected-mode-overlay"],
      status: stringValue(artifacts?.dispersion_csv_path) ? "available" : "unavailable",
      unavailableReason: stringValue(artifacts?.dispersion_csv_path)
        ? null
        : "dispersion artifact is missing",
    };
  }
  if (mode === "fmr_response" || mode === "frequency_response" || mode === "response_map") {
    if (mode === "response_map") {
      const resources = record(manifest?.resources);
      const hasMapArtifact =
        stringValue(artifacts?.response_map_v2_path) != null ||
        stringValue(artifacts?.response_map_v1_path) != null ||
        stringValue(artifacts?.dynamic_structure_factor_v1_path) != null ||
        stringValue(artifacts?.dynamic_structure_factor_path) != null ||
        stringValue(resources?.response_map_resource_key) != null;
      return {
        mode,
        primaryChart: "response-map",
        supportingCharts: hasMapArtifact ? ["slice-1d", "ifc-2d"] : [],
        status: hasMapArtifact ? "available" : "unavailable",
        unavailableReason: hasMapArtifact
          ? null
          : "response map artifact is missing",
      };
    }
    const hasSweep =
      stringValue(artifacts?.response_sweep_v3_path) != null ||
      stringValue(artifacts?.response_sweep_v2_path) != null ||
      stringValue(artifacts?.response_sweep_v1_path) != null;
    return {
      mode,
      primaryChart: "response-sweep",
      supportingCharts: ["peak-table", "phase-chart", "response-field-overlay"],
      status: hasSweep ? "available" : "unavailable",
      unavailableReason:
        hasSweep ? null : "response sweep artifact is missing",
    };
  }
  if (mode === "fmr_modal_driven") {
    const hasModalArtifact =
      stringValue(artifacts?.spectrum_v3_path) != null ||
      stringValue(artifacts?.spectrum_v2_path) != null;
    const hasDrivenArtifact =
      stringValue(artifacts?.response_sweep_v3_path) != null ||
      stringValue(artifacts?.response_sweep_v2_path) != null ||
      stringValue(artifacts?.response_sweep_v1_path) != null;
    return {
      mode,
      primaryChart: "comparison",
      supportingCharts: ["peak-table", "detuning-table"],
      status: hasModalArtifact && hasDrivenArtifact ? "available" : "unavailable",
      unavailableReason: hasModalArtifact && hasDrivenArtifact
        ? null
        : "modal and driven artifacts are required for comparison",
    };
  }
  const hasModalSpectrum =
    stringValue(artifacts?.spectrum_v3_path) != null ||
    stringValue(artifacts?.spectrum_v2_path) != null;
  return {
    mode,
    primaryChart: "modal-spectrum",
    supportingCharts:
      ["mode-table", "selected-mode-overlay"],
    status: hasModalSpectrum ? "available" : "unavailable",
    unavailableReason: hasModalSpectrum
      ? null
      : `${physics?.analysis_family === "magnetic_frequency_domain" ? "modal" : "spectrum"} artifact is missing`,
  };
}

export function frequencyDomainManifestSupportsChartRoute(
  manifestPayload: unknown,
  requestedRoute: Pick<FrequencyDomainChartRoute, "mode" | "primaryChart">,
): boolean {
  const publishedRoute = routeFrequencyDomainCalculationMode(manifestPayload);
  if (requestedRoute.primaryChart !== "comparison") {
    return requestedRoute.primaryChart === publishedRoute.primaryChart &&
      calculationModesShareChartFamily(
        requestedRoute.mode,
        publishedRoute.mode,
        requestedRoute.primaryChart,
      );
  }

  const manifest = record(manifestPayload);
  const artifacts = record(manifest?.artifacts);
  const context = frequencyDomainResultContextFromManifest(manifestPayload);
  const hasModalArtifact =
    stringValue(artifacts?.spectrum_v3_path) != null ||
    stringValue(artifacts?.spectrum_v2_path) != null;
  const hasDrivenArtifact =
    stringValue(artifacts?.response_sweep_v2_path) != null ||
    stringValue(artifacts?.response_sweep_v1_path) != null;

  return (
    publishedRoute.mode === requestedRoute.mode &&
    requestedRoute.mode === "fmr_modal_driven" &&
    hasModalArtifact &&
    hasDrivenArtifact &&
    context.contractGaps.length === 0
  );
}

function calculationModesShareChartFamily(
  requestedMode: FrequencyDomainCalculationMode,
  publishedMode: FrequencyDomainCalculationMode,
  primaryChart: FrequencyDomainChartRoute["primaryChart"],
): boolean {
  if (requestedMode === publishedMode) return true;
  if (primaryChart === "modal-spectrum") {
    return (
      (requestedMode === "free_modes" || requestedMode === "fmr_modal") &&
      (publishedMode === "free_modes" || publishedMode === "fmr_modal")
    );
  }
  if (primaryChart === "response-sweep") {
    return (
      (requestedMode === "frequency_response" || requestedMode === "fmr_response") &&
      (publishedMode === "frequency_response" || publishedMode === "fmr_response")
    );
  }
  return false;
}

export function responseFieldResourcesFromManifest(
  manifestPayload: unknown,
): FrequencyDomainResponseFieldResource[] {
  const manifest = record(manifestPayload);
  const resources = record(manifest?.resources);
  const entries = resources?.response_field_resources;
  if (!Array.isArray(entries)) return [];

  return entries.flatMap((entry): FrequencyDomainResponseFieldResource[] => {
    const item = record(entry);
    const frequencyIndex = finiteNumber(item?.frequency_index);
    const fieldResourceId = stringValue(item?.field_resource_id);
    const payloadPath = stringValue(item?.payload_path);
    if (frequencyIndex == null || !Number.isInteger(frequencyIndex)) return [];
    if (!fieldResourceId) return [];
    return [
      {
        fieldResourceId,
        frequencyIndex,
        ...(payloadPath ? { payloadPath } : {}),
      },
    ];
  });
}

function artifactStatus(
  resource: Pick<FrequencyDomainJsonArtifactLike, "status"> | null | undefined,
): ResourceStatus {
  return resource?.status === "ready" ? "ready" : "stale";
}

function calculationModeFromStageKind(stageKind: string | null): string | null {
  if (stageKind === "frequency_response") return "frequency_response";
  if (stageKind === "eigenmodes") return "free_modes";
  return null;
}

function normalizeCalculationMode(rawMode: string | null): FrequencyDomainCalculationMode {
  switch (rawMode) {
    case "dispersion":
    case "dispersion_modal":
      return "dispersion_modal";
    case "fmr":
    case "fmr_modal":
      return "fmr_modal";
    case "frequency_response":
      return "frequency_response";
    case "fmr_response":
      return "fmr_response";
    case "fmr_modal_driven":
      return "fmr_modal_driven";
    case "response_map":
      return "response_map";
    case "free_modes":
    default:
      return "free_modes";
  }
}

/**
 * Narrow the JSON artifact payload at the domain boundary. Stable `mode_id`
 * values use their per-sample rank for display; raw solver indexes remain
 * compatibility metadata for artifact lookup and selection identity.
 */
export function readEigenSpectrumPayload(
  payload: unknown,
): EigenSpectrumPayloadModel | null {
  const root = record(payload);
  if (!root) return null;
  const rows = spectrumRows(payload);
  if (rows.length === 0 && !("modes" in root) && !("samples" in root)) {
    return null;
  }

  const sampleRanks = new Map<number, number>();
  const modes = rows.flatMap((row, rowIndex) => {
    const item = record(row);
    if (!item) return [];
    const sampleIndex = finiteInteger(item.sample_index ?? item.sampleIndex);
    const rawModeIndex = finiteInteger(
      item.raw_mode_index ??
        item.mode_index ??
        item.rawModeIndex ??
        item.modeIndex,
      rowIndex,
    );
    const modeId = stringValue(item.mode_id ?? item.modeId ?? item.id);
    const sampleId = stringValue(item.sample_id ?? item.sampleId);
    const displayModeIndex = sampleRanks.get(sampleIndex) ?? 0;
    sampleRanks.set(sampleIndex, displayModeIndex + 1);
    const modeFieldId = stringValue(item.mode_field_id ?? item.modeFieldId);
    const rawModeFieldResourceKey = stringValue(
      item.mode_field_resource_key ?? item.modeFieldResourceKey,
    ) ?? (
      booleanValue(item.mode_field_available ?? item.modeFieldAvailable) !== false && modeFieldId
        ? fieldVectorResourceKey(modeFieldId)
        : null
    );
    const modeFieldAvailable = parsedModeFieldAvailability(
      item,
      modeFieldId,
      rawModeFieldResourceKey,
    );
    const residualRelativeL2 = nonnegativeFiniteNumber(
      item.residual_relative_l2 ?? item.residualRelativeL2,
    );
    const modeHybridizationIndex = finiteNumber(
      item.mode_hybridization_index ??
        item.modeHybridizationIndex ??
        item.chi_ph,
    );
    return [{
      branchId: stringValue(item.branch_id ?? item.branchId) ??
        (typeof item.branch_id === "number" && Number.isSafeInteger(item.branch_id) ? String(item.branch_id) : null),
      dampingRateHz: finiteModalScalar(item.damping_rate_hz ?? item.dampingRateHz),
      displayModeIndex: root.solver_model === "fdm_bdmm"
        ? finiteInteger(item.mode_index, displayModeIndex)
        : modeId == null ? rawModeIndex : displayModeIndex,
      frequencyHz: finiteModalScalar(
        item.frequency_hz ??
          item.frequency_real_hz ??
          item.frequencyHz ??
          item.frequencyRealHz ??
          item.f_hz,
      ),
      imaginaryFrequencyHz: finiteModalScalar(
        item.frequency_imag_hz ??
          item.frequencyImagHz ??
          item.imag_frequency_hz ??
          item.imaginary_frequency_hz,
      ),
      modeFieldId,
      modeFieldAvailable,
      modeFieldResourceKey: modeFieldAvailable ? rawModeFieldResourceKey : null,
      ...(modeHybridizationIndex != null ? { modeHybridizationIndex } : {}),
      modeId,
      rawModeIndex,
      residualNorm: finiteNumber(item.residual_norm ?? item.relative_residual_norm),
      ...(residualRelativeL2 != null ? { residualRelativeL2 } : {}),
      sampleIndex,
      sampleId,
      tangentLeakageMax: finiteNumber(
        item.tangent_leakage_max ?? item.tangentLeakageMax,
      ),
    } satisfies EigenSpectrumPayloadMode];
  });

  return { modes };
}

// Builders below are called from many inspector, explorer and summary hooks
// for the same resource revision (19 spectrum, 7 dispersion and 8 branch call
// sites). Results are cached per resource object and reused only while every
// own field of that resource still holds the same reference, so an in-place
// mutation of a resource invalidates its entry. Cached results are shared and
// must be treated as read-only by callers.
interface ResourceMemoEntry<T> {
  snapshot: readonly (readonly [string, unknown])[];
  value: T;
}

const NULL_MEMO_KEY: object = Object.freeze({});

function resourceSnapshot(resource: object): (readonly [string, unknown])[] {
  return Object.keys(resource).map(
    (key) => [key, (resource as Record<string, unknown>)[key]] as const,
  );
}

function resourceSnapshotMatches(
  resource: object,
  snapshot: readonly (readonly [string, unknown])[],
): boolean {
  if (Object.keys(resource).length !== snapshot.length) return false;
  return snapshot.every(
    ([key, value]) =>
      Object.is((resource as Record<string, unknown>)[key], value),
  );
}

function memoizeByResource<R extends object, T>(
  cache: WeakMap<object, ResourceMemoEntry<T>>,
  resource: R,
  compute: () => T,
): T {
  const cached = cache.get(resource);
  if (cached && resourceSnapshotMatches(resource, cached.snapshot)) {
    return cached.value;
  }
  const value = compute();
  cache.set(resource, { snapshot: resourceSnapshot(resource), value });
  return value;
}

interface ResourcePairMemoEntry<T> extends ResourceMemoEntry<T> {
  secondarySnapshot: readonly (readonly [string, unknown])[] | null;
}

function memoizeByResourcePair<A extends object, B extends object, T>(
  cache: WeakMap<object, WeakMap<object, ResourcePairMemoEntry<T>>>,
  primary: A,
  secondary: B | null | undefined,
  compute: () => T,
): T {
  let inner = cache.get(primary);
  if (!inner) {
    inner = new WeakMap();
    cache.set(primary, inner);
  }
  const secondaryKey = secondary ?? NULL_MEMO_KEY;
  const cached = inner.get(secondaryKey);
  if (
    cached &&
    resourceSnapshotMatches(primary, cached.snapshot) &&
    (secondary == null ||
      (cached.secondarySnapshot != null &&
        resourceSnapshotMatches(secondary, cached.secondarySnapshot)))
  ) {
    return cached.value;
  }
  const value = compute();
  inner.set(secondaryKey, {
    snapshot: resourceSnapshot(primary),
    secondarySnapshot: secondary != null ? resourceSnapshot(secondary) : null,
    value,
  });
  return value;
}

const eigenSpectrumChartModelCache = new WeakMap<
  object,
  ResourceMemoEntry<FrequencyDomainChartBuildResult<EigenSpectrumPoint>>
>();

export function buildEigenSpectrumChartModel(
  resource: FrequencyDomainJsonArtifactLike | null | undefined,
): FrequencyDomainChartBuildResult<EigenSpectrumPoint> {
  if (resource == null) return computeEigenSpectrumChartModel(resource);
  return memoizeByResource(eigenSpectrumChartModelCache, resource, () =>
    computeEigenSpectrumChartModel(resource),
  );
}

function computeEigenSpectrumChartModel(
  resource: FrequencyDomainJsonArtifactLike | null | undefined,
): FrequencyDomainChartBuildResult<EigenSpectrumPoint> {
  const payload = readEigenSpectrumPayload(resource?.payload);
  const points: EigenSpectrumPoint[] = [];
  let droppedPointCount = 0;

  for (const mode of payload?.modes ?? []) {
    if (mode.frequencyHz == null) {
      droppedPointCount += 1;
      continue;
    }
    points.push({
      branchId: mode.branchId,
      dampingRateHz: mode.dampingRateHz,
      displayModeIndex: mode.displayModeIndex,
      frequencyHz: mode.frequencyHz,
      imaginaryFrequencyHz: mode.imaginaryFrequencyHz,
      modeFieldId: mode.modeFieldId,
      modeFieldAvailable: mode.modeFieldAvailable,
      modeFieldResourceKey: mode.modeFieldResourceKey,
      ...(mode.modeHybridizationIndex !== undefined
        ? { modeHybridizationIndex: mode.modeHybridizationIndex }
        : {}),
      modeId: mode.modeId,
      rawModeIndex: mode.rawModeIndex,
      residualNorm: mode.residualNorm,
      ...(mode.residualRelativeL2 !== undefined
        ? { residualRelativeL2: mode.residualRelativeL2 }
        : {}),
      sampleIndex: mode.sampleIndex,
      sampleId: mode.sampleId,
      tangentLeakageMax: mode.tangentLeakageMax,
    });
  }

  const frequencyScale = frequencyChartScale(
    points.map((point) => point.frequencyHz),
  );

  return {
    dataSourceVersion: "unknown",
    diagnostics: [],
    droppedPointCount,
    points,
    series: [
      {
        id: "analysis.frequency-domain:eigen:spectrum:frequency",
        label: "Eigen frequency",
        points: points.map((point, rowIndex) => ({
          rowIndex,
          x: point.displayModeIndex,
          y: point.frequencyHz / frequencyScale.divisor,
        })),
        quantity: "frequency",
        source: {
          kind: "analysis.frequency_domain",
          resourceKey: FREQUENCY_DOMAIN_EIGEN_SPECTRUM_RESOURCE_KEY,
          tableId: "frequency-domain:eigen-spectrum",
        },
        status: artifactStatus(resource),
        unit: frequencyScale.unit,
        xUnit: "1",
      },
    ],
  };
}

export function buildEigenModeSelectionRef(
  point: EigenSpectrumPoint,
  context: FrequencyDomainSelectionContext = {},
): SelectionRef {
  const fieldAvailable = eigenModeFieldAvailable(point);
  return cleanFrequencyDomainSelectionRef({
    analysisRunId: context.analysisRunId ?? undefined,
    analysisStageId: context.analysisStageId ?? undefined,
    artifactRevision: context.artifactRevision == null
      ? undefined
      : String(context.artifactRevision),
    datasetId: context.datasetId ?? undefined,
    datasetRevision: context.datasetRevision ?? undefined,
    artifactPath: context.artifactPath ?? undefined,
    branchId: point.branchId ?? undefined,
    calculationMode: context.calculationMode ?? "free_modes",
    fieldId: fieldAvailable ? point.modeFieldId ?? undefined : undefined,
    frequencyHz: point.frequencyHz,
    equilibriumId: context.equilibriumId ?? undefined,
    kContextKind: context.kContextKind ?? undefined,
    kind: "results.eigen.mode",
    modeId: point.modeId ?? undefined,
    modeIndex: point.rawModeIndex,
    nodeId: context.nodeId ?? frequencyDomainModeNodeId(point),
    resourceRef: fieldAvailable
      ? context.resourceRef ?? point.modeFieldResourceKey ?? undefined
      : undefined,
    representation: context.representation ?? undefined,
    sampleId: point.sampleId ?? undefined,
    sampleIndex: point.sampleIndex,
    source: context.source ?? "eigen-mode",
    studyProduct: context.studyProduct ?? undefined,
    type: "frequency-domain",
    wavevectorKf: context.wavevectorKf ?? undefined,
  });
}

const eigenDispersionChartModelCache = new WeakMap<
  object,
  WeakMap<object, ResourcePairMemoEntry<FrequencyDomainChartBuildResult<EigenDispersionPoint>>>
>();

export function buildEigenDispersionChartModel(
  resource: FrequencyDomainTextArtifactLike | null | undefined,
  branchesModel?: EigenBranchesModel | null,
): FrequencyDomainChartBuildResult<EigenDispersionPoint> {
  if (resource == null) {
    return computeEigenDispersionChartModel(resource, branchesModel);
  }
  return memoizeByResourcePair(
    eigenDispersionChartModelCache,
    resource,
    branchesModel,
    () => computeEigenDispersionChartModel(resource, branchesModel),
  );
}

function computeEigenDispersionChartModel(
  resource: FrequencyDomainTextArtifactLike | null | undefined,
  branchesModel?: EigenBranchesModel | null,
): FrequencyDomainChartBuildResult<EigenDispersionPoint> {
  const parsed = parseDispersionCsv(resource?.text ?? "");
  const diagnostics: string[] = [];
  const pointsWithPathMetadata = applyDispersionPathMetadata(
    parsed.points,
    resource?.path_metadata,
  );
  const sharesBranchOwnership = resource != null && branchesModel != null &&
    eigenArtifactsShareOwnership(branchesModel.artifactOwnership, resource);
  const points = applyBranchIdentityFromBranches(
    pointsWithPathMetadata,
    sharesBranchOwnership ? branchesModel.branches : [],
  );
  if (branchesModel && !sharesBranchOwnership) {
    diagnostics.push("branch labels omitted: artifact ownership is missing or mismatched");
  }
  const branchIds = new Set(points.map((point) => point.branchId ?? "raw"));
  const frequencyScale = frequencyChartScale([
    ...points.map((point) => point.frequencyHz),
    ...points.flatMap((point) =>
      point.analyticFrequencyHz == null ? [] : [point.analyticFrequencyHz],
    ),
  ]);
  const source = {
    kind: "analysis.frequency_domain" as const,
    resourceKey: FREQUENCY_DOMAIN_EIGEN_DISPERSION_RESOURCE_KEY,
    tableId: "frequency-domain:eigen-dispersion",
  };
  const status = resource?.status === "ready" ? "ready" as const : "stale" as const;
  const series = [...branchIds].flatMap((branchId) => {
    const branchLabel = branchId === "raw" ? "Raw modes" : `Branch ${branchId}`;
    const branchPoints = points
      .flatMap((point, rowIndex) =>
        (point.branchId ?? "raw") === branchId ? [{ point, rowIndex }] : [],
      )
      .toSorted((left, right) =>
        left.point.sampleIndex - right.point.sampleIndex ||
        left.point.pathS - right.point.pathS ||
        left.point.rawModeIndex - right.point.rawModeIndex,
      );
    const dispersionSeriesKind: NonNullable<FrequencyDomainChartSeries["kind"]> =
      branchId === "raw" ? "scatter" : "line";
    const numericalSeries = {
      id: `analysis.frequency-domain:eigen:dispersion:${branchId}`,
      kind: dispersionSeriesKind,
      label: branchLabel,
      points: branchPoints.map(({ point, rowIndex }, index) => {
        const previous = branchPoints[index - 1]?.point;
        return {
          ...(previous && point.sampleIndex !== previous.sampleIndex + 1
            ? { breakBefore: true }
            : {}),
          ...(point.sampleLabel ? { label: point.sampleLabel } : {}),
          ...(point.linewidthHz != null ? { linewidthHz: point.linewidthHz } : {}),
          ...(point.modeHybridizationIndex != null
            ? { modeHybridizationIndex: point.modeHybridizationIndex }
            : {}),
          rowIndex,
          x: point.pathS,
          y: point.frequencyHz / frequencyScale.divisor,
        };
      }),
      quantity: "frequency",
      source,
      status,
      unit: frequencyScale.unit,
      xUnit: "rad/m",
    };
    const analyticBranchPoints = branchPoints.filter(
      ({ point }) => point.analyticFrequencyHz != null,
    );
    const analyticPoints = analyticBranchPoints.map(({ point, rowIndex }, index) => {
      const previous = analyticBranchPoints[index - 1]?.point;
      return {
        ...(previous && point.sampleIndex !== previous.sampleIndex + 1
          ? { breakBefore: true }
          : {}),
        ...(point.sampleLabel ? { label: point.sampleLabel } : {}),
        rowIndex,
        x: point.pathS,
        y: point.analyticFrequencyHz! / frequencyScale.divisor,
      };
    });
    if (analyticPoints.length === 0) return [numericalSeries];
    return [
      numericalSeries,
      {
        id: `analysis.frequency-domain:eigen:dispersion:${branchId}:analytic`,
        kind: dispersionSeriesKind,
        label: `${branchLabel} analytic`,
        points: analyticPoints,
        quantity: "analytic_frequency",
        source,
        status,
        unit: frequencyScale.unit,
        xUnit: "rad/m",
      },
    ];
  });
  return {
    dataSourceVersion: "unknown",
    diagnostics,
    droppedPointCount: parsed.droppedPointCount,
    points,
    series,
  };
}

export function buildEigenDispersionPointSelectionRef(
  point: EigenDispersionPoint,
  context: FrequencyDomainSelectionContext = {},
): SelectionRef {
  const fieldAvailable = eigenModeFieldAvailable(point);
  const identity = {
    artifactRevision: context.artifactRevision == null
      ? undefined
      : String(context.artifactRevision),
    datasetId: context.datasetId ?? undefined,
    datasetRevision: context.datasetRevision ?? undefined,
    equilibriumId: context.equilibriumId ?? undefined,
    kContextKind: context.kContextKind ?? undefined,
    kPathCoordinateRadPerM: point.pathS,
    modeId: point.modeId ?? undefined,
    representation: context.representation ?? undefined,
    sampleId: point.sampleId ?? undefined,
    source: context.source ?? undefined,
    studyProduct: context.studyProduct ?? undefined,
    // The clicked row wins over a previous selection's wavevector.
    wavevectorKf: point.wavevectorKf ?? context.wavevectorKf ?? undefined,
  };
  if (fieldAvailable && point.modeFieldId && point.modeFieldResourceKey) {
    return cleanFrequencyDomainSelectionRef({
      ...identity,
      analysisRunId: context.analysisRunId ?? undefined,
      analysisStageId: context.analysisStageId ?? undefined,
      artifactPath: context.artifactPath ?? undefined,
      branchId: point.branchId ?? undefined,
      calculationMode: context.calculationMode ?? "dispersion_modal",
      fieldId: point.modeFieldId,
      kind: "results.eigen.mode",
      modeIndex: point.rawModeIndex,
      nodeId: context.nodeId ?? frequencyDomainDispersionPointNodeId(point),
      resourceRef: point.modeFieldResourceKey,
      sampleIndex: point.sampleIndex,
      type: "frequency-domain",
    });
  }
  return cleanFrequencyDomainSelectionRef({
    ...identity,
    analysisRunId: context.analysisRunId ?? undefined,
    analysisStageId: context.analysisStageId ?? undefined,
    artifactPath: context.artifactPath ?? undefined,
    branchId: point.branchId ?? undefined,
    calculationMode: context.calculationMode ?? "dispersion_modal",
    kind: "results.eigen.dispersion",
    modeIndex: point.rawModeIndex,
    nodeId: context.nodeId ?? frequencyDomainDispersionPointNodeId(point),
    resourceRef: context.resourceRef ?? FREQUENCY_DOMAIN_EIGEN_DISPERSION_RESOURCE_KEY,
    sampleIndex: point.sampleIndex,
    type: "frequency-domain",
  });
}

export function buildEigenBranchSelectionRef(
  branch: EigenBranch,
  context: FrequencyDomainSelectionContext = {},
): SelectionRef {
  return cleanFrequencyDomainSelectionRef({
    analysisRunId: context.analysisRunId ?? undefined,
    analysisStageId: context.analysisStageId ?? undefined,
    artifactPath: context.artifactPath ?? undefined,
    branchId: branch.branchId,
    calculationMode: context.calculationMode ?? "dispersion_modal",
    kind: "results.eigen.branch",
    nodeId: context.nodeId ?? frequencyDomainBranchNodeId(branch),
    resourceRef:
      context.resourceRef ?? ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
    type: "frequency-domain",
  });
}

export function buildEigenBranchPointModeSelectionRef(
  branchId: string,
  point: EigenBranchPoint,
  context: FrequencyDomainSelectionContext = {},
): SelectionRef {
  const fieldAvailable = eigenModeFieldAvailable(point);
  return cleanFrequencyDomainSelectionRef({
    analysisRunId: context.analysisRunId ?? undefined,
    analysisStageId: context.analysisStageId ?? undefined,
    artifactPath: context.artifactPath ?? undefined,
    artifactRevision: context.artifactRevision == null
      ? undefined
      : String(context.artifactRevision),
    datasetId: context.datasetId ?? undefined,
    datasetRevision: context.datasetRevision ?? undefined,
    branchId,
    calculationMode: context.calculationMode ?? "dispersion_modal",
    fieldId: fieldAvailable ? point.modeFieldId ?? undefined : undefined,
    frequencyHz: point.frequencyRealHz,
    equilibriumId: context.equilibriumId ?? undefined,
    kContextKind: context.kContextKind ?? undefined,
    kind: "results.eigen.mode",
    kPathCoordinateRadPerM: point.pathS ?? undefined,
    modeIndex: point.rawModeIndex,
    nodeId: context.nodeId ?? frequencyDomainBranchPointModeNodeId(point),
    normalization: context.normalization ?? undefined,
    representation: context.representation ?? undefined,
    resourceRef: fieldAvailable
      ? context.resourceRef ??
        point.modeFieldResourceKey ?? undefined
      : undefined,
    modeId: point.modeId ?? undefined,
    sampleId: point.sampleId ?? undefined,
    sampleIndex: point.sampleIndex,
    source: context.source ?? "eigen-mode",
    studyProduct: context.studyProduct ?? undefined,
    type: "frequency-domain",
    wavevectorKf: point.wavevectorKf ?? context.wavevectorKf ?? undefined,
  });
}

export function buildEigenBranchDetailChartModel(
  branch: EigenBranch | null | undefined,
): EigenBranchDetailChartModel {
  const points = (branch?.points ?? []).toSorted(
    (left, right) =>
      left.sampleIndex - right.sampleIndex ||
      left.rawModeIndex - right.rawModeIndex,
  );
  const frequencySeries = points.map((point) => ({
    label: `sample ${point.sampleIndex} mode ${point.rawModeIndex}`,
    sampleIndex: point.sampleIndex,
    valueHz: point.frequencyRealHz,
  }));
  const overlapSeries = points.flatMap((point) =>
    point.overlapPrev != null
      ? [{
      label: `sample ${point.sampleIndex} mode ${point.rawModeIndex}`,
      sampleIndex: point.sampleIndex,
      value: point.overlapPrev!,
        }]
      : [],
  );

  return {
    frequencyRangeHz: minMax(frequencySeries.map((point) => point.valueHz)),
    frequencySeries,
    overlapSeries,
    sampleRange: minMax(points.map((point) => point.sampleIndex)),
  };
}

function eigenArtifactsShareOwnership(
  branches: (FrequencyDomainArtifactOwnershipLike & { status: string }) | null | undefined,
  dispersion: FrequencyDomainTextArtifactLike,
): boolean {
  if (branches?.status !== "ready" || dispersion.status !== "ready") return false;
  if (
    branches.generation_status !== "member_verified_owner_bound" ||
    dispersion.generation_status !== "member_verified_owner_bound"
  ) return false;
  const branchGenerationId = stringValue(branches.generation_id);
  const dispersionGenerationId = stringValue(dispersion.generation_id);
  if (
    !branchGenerationId?.trim() ||
    !dispersionGenerationId?.trim() ||
    branchGenerationId !== dispersionGenerationId
  ) return false;
  for (const key of ["session_id", "run_id", "artifact_set_id"] as const) {
    const branchValue = stringValue(branches[key]);
    const dispersionValue = stringValue(dispersion[key]);
    if (!branchValue || branchValue === "current" || branchValue !== dispersionValue) return false;
  }
  // The shared verified generation belongs to this run-level artifact set.
  // Optional stage and mesh identities must still agree when either is present.
  for (const key of ["stage_id", "mesh_generation_id"] as const) {
    if (stringValue(branches[key]) !== stringValue(dispersion[key])) return false;
  }
  return true;
}

const eigenBranchesModelCache = new WeakMap<
  object,
  WeakMap<object, ResourcePairMemoEntry<EigenBranchesModel>>
>();

export function buildEigenBranchesModel(
  resource: FrequencyDomainJsonArtifactLike | null | undefined,
  dispersionResource?: FrequencyDomainTextArtifactLike | null,
): EigenBranchesModel {
  if (resource == null) {
    return computeEigenBranchesModel(resource, dispersionResource);
  }
  return memoizeByResourcePair(
    eigenBranchesModelCache,
    resource,
    dispersionResource,
    () => computeEigenBranchesModel(resource, dispersionResource),
  );
}

function computeEigenBranchesModel(
  resource: FrequencyDomainJsonArtifactLike | null | undefined,
  dispersionResource?: FrequencyDomainTextArtifactLike | null,
): EigenBranchesModel {
  const root = record(resource?.payload);
  const branches: EigenBranch[] = [];
  const diagnostics: string[] = [];
  let droppedBranchCount = 0;
  let droppedPointCount = 0;
  const dispersionPointByIdentity = new Map<string, EigenDispersionPoint>();
  if (dispersionResource && eigenArtifactsShareOwnership(resource, dispersionResource)) {
    const dispersionPoints = applyDispersionPathMetadata(
      parseDispersionCsv(dispersionResource.text ?? "").points,
      dispersionResource.path_metadata,
    );
    for (const point of dispersionPoints) {
      dispersionPointByIdentity.set(
        dispersionPointIdentityKey(point.sampleIndex, point.rawModeIndex),
        point,
      );
    }
  }

  if (dispersionResource && !eigenArtifactsShareOwnership(resource, dispersionResource)) {
    diagnostics.push("dispersion enrichment omitted: artifact ownership is missing or mismatched");
  }

  array(root?.branches ?? record(root?.payload)?.branches).forEach((entry) => {
    const branch = record(entry);
    const branchIdValue = branch?.branch_id ?? branch?.branchId;
    const branchId =
      typeof branchIdValue === "number"
        ? String(branchIdValue)
        : stringValue(branchIdValue);
    if (!branchId) {
      droppedBranchCount += 1;
      return;
    }
    const points: EigenBranchPoint[] = [];
    array(branch?.points).forEach((pointEntry) => {
      const point = record(pointEntry);
      const frequencyRealHz = finiteNumber(
        point?.frequency_real_hz ?? point?.frequencyRealHz ?? point?.frequency_hz,
      );
      if (frequencyRealHz == null) {
        droppedPointCount += 1;
        return;
      }
      const modeFieldId = stringValue(point?.mode_field_id ?? point?.modeFieldId);
      const rawModeFieldResourceKey = stringValue(
        point?.mode_field_resource_key ?? point?.modeFieldResourceKey,
      ) ?? (modeFieldId ? fieldVectorResourceKey(modeFieldId) : null);
      const modeFieldAvailable = parsedModeFieldAvailability(
        point ?? {},
        modeFieldId,
        rawModeFieldResourceKey,
      );
      const rawModeIndex = finiteInteger(
        point?.raw_mode_index ?? point?.rawModeIndex ?? point?.mode_index,
      );
      const sampleIndex = finiteInteger(point?.sample_index ?? point?.sampleIndex);
      const dispersionPoint = dispersionPointByIdentity.get(
        dispersionPointIdentityKey(sampleIndex, rawModeIndex),
      );
      const explicitWavevector =
        finiteVector3(
          point?.wavevector_kf ??
            point?.wavevectorKf ??
            point?.k_vector_rad_per_m ??
            point?.k_vector,
        ) ??
        finiteVector3([
          point?.kx_rad_per_m ?? point?.kx,
          point?.ky_rad_per_m ?? point?.ky,
          point?.kz_rad_per_m ?? point?.kz,
        ]);
      const pathS = finiteNumber(
        point?.path_s_rad_per_m ?? point?.pathS ?? point?.path_s,
      ) ?? dispersionPoint?.pathS;
      const modeHybridizationIndex =
        finiteNumber(
          point?.mode_hybridization_index ??
            point?.modeHybridizationIndex ??
            point?.chi_ph,
        ) ?? dispersionPoint?.modeHybridizationIndex;
      points.push({
        frequencyImagHz: finiteNumber(
          point?.frequency_imag_hz ?? point?.frequencyImagHz,
        ),
        frequencyRealHz,
        modeId: stringValue(point?.mode_id ?? point?.modeId),
        modeFieldId,
        modeFieldAvailable,
        modeFieldResourceKey: modeFieldAvailable ? rawModeFieldResourceKey : null,
        ...(modeHybridizationIndex != null ? { modeHybridizationIndex } : {}),
        overlapPrev: finiteNumber(point?.overlap_prev ?? point?.overlapPrev),
        ...(pathS != null ? { pathS } : {}),
        rawModeIndex,
        residualNorm: finiteNumber(point?.residual_norm ?? point?.residualNorm),
        sampleId: stringValue(point?.sample_id ?? point?.sampleId),
        sampleIndex,
        trackingConfidence: finiteNumber(
          point?.tracking_confidence ?? point?.trackingConfidence,
        ),
        ...((explicitWavevector ?? dispersionPoint?.wavevectorKf)
          ? { wavevectorKf: explicitWavevector ?? dispersionPoint?.wavevectorKf }
          : {}),
      });
    });

    const overlapValues = points.flatMap((point) =>
      point.overlapPrev == null ? [] : [point.overlapPrev],
    );
    const gapSummary = branchSampleGapSummary(points);

    branches.push({
      branchId,
      frequencyMaxHz: minMax(points.map((point) => point.frequencyRealHz)).max,
      frequencyMinHz: minMax(points.map((point) => point.frequencyRealHz)).min,
      label: stringValue(branch?.label),
      overlapPrevMean:
        overlapValues.length > 0
          ? overlapValues.reduce((sum, value) => sum + value, 0) /
            overlapValues.length
          : null,
      overlapPrevMin: minMax(overlapValues).min,
      points,
      sampleGapCount: gapSummary.count,
      sampleGapMax: gapSummary.max,
      sampleMax: minMax(points.map((point) => point.sampleIndex)).max,
      sampleMin: minMax(points.map((point) => point.sampleIndex)).min,
      trackingConfidenceMin: minMax(
        points.flatMap((point) =>
          point.trackingConfidence == null ? [] : [point.trackingConfidence],
        ),
      ).min,
      warnings: gapSummary.warnings,
    });
  });

  if (resource?.status === "ready" && !root) {
    diagnostics.push("branches.v2 artifact is ready but has no JSON payload");
  }

  return {
    artifactOwnership: resource ? {
      artifact_set_id: resource.artifact_set_id,
      session_id: resource.session_id,
      run_id: resource.run_id,
      stage_id: resource.stage_id,
      mesh_generation_id: resource.mesh_generation_id,
      generation_id: resource.generation_id,
      generation_status: resource.generation_status,
      status: resource.status,
    } : undefined,
    branches, diagnostics, droppedBranchCount, droppedPointCount,
  };
}

export interface BuildFrequencyResponseChartOptions {
  /** Include separate chi'(f) (`susceptibility-real`) and chi''(f) (`susceptibility-imag`) series alongside `susceptibility-max-abs`. */
  includeComplexSusceptibilitySeries?: boolean;
}

export function buildFrequencyResponseChartModel(
  resource: FrequencyDomainJsonArtifactLike | null | undefined,
  manifestPayload?: unknown,
  options: BuildFrequencyResponseChartOptions = {},
): FrequencyDomainChartBuildResult<FrequencyResponsePoint> {
  const dataSourceVersion = responseDataSourceVersion(resource);
  const diagnostics: string[] = [];
  const responseFieldResources = new Map(
    responseFieldResourcesFromManifest(manifestPayload).map((entry) => [
      entry.frequencyIndex,
      entry.fieldResourceId,
    ]),
  );
  const rows = responseRows(resource?.payload);
  const points: FrequencyResponsePoint[] = [];
  let droppedPointCount = 0;

  if (dataSourceVersion === "response.v2" && resource?.payload && rows.length === 0) {
    diagnostics.push("response.v2 artifact is present but contains no readable points");
  }

  rows.forEach((row, rowIndex) => {
    const item = record(row);
    const frequencyHz = finiteNumber(item?.frequency_hz ?? item?.frequencyHz);
    if (frequencyHz == null) {
      droppedPointCount += 1;
      return;
    }
    const frequencyIndex =
      finiteNumber(item?.frequency_index ?? item?.frequencyIndex) ??
      (dataSourceVersion === "response.v2" ? rowIndex : null);
    const rawSusceptibility =
      item?.susceptibility_real != null || item?.susceptibility_imag != null
        ? { real: item.susceptibility_real, imag: item.susceptibility_imag }
        : item?.susceptibility ?? item?.susceptibility_tensor ?? item?.susceptibilityTensor;
    const parsedSusceptibility = susceptibilityValues(rawSusceptibility);
    const residualAbsoluteL2 = nonnegativeFiniteNumber(
      item?.residual_l2_norm ?? item?.residualAbsoluteL2,
    );
    const residualRelativeL2 = nonnegativeFiniteNumber(
      item?.relative_residual_l2_norm ?? item?.residualRelativeL2,
    );
    points.push({
      absorbedPowerDensity: finiteNumber(
        item?.absorbed_power_density ?? item?.absorbedPowerDensity,
      ),
      amplitude: finiteNumber(
        item?.amplitude ?? item?.response_amplitude ?? item?.max_response_amplitude,
      ),
      fieldId:
        (frequencyIndex == null
          ? null
          : responseFieldResources.get(frequencyIndex)) ??
        stringValue(item?.field_id ?? item?.fieldId),
      frequencyIndex,
      frequencyHz,
      observableId: stringValue(item?.observable_id ?? item?.observableId) ?? "response",
      phaseRad: finiteNumber(item?.phase_rad ?? item?.phaseRad ?? item?.response_phase),
      residualNorm: finiteNumber(item?.residual_norm ?? item?.relative_residual_norm),
      ...(residualAbsoluteL2 != null ? { residualAbsoluteL2 } : {}),
      ...(residualRelativeL2 != null ? { residualRelativeL2 } : {}),
      susceptibility: parsedSusceptibility.abs.length ? parsedSusceptibility.abs : null,
      ...(parsedSusceptibility.real.length
        ? {
            susceptibilityReal: parsedSusceptibility.real,
            susceptibilityImag: parsedSusceptibility.imag,
            susceptibilityAbs: parsedSusceptibility.abs,
          }
        : {}),
      overlap: finiteNumber(item?.overlap_score ?? item?.overlapScore ?? item?.overlap),
    });
  });

  const frequencyScale = frequencyChartScale(
    points.map((point) => point.frequencyHz),
  );

  const amplitudeUnit = responseObservableUnit(
    points,
    manifestPayload,
    ["response_amplitude", "drive_projected_response"],
    "amplitude",
    (point) => point.amplitude,
    diagnostics,
  );
  const absorbedPowerDensityUnit = responseObservableUnit(
    points,
    manifestPayload,
    ["absorbed_power"],
    "absorbed power density",
    (point) => point.absorbedPowerDensity,
    diagnostics,
  );
  const susceptibilityUnit = responseObservableUnit(
    points,
    manifestPayload,
    ["susceptibility"],
    "susceptibility",
    (point) => maxAbsSusceptibility(point.susceptibility),
    diagnostics,
  );

  const seriesList: FrequencyDomainChartSeries[] = [
    responseSeries(
      points,
      resource,
      frequencyScale,
      "amplitude",
      "Amplitude",
      amplitudeUnit,
      (point) => point.amplitude,
    ),
    responseSeries(
      points,
      resource,
      frequencyScale,
      "phase",
      "Phase",
      "rad",
      (point) => point.phaseRad,
    ),
    responseSeries(
      points,
      resource,
      frequencyScale,
      "absorbed-power-density",
      "Absorbed power density",
      absorbedPowerDensityUnit,
      (point) => point.absorbedPowerDensity,
    ),
    responseSeries(
      points,
      resource,
      frequencyScale,
      "susceptibility-max-abs",
      "Max |susceptibility|",
      susceptibilityUnit,
      (point) => maxAbsSusceptibility(point.susceptibility),
    ),
  ];

  if (options.includeComplexSusceptibilitySeries) {
    const fixedDominantIndex = selectFixedDominantSusceptibilityIndex(points);
    seriesList.push(
      responseSeries(
        points,
        resource,
        frequencyScale,
        "susceptibility-real",
        "Susceptibility χ′ (Re)",
        susceptibilityUnit,
        (point) => componentAtFixedIndex(point.susceptibilityReal, fixedDominantIndex),
      ),
      responseSeries(
        points,
        resource,
        frequencyScale,
        "susceptibility-imag",
        "Susceptibility χ″ (Im)",
        susceptibilityUnit,
        (point) => componentAtFixedIndex(point.susceptibilityImag, fixedDominantIndex),
      ),
    );
  }

  return {
    dataSourceVersion,
    diagnostics,
    droppedPointCount,
    points,
    series: seriesList.filter((series) => series.points.length > 0),
  };
}

function selectFixedDominantSusceptibilityIndex(
  points: readonly FrequencyResponsePoint[],
): number {
  const energyByIndex: number[] = [];
  for (const point of points) {
    const absArr = point.susceptibilityAbs;
    const reArr = point.susceptibilityReal;
    const imArr = point.susceptibilityImag;
    const count = Math.max(absArr?.length ?? 0, reArr?.length ?? 0, imArr?.length ?? 0);
    for (let k = 0; k < count; k += 1) {
      let magSq = 0;
      if (absArr && k < absArr.length && Number.isFinite(absArr[k]!)) {
        magSq = absArr[k]! * absArr[k]!;
      } else {
        const re = reArr && k < reArr.length && Number.isFinite(reArr[k]!) ? reArr[k]! : 0;
        const im = imArr && k < imArr.length && Number.isFinite(imArr[k]!) ? imArr[k]! : 0;
        magSq = re * re + im * im;
      }
      energyByIndex[k] = (energyByIndex[k] ?? 0) + magSq;
    }
  }
  let bestIdx = 0;
  let bestEnergy = -1;
  for (let k = 0; k < energyByIndex.length; k += 1) {
    const energy = energyByIndex[k] ?? 0;
    if (energy > bestEnergy) {
      bestEnergy = energy;
      bestIdx = k;
    }
  }
  return bestIdx;
}

function componentAtFixedIndex(
  values: readonly number[] | null | undefined,
  fixedIndex: number,
): number | null {
  if (!values || values.length === 0) return null;
  if (fixedIndex >= 0 && fixedIndex < values.length && Number.isFinite(values[fixedIndex]!)) {
    return values[fixedIndex]!;
  }
  return Number.isFinite(values[0]!) ? values[0]! : null;
}

type ResponseObservableKind =
  | "absorbed_power"
  | "drive_projected_response"
  | "response_amplitude"
  | "susceptibility";

function responseObservableUnit(
  points: readonly FrequencyResponsePoint[],
  manifestPayload: unknown,
  kinds: readonly ResponseObservableKind[],
  label: string,
  selector: (point: FrequencyResponsePoint) => number | null,
  diagnostics: string[],
): string {
  if (!points.some((point) => selector(point) != null)) return NOT_PUBLISHED_UNIT;
  if (manifestPayload == null) return NOT_PUBLISHED_UNIT;

  const observableKinds = new Set(kinds);
  const observables = typedObservableEvidence(record(manifestPayload)?.observables)
    .filter((observable) => observableKinds.has(observable.kind as ResponseObservableKind));
  const units = new Set(observables.map((observable) => observable.unit));
  if (units.size === 1) return [...units][0]!;

  const pointObservableIds = new Set<string>();
  for (const point of points) {
    if (selector(point) != null && point.observableId) {
      pointObservableIds.add(point.observableId);
    }
  }
  const matchedUnits = new Set<string>();
  for (const observable of observables) {
    if (pointObservableIds.has(observable.identity)) {
      matchedUnits.add(observable.unit);
    }
  }
  if (matchedUnits.size === 1) return [...matchedUnits][0]!;

  diagnostics.push(
    units.size === 0
      ? `${label} unit is not published in the result manifest`
      : `${label} unit is ambiguous in the result manifest`,
  );
  return NOT_PUBLISHED_UNIT;
}

export function buildFrequencyResponsePointSelectionRef(
  point: FrequencyResponsePoint,
  context: FrequencyDomainSelectionContext = {},
): SelectionRef {
  return cleanFrequencyDomainSelectionRef({
    analysisRunId: context.analysisRunId ?? undefined,
    analysisStageId: context.analysisStageId ?? undefined,
    artifactPath: context.artifactPath ?? undefined,
    calculationMode: context.calculationMode ?? "frequency_response",
    fieldId: point.fieldId ?? undefined,
    frequencyIndex: point.frequencyIndex ?? undefined,
    kind: "results.frequency_response.frequency_point",
    nodeId: context.nodeId ?? frequencyDomainResponsePointNodeId(point),
    observableId: point.observableId,
    resourceRef: context.resourceRef ?? FREQUENCY_DOMAIN_RESPONSE_SWEEP_RESOURCE_KEY,
    type: "frequency-domain",
  });
}

export function buildFmrPeakTableModel({
  manifestPayload,
  responseSweep,
  spectrum,
}: {
  manifestPayload?: unknown;
  responseSweep?: FrequencyDomainJsonArtifactLike | null;
  spectrum?: FrequencyDomainJsonArtifactLike | null;
}): {
  diagnostics: string[];
  peaks: FmrPeakPoint[];
} {
  const diagnostics: string[] = [];
  const modal = buildEigenSpectrumChartModel(spectrum);
  const response = buildFrequencyResponseChartModel(responseSweep, manifestPayload);
  const amplitudeUnit = frequencyResponseSeriesUnit(response, "amplitude");
  const absorbedPowerDensityUnit = frequencyResponseSeriesUnit(
    response,
    "absorbed-power-density",
  );
  const peaks: FmrPeakPoint[] = [
    ...modal.points.map((point) => ({
      absorbedPowerDensity: null,
      amplitude: null,
      amplitudeUnit: NOT_PUBLISHED_UNIT,
      absorbedPowerDensityUnit: NOT_PUBLISHED_UNIT,
      fieldId: eigenModeFieldAvailable(point) ? point.modeFieldId : null,
      fieldResourceKey: eigenModeFieldAvailable(point)
        ? point.modeFieldResourceKey
        : null,
      frequencyHz: point.frequencyHz,
      frequencyPointIndex: null,
      linewidthHz: null,
      modeRef: {
        rawModeIndex: point.rawModeIndex,
        sampleIndex: point.sampleIndex,
      },
      phaseRad: null,
      source: "modal" as const,
      validationStatus: "unavailable" as const,
      overlap: null,
    })),
    ...localResponsePeaks(response.points).map((point) => ({
      absorbedPowerDensity: point.absorbedPowerDensity,
      amplitude: point.amplitude,
      amplitudeUnit,
      absorbedPowerDensityUnit,
      fieldId: point.fieldId,
      fieldResourceKey: point.fieldId ? fieldVectorResourceKey(point.fieldId) : null,
      frequencyHz: point.frequencyHz,
      frequencyPointIndex: point.frequencyIndex,
      linewidthHz: null,
      modeRef: null,
      phaseRad: point.phaseRad,
      source: "driven_response" as const,
      validationStatus: "unavailable" as const,
      overlap: point.overlap,
    })),
  ].sort((left, right) => left.frequencyHz - right.frequencyHz);

  if (modal.droppedPointCount > 0) {
    diagnostics.push(`${modal.droppedPointCount} modal point(s) dropped`);
  }
  if (response.droppedPointCount > 0) {
    diagnostics.push(`${response.droppedPointCount} response point(s) dropped`);
  }
  diagnostics.push(...modal.diagnostics, ...response.diagnostics);

  return { diagnostics, peaks };
}

export function buildFmrModalDrivenComparisonModel({
  manifestPayload,
  responseSweep,
  spectrum,
}: {
  manifestPayload?: unknown;
  responseSweep?: FrequencyDomainJsonArtifactLike | null;
  spectrum?: FrequencyDomainJsonArtifactLike | null;
}): FmrModalDrivenComparisonModel {
  const peakModel = buildFmrPeakTableModel({
    manifestPayload,
    responseSweep,
    spectrum,
  });
  const modalPeaks = peakModel.peaks.filter((peak) => peak.source === "modal");
  const drivenPeaks = peakModel.peaks.filter(
    (peak) => peak.source === "driven_response",
  );

  if (modalPeaks.length === 0 || drivenPeaks.length === 0) {
    return {
      diagnostics: peakModel.diagnostics,
      nearestComparison: null,
      pairs: [],
      readiness:
        modalPeaks.length > 0
          ? "modal-only"
          : drivenPeaks.length > 0
            ? "driven-only"
            : "missing-peaks",
    };
  }

  const pairs = drivenPeaks
    .map((drivenPeak): FmrModalDrivenComparisonPoint => {
      const modalPeak = nearestPeakByFrequency(drivenPeak, modalPeaks);
      return {
        detuningHz: drivenPeak.frequencyHz - modalPeak.frequencyHz,
        drivenPeak,
        modalPeak,
      };
    })
    .sort((left, right) => Math.abs(left.detuningHz) - Math.abs(right.detuningHz));

  return {
    diagnostics: peakModel.diagnostics,
    nearestComparison: pairs[0] ?? null,
    pairs,
    readiness: "modal-and-driven",
  };
}

function cleanFrequencyDomainSelectionRef(
  ref: Extract<SelectionRef, { type: "frequency-domain" }>,
): SelectionRef {
  return Object.fromEntries(
    Object.entries(ref).filter(([, value]) => value !== undefined),
  ) as SelectionRef;
}

function localResponsePeaks(
  points: readonly FrequencyResponsePoint[],
): FrequencyResponsePoint[] {
  const byObservable = new Map<string, FrequencyResponsePoint[]>();
  for (const point of points) {
    if (point.amplitude == null && point.absorbedPowerDensity == null) continue;
    const existing = byObservable.get(point.observableId) ?? [];
    existing.push(point);
    byObservable.set(point.observableId, existing);
  }

  const peaks: FrequencyResponsePoint[] = [];
  for (const observablePoints of byObservable.values()) {
    const sorted = observablePoints.toSorted(
      (left, right) => left.frequencyHz - right.frequencyHz,
    );
    if (sorted.length === 1) {
      peaks.push(sorted[0]!);
      continue;
    }
    for (let index = 1; index < sorted.length - 1; index++) {
      const value = peakMetric(sorted[index]!);
      const previous = peakMetric(sorted[index - 1]!);
      const next = peakMetric(sorted[index + 1]!);
      if (value > previous && value > next) {
        peaks.push(sorted[index]!);
      }
    }
  }
  return peaks;
}

function peakMetric(point: FrequencyResponsePoint): number {
  return point.amplitude ?? point.absorbedPowerDensity ?? -Infinity;
}

function nearestPeakByFrequency(
  drivenPeak: FmrPeakPoint,
  modalPeaks: readonly FmrPeakPoint[],
): FmrPeakPoint {
  return modalPeaks.reduce((best, candidate) =>
    Math.abs(candidate.frequencyHz - drivenPeak.frequencyHz) <
    Math.abs(best.frequencyHz - drivenPeak.frequencyHz)
      ? candidate
      : best,
  );
}

function frequencyDomainModeNodeId(point: EigenSpectrumPoint): string {
  return `results:eigen:sample:${point.sampleIndex}:mode:${point.rawModeIndex}`;
}

function frequencyDomainDispersionPointNodeId(point: EigenDispersionPoint): string {
  return `results:eigen:dispersion:sample:${point.sampleIndex}:mode:${point.rawModeIndex}`;
}

function frequencyDomainBranchNodeId(branch: EigenBranch): string {
  return `results:eigen:branches:branch:${branch.branchId}`;
}

function frequencyDomainBranchPointModeNodeId(point: EigenBranchPoint): string {
  return `results:eigen:sample:${point.sampleIndex}:mode:${point.rawModeIndex}`;
}

function frequencyDomainResponsePointNodeId(point: FrequencyResponsePoint): string {
  const index = point.frequencyIndex ?? Math.round(point.frequencyHz);
  return `results:frequency-response:frequency:${index}`;
}

function branchSampleGapSummary(points: readonly EigenBranchPoint[]): {
  count: number;
  max: number | null;
  warnings: string[];
} {
  const sampleIndices = Array.from(
    new Set(points.map((point) => point.sampleIndex)),
  ).sort((left, right) => left - right);
  let count = 0;
  let max: number | null = null;
  const warnings: string[] = [];

  for (let index = 1; index < sampleIndices.length; index += 1) {
    const previous = sampleIndices[index - 1]!;
    const current = sampleIndices[index]!;
    const missingSamples = current - previous - 1;
    if (missingSamples <= 0) continue;
    count += 1;
    max = max == null ? missingSamples : Math.max(max, missingSamples);
    warnings.push(`sample gap ${missingSamples} between ${previous} and ${current}`);
  }

  return { count, max, warnings };
}

function minMax(values: readonly number[]): { max: number | null; min: number | null } {
  if (values.length === 0) return { max: null, min: null };
  let min = values[0]!;
  let max = values[0]!;
  for (let i = 1; i < values.length; i++) {
    const v = values[i]!;
    if (v < min) min = v;
    if (v > max) max = v;
  }
  return { max, min };
}

function spectrumRows(payload: unknown): unknown[] {
  const root = record(payload);
  if ((root?.solver_model === "fdm_bdmm" || isFemBdmmSpectrum(root)) && Array.isArray(root?.samples)) {
    return sampleModeRows(root.samples);
  }
  const directRows = array(
    root?.modes ??
      root?.spectrum ??
      root?.rows ??
      record(root?.payload)?.modes,
  );
  if (directRows.length > 0) return directRows;
  return sampleModeRows(root?.samples ?? record(root?.payload)?.samples);
}

function sampleModeRows(samplesValue: unknown): unknown[] {
  return array(samplesValue).flatMap((sample, sampleOrdinal) => {
    const sampleRecord = record(sample);
    if (!sampleRecord) return [];
    const sampleIndex = finiteInteger(
      sampleRecord.sample_index ?? sampleRecord.sampleIndex,
      sampleOrdinal,
    );
    return array(sampleRecord.modes).flatMap((mode) => {
      const modeRecord = record(mode);
      if (!modeRecord) return [];
      return [
        {
          ...modeRecord,
          sample_index:
            modeRecord.sample_index ?? modeRecord.sampleIndex ?? sampleIndex,
          sample_id:
            modeRecord.sample_id ??
            modeRecord.sampleId ??
            sampleRecord.sample_id ??
            sampleRecord.sampleId,
        },
      ];
    });
  });
}

function responseRows(payload: unknown): unknown[] {
  const root = record(payload);
  return array(
    root?.points ??
      root?.frequencies ??
      root?.frequency_points ??
      root?.rows ??
      record(root?.payload)?.points,
  );
}

function responseDataSourceVersion(
  resource: FrequencyDomainJsonArtifactLike | null | undefined,
): "unknown" | "response.v1" | "response.v2" {
  const root = record(resource?.payload);
  const schema = stringValue(root?.schema_version);
  const artifactPath = resource?.artifact_path ?? "";
  if (schema === "magnetic_response_sweep.v2" || artifactPath.endsWith(".v2.json")) {
    return "response.v2";
  }
  if (schema === "magnetic_response_sweep.v1" || artifactPath.endsWith(".v1.json")) {
    return "response.v1";
  }
  return "unknown";
}

function applyDispersionPathMetadata(
  points: readonly EigenDispersionPoint[],
  pathMetadata: FrequencyDomainKPathMetadataResource | null | undefined,
): EigenDispersionPoint[] {
  const metadataBySampleIndex = dispersionPathSamplesBySampleIndex(pathMetadata);
  if (metadataBySampleIndex.size === 0) return [...points];
  return points.map((point) => {
    const metadata = metadataBySampleIndex.get(point.sampleIndex);
    if (!metadata) return point;
    const sampleLabel = point.sampleLabel ?? metadata.label;
    const wavevectorKf = point.wavevectorKf ?? metadata.wavevectorKf;
    return sampleLabel || wavevectorKf
      ? {
          ...point,
          ...(sampleLabel ? { sampleLabel } : {}),
          ...(wavevectorKf ? { wavevectorKf } : {}),
        }
      : point;
  });
}

function dispersionPathSamplesBySampleIndex(
  pathMetadata: FrequencyDomainKPathMetadataResource | null | undefined,
): Map<
  number,
  { label?: string; wavevectorKf?: readonly [number, number, number] }
> {
  const sampling = pathMetadata?.sampling;
  if (sampling?.kind !== "path") return new Map();
  const controlPoints = array(sampling?.points).map(record);
  const samplesPerSegment = array(sampling?.samples_per_segment).map(finiteNumber);
  const metadataBySampleIndex = new Map<
    number,
    { label?: string; wavevectorKf?: readonly [number, number, number] }
  >();
  if (
    controlPoints.length === 0 ||
    samplesPerSegment.some(
      (sampleCount) =>
        sampleCount == null ||
        !Number.isSafeInteger(sampleCount) ||
        sampleCount < 0,
    )
  ) {
    return metadataBySampleIndex;
  }

  const firstPoint = controlPoints[0];
  const firstLabel = stringValue(firstPoint?.label);
  const firstWavevector = finiteVector3(firstPoint?.k_vector);
  if (firstLabel || firstWavevector) {
    metadataBySampleIndex.set(0, {
      ...(firstLabel ? { label: firstLabel } : {}),
      ...(firstWavevector ? { wavevectorKf: firstWavevector } : {}),
    });
  }

  let sampleIndex = 0;
  for (let segmentIndex = 0; segmentIndex < samplesPerSegment.length; segmentIndex += 1) {
    const segmentSampleCount = samplesPerSegment[segmentIndex] ?? 0;
    const startWavevector = finiteVector3(controlPoints[segmentIndex]?.k_vector);
    const targetControlPoint = controlPoints[(segmentIndex + 1) % controlPoints.length];
    const targetWavevector = finiteVector3(targetControlPoint?.k_vector);
    for (let offset = 1; offset <= segmentSampleCount; offset += 1) {
      sampleIndex += 1;
      const fraction = segmentSampleCount > 0 ? offset / segmentSampleCount : 0;
      const candidateWavevector = startWavevector && targetWavevector
        ? [
            startWavevector[0] + (targetWavevector[0] - startWavevector[0]) * fraction,
            startWavevector[1] + (targetWavevector[1] - startWavevector[1]) * fraction,
            startWavevector[2] + (targetWavevector[2] - startWavevector[2]) * fraction,
          ] as const
        : null;
      const label = offset === segmentSampleCount
        ? stringValue(targetControlPoint?.label)
        : null;
      const wavevectorKf = candidateWavevector?.every(Number.isFinite)
        ? candidateWavevector
        : null;
      if (label || wavevectorKf) {
        metadataBySampleIndex.set(sampleIndex, {
          ...(label ? { label } : {}),
          ...(wavevectorKf ? { wavevectorKf } : {}),
        });
      }
    }
  }

  return metadataBySampleIndex;
}

function applyBranchIdentityFromBranches(
  points: readonly EigenDispersionPoint[],
  branches: readonly EigenBranch[],
): EigenDispersionPoint[] {
  if (branches.length === 0) return [...points];
  const branchInfoByPoint = new Map<
    string,
    { branchId: string; modeHybridizationIndex?: number | null }
  >();
  for (const branch of branches) {
    for (const point of branch.points) {
      branchInfoByPoint.set(
        dispersionPointIdentityKey(point.sampleIndex, point.rawModeIndex),
        {
          branchId: branch.branchId,
          ...(point.modeHybridizationIndex != null
            ? { modeHybridizationIndex: point.modeHybridizationIndex }
            : {}),
        },
      );
    }
  }
  return points.map((point) => {
    const info = branchInfoByPoint.get(
      dispersionPointIdentityKey(point.sampleIndex, point.rawModeIndex),
    );
    if (!info) return point;
    const branchId = point.branchId ?? info.branchId;
    const modeHybridizationIndex =
      point.modeHybridizationIndex ?? info.modeHybridizationIndex;
    if (
      branchId === point.branchId &&
      modeHybridizationIndex === point.modeHybridizationIndex
    ) {
      return point;
    }
    return {
      ...point,
      branchId,
      ...(modeHybridizationIndex != null ? { modeHybridizationIndex } : {}),
    };
  });
}

function dispersionPointIdentityKey(
  sampleIndex: number,
  rawModeIndex: number,
): string {
  return `${sampleIndex}:${rawModeIndex}`;
}

// Blank optional CSV cells denote missing data, never numerical zero.
function finiteCsvNumber(value: string | undefined): number | null {
  return value == null || value.trim() === "" ? null : finiteNumber(value);
}

type ParsedDispersionCsv = {
  droppedPointCount: number;
  points: EigenDispersionPoint[];
};

// The same dispersion text is parsed by the branch model and the dispersion
// chart model; keep a few recent parses keyed by the text itself. Consumers
// copy or map the returned points and never mutate them in place.
const DISPERSION_CSV_CACHE_LIMIT = 4;
const dispersionCsvCache = new Map<string, ParsedDispersionCsv>();

function parseDispersionCsv(csv: string): ParsedDispersionCsv {
  const cached = dispersionCsvCache.get(csv);
  if (cached) {
    dispersionCsvCache.delete(csv);
    dispersionCsvCache.set(csv, cached);
    return cached;
  }
  const parsed = parseDispersionCsvUncached(csv);
  dispersionCsvCache.set(csv, parsed);
  if (dispersionCsvCache.size > DISPERSION_CSV_CACHE_LIMIT) {
    const oldest = dispersionCsvCache.keys().next().value;
    if (oldest !== undefined) dispersionCsvCache.delete(oldest);
  }
  return parsed;
}

function parseDispersionCsvUncached(csv: string): {
  droppedPointCount: number;
  points: EigenDispersionPoint[];
} {
  const lines: string[] = [];
  for (const line of csv.split(/\r?\n/)) {
    if (line.trim().length > 0) lines.push(line);
  }
  if (lines.length === 0) return { droppedPointCount: 0, points: [] };
  const headers = lines[0]?.split(",").map((item) => item.trim()) ?? [];
  const points: EigenDispersionPoint[] = [];
  let droppedPointCount = 0;

  for (const line of lines.slice(1)) {
    const columns = line.split(",").map((item) => item.trim());
    const row = Object.fromEntries(headers.map((header, index) => [header, columns[index]]));
    const frequencyHz = finiteCsvNumber(row.frequency_hz ?? row.frequencyHz);
    const pathS = finiteCsvNumber(
      row.path_s_rad_per_m ?? row.path_s ?? row.pathS ?? row.k_path_s,
    );
    const sampleIndex = finiteCsvNumber(row.sample_index ?? row.sampleIndex);
    const rawModeIndex = finiteCsvNumber(
      row.raw_mode_index ?? row.mode_index ?? row.rawModeIndex ?? row.modeIndex,
    );
    if (frequencyHz == null || pathS == null || sampleIndex == null ||
        rawModeIndex == null || !Number.isSafeInteger(sampleIndex) ||
        !Number.isSafeInteger(rawModeIndex) || sampleIndex < 0 || rawModeIndex < 0) {
      droppedPointCount += 1;
      continue;
    }
    const sampleId = stringValue(row.sample_id ?? row.sampleId);
    const modeId = stringValue(row.mode_id ?? row.modeId);
    const modeFieldId = stringValue(row.mode_field_id ?? row.modeFieldId);
    const rawModeFieldResourceKey = stringValue(
      row.mode_field_resource_key ?? row.modeFieldResourceKey,
    ) ?? (modeFieldId ? fieldVectorResourceKey(modeFieldId) : null);
    const modeFieldAvailable = parsedModeFieldAvailability(
      row,
      modeFieldId,
      rawModeFieldResourceKey,
    );
    const kx = finiteCsvNumber(row.kx_rad_per_m);
    const ky = finiteCsvNumber(row.ky_rad_per_m);
    const kz = finiteCsvNumber(row.kz_rad_per_m);
    const modeHybridizationIndex = finiteCsvNumber(
      row.mode_hybridization_index ?? row.modeHybridizationIndex ?? row.chi_ph,
    );
    points.push({
      ...(sampleId ? { sampleId } : {}),
      ...(modeId ? { modeId } : {}),
      ...(kx != null && ky != null && kz != null
        ? { wavevectorKf: [kx, ky, kz] as const }
        : {}),
      analyticFrequencyHz: finiteCsvNumber(
        row.analytic_frequency_hz ?? row.analyticFrequencyHz,
      ),
      branchId: stringValue(row.branch_id ?? row.branchId),
      frequencyHz,
      linewidthHz: finiteCsvNumber(
        row.line_width_hz ?? row.linewidth_hz ?? row.linewidthHz,
      ),
      modeFieldId,
      modeFieldAvailable,
      modeFieldResourceKey: modeFieldAvailable ? rawModeFieldResourceKey : null,
      ...(modeHybridizationIndex != null ? { modeHybridizationIndex } : {}),
      overlap: finiteCsvNumber(row.overlap_score ?? row.overlapScore ?? row.overlap),
      pathS,
      rawModeIndex,
      relativeError: finiteCsvNumber(row.relative_error ?? row.relativeError),
      residualNorm: finiteCsvNumber(row.residual_norm ?? row.residualNorm),
      sampleLabel: stringValue(row.label ?? row.sample_label ?? row.sampleLabel),
      sampleIndex,
      validationGeometry: stringValue(
        row.validation_geometry ?? row.validationGeometry,
      ),
    });
  }

  return { droppedPointCount, points };
}

function responseSeries(
  points: readonly FrequencyResponsePoint[],
  resource: FrequencyDomainJsonArtifactLike | null | undefined,
  frequencyScale: FrequencyChartScale,
  quantity: string,
  label: string,
  unit: string,
  selector: (point: FrequencyResponsePoint) => number | null,
): FrequencyDomainChartSeries {
  return {
    id: `analysis.frequency-domain:response:${quantity}`,
    label,
    points: points.flatMap((point, rowIndex) => {
      const y = selector(point);
      return y == null
        ? []
        : [{ rowIndex, x: point.frequencyHz / frequencyScale.divisor, y }];
    }),
    quantity,
    source: {
      kind: "analysis.frequency_domain",
      resourceKey: FREQUENCY_DOMAIN_RESPONSE_SWEEP_RESOURCE_KEY,
      tableId: "frequency-domain:response-sweep",
    },
    status: artifactStatus(resource),
    unit,
    xUnit: frequencyScale.unit,
  };
}

function maxAbsSusceptibility(values: readonly number[] | null): number | null {
  if (!values || values.length === 0) return null;
  let maxValue: number | null = null;
  for (const value of values) {
    const absValue = Math.abs(value);
    if (!Number.isFinite(absValue)) continue;
    maxValue = maxValue == null ? absValue : Math.max(maxValue, absValue);
  }
  return maxValue;
}

export function calculateSpatialOverlap(
  drivenField: DecodedComplexFieldVector | null | undefined,
  modalField: DecodedComplexFieldVector | null | undefined,
  massWeights: Float64Array | number[] | null | undefined,
): number | null {
  if (!drivenField || !modalField) {
    return null;
  }
  const pointCount = Math.min(drivenField.pointCount, modalField.pointCount);
  if (pointCount === 0) {
    return null;
  }
  const uComp = drivenField.componentCount;
  const vComp = modalField.componentCount;
  const compCount = Math.min(uComp, vComp);

  let sumReal = 0;
  let sumImag = 0;
  let normUSq = 0;
  let normVSq = 0;

  for (let e = 0; e < pointCount; e++) {
    const w = massWeights && e < massWeights.length ? massWeights[e] ?? 1.0 : 1.0;
    let dotReal = 0;
    let dotImag = 0;
    let uSq = 0;
    let vSq = 0;

    for (let c = 0; c < compCount; c++) {
      const uRealIdx = (e * uComp + c) * 2;
      const uImagIdx = uRealIdx + 1;
      const vRealIdx = (e * vComp + c) * 2;
      const vImagIdx = vRealIdx + 1;

      const ur = drivenField.values[uRealIdx] ?? 0;
      const ui = drivenField.values[uImagIdx] ?? 0;
      const vr = modalField.values[vRealIdx] ?? 0;
      const vi = modalField.values[vImagIdx] ?? 0;

      dotReal += ur * vr + ui * vi;
      dotImag += ur * vi - ui * vr;
      uSq += ur * ur + ui * ui;
      vSq += vr * vr + vi * vi;
    }

    sumReal += w * dotReal;
    sumImag += w * dotImag;
    normUSq += w * uSq;
    normVSq += w * vSq;
  }

  if (normUSq <= 0 || normVSq <= 0) {
    return 0;
  }

  const overlap = Math.sqrt(sumReal * sumReal + sumImag * sumImag) / (Math.sqrt(normUSq) * Math.sqrt(normVSq));
  return Math.min(1.0, Math.max(0.0, overlap));
}

import { modalResultModeNodeId } from "@/shared/domain/analysis/modalResultNodeIdentity";

import type { AnalysisModuleId } from "@/kernel/analysis-modules/analysisModuleContract";
import {
  PIN_MODE_VISUALIZATION_COMMAND,
  UNPIN_POSTPROCESSING_DEFINITION_COMMAND,
} from "@/kernel/analysis-modules/postprocessingCommandContributions";
import {
  modeVisualizationBaseOwnerKey,
  type ModeVisualizationOwnerIdentity,
} from "@/kernel/analysis-modules/postprocessingDefinitions";
import type {
  AnalysisResultDatasetSummaryResource,
  PostprocessingDefinition as AnalysisPostprocessingDefinition,
} from "@/kernel/api/apiTypes";
import {
  classifyFrequencyDomainResult,
  type FrequencyDomainResultEvidence,
} from "@/shared/domain/analysis/frequencyDomainResultClassification";
import {
  frequencyDomainResultContextFromManifest,
  buildEigenDispersionChartModel,
  buildEigenSpectrumChartModel,
  buildFrequencyResponseChartModel,
  eigenModeFieldAvailable,
  responseFieldResourcesFromManifest,
  type FrequencyDomainJsonArtifactLike,
  type FrequencyDomainTextArtifactLike,
} from "@/shared/domain/analysis/frequencyDomainChartModels";
import { fieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";
import type {
  ArtifactResource,
  ObservationFrameListResource,
  TableListResource,
} from "@/kernel/api/apiTypes";
import {
  definePostprocessing,
  postprocessingCatalogState,
  postprocessingDefinitionFromArtifact,
  postprocessingDefinitionFromTable,
  POSTPROCESSING_OWNER_CONTRACT_GAP,
  type PostprocessingDefinition,
  type PostprocessingDefinitionInput,
  type PostprocessingCatalogSnapshot,
} from "@/shared/domain/analysis/postprocessingDefinitions";
import type {
  PostprocessingDefinitionKind,
  PostprocessingOwnerReadiness,
} from "@/shared/domain/analysis/postprocessingTypes";

import type { ExplorerNode, ExplorerNodeKind } from "../explorerTypes";
import { resourceHasDisplayableData } from "@/kernel/resources/resourceState";

export interface PhysicsFirstResultProducts {
  dispersionRelation?: boolean;
  coupling?: boolean;
  frequencyPoints?: boolean;
  modeBranches?: boolean;
  modeShapes?: boolean;
  peaks?: boolean;
  responseFields?: boolean;
  responseMap?: boolean;
  responseSpectrum?: boolean;
  spectrum?: boolean;
}

export interface PhysicsFirstResultEntry extends FrequencyDomainResultEvidence {
  analysisFieldTargets?: readonly PhysicsFirstAnalysisFieldTarget[];
  artifactRevision: number | string;
  products: PhysicsFirstResultProducts;
  stageLabel: string;
}

export interface PhysicsFirstAnalysisFieldTarget {
  fieldId: string;
  frequencyHz: number;
  frequencyIndex?: number;
  kPathCoordinateRadPerM?: number;
  label: string;
  modeId?: string;
  modeIndex?: number;
  observableId?: string;
  representation: "complex-vector-xyz";
  resourceRef: string;
  sampleId?: string;
  sampleIndex?: number;
  source: "eigen-mode" | "frequency-response";
  view: "phase_rotated_real";
  wavevectorKf?: readonly [number, number, number];
}

export interface PhysicsFirstResultsSnapshot {
  contractGaps?: readonly string[];
  entries: readonly PhysicsFirstResultEntry[];
  fieldQuantities?: ReadonlyArray<{ id: string; label?: string; unit?: string }>;
  observationFrames?: PostprocessingCatalogSnapshot<ObservationFrameListResource>;
  pinnedObservationFrameId?: string | null;
  postprocessing?: PhysicsFirstPostprocessingSnapshot;
  resultContextRunId: string;
}

export interface PhysicsFirstPostprocessingSnapshot {
  analysisViews?: readonly PostprocessingFamilyDefinition<"analysis_view">[];
  artifactCatalog?: PostprocessingCatalogSnapshot<readonly ArtifactResource[]>;
  derivedValues?: readonly PostprocessingFamilyDefinition<"derived_value">[];
  tableCatalog?: PostprocessingCatalogSnapshot<TableListResource>;
}

type PostprocessingFamilyDefinition<
  Kind extends "analysis_view" | "derived_value",
> = Omit<PostprocessingDefinitionInput, "kind"> & { kind: Kind };

interface ResultResourceLike {
  status?: string;
}

interface ResultManifestLike extends ResultResourceLike {
  generation_id?: string | null;
  generation_status?: string | null;
  mesh_generation_id?: string | null;
  payload?: unknown;
  revision?: string | number | null;
  run_id?: string | null;
  stage_id?: string | null;
}

export interface PhysicsFirstResultResourceInput {
  contractGaps?: readonly string[];
  artifacts?: PostprocessingCatalogSnapshot<readonly ArtifactResource[]>;
  branches?: ResultResourceLike | null;
  currentRun?: { revision: number | string; run_id: string } | null;
  datasets?: readonly AnalysisResultDatasetSummaryResource[] | null;
  dispersion?: (ResultManifestLike & { path_metadata?: unknown; text?: string | null }) | null;
  fieldCatalog?: { quantities?: ReadonlyArray<{ id: string; label?: string; unit?: string }> } | null;
  manifest?: { result_manifest?: ResultManifestLike | null } | null;
  observationFrames?: PostprocessingCatalogSnapshot<ObservationFrameListResource>;
  pinnedObservationFrameId?: string | null;
  responseMap?: (ResultResourceLike & { payload?: unknown }) | null;
  responseSweep?: (ResultResourceLike & { payload?: unknown }) | null;
  spectrum?: ResultManifestLike | null;
  tableCatalog?: PostprocessingCatalogSnapshot<TableListResource>;
}

export interface PhysicsFirstResultAdaptation {
  contractGaps: string[];
  snapshot: PhysicsFirstResultsSnapshot;
}

function record(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function nonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function finiteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function vector3(value: unknown): readonly [number, number, number] | null {
  return Array.isArray(value) && value.length === 3 && value.every((item) => finiteNumber(item) !== null)
    ? [value[0] as number, value[1] as number, value[2] as number]
    : null;
}

function ready(resource: ResultResourceLike | null | undefined): boolean {
  return resource?.status === "ready";
}

function jsonArtifact(
  resource: (ResultResourceLike & { payload?: unknown }) | null | undefined,
): FrequencyDomainJsonArtifactLike | null {
  return resource
    ? { payload: resource.payload, status: resource.status ?? "idle" }
    : null;
}

function dispersionArtifact(
  resource:
    | (ResultResourceLike & { path_metadata?: unknown; text?: string | null })
    | null
    | undefined,
): FrequencyDomainTextArtifactLike | null {
  return resource
    ? { status: resource.status ?? "idle", text: resource.text }
    : null;
}

function sampleCount(value: unknown): number | null {
  const count = finiteNumber(value);
  return count !== null && Number.isInteger(count) && count > 0 ? count : null;
}

function samplingFromRecord(
  sampling: Record<string, unknown> | null,
): FrequencyDomainResultEvidence["kSampling"] | null {
  if (!sampling) return null;
  const kind = nonEmptyString(sampling.kind) ??
    (sampling.path !== undefined ? "path" : sampling.grid !== undefined ? "grid" : null);
  if (kind === "single") {
    const vector = vector3(
      sampling.vector_rad_per_m ?? sampling.k_vector ?? sampling.vector,
    );
    return vector ? { kind: "single", vectorRadPerM: vector } : null;
  }
  if (kind === "grid") {
    const count =
      sampleCount(sampling.sample_count) ??
      sampleCount(sampling.sampleCount) ??
      sampleCount(sampling.count) ??
      sampleCount(sampling.points) ??
      (Array.isArray(sampling.points) ? sampleCount(sampling.points.length) : null);
    return count ? { kind: "grid", sampleCount: count } : null;
  }
  if (kind !== "path") return null;
  const points = Array.isArray(sampling.points) ? sampling.points : [];
  const segmentSamples = Array.isArray(sampling.samples_per_segment)
    ? sampling.samples_per_segment.filter((sample): sample is number => typeof sample === "number")
    : [];
  const labels = points
    .map((point) => nonEmptyString(record(point)?.label))
    .filter((label): label is string => label !== null);
  const count =
    segmentSamples.length > 0
      ? sampleCount(segmentSamples.reduce((sum, value) => sum + value, 1))
      : sampleCount(sampling.sample_count) ??
        sampleCount(sampling.sampleCount) ??
        sampleCount(sampling.count) ??
        sampleCount(sampling.points);
  if (!count) return null;
  return {
    kind: "path",
    label: labels.length > 1 ? labels.join("–") : undefined,
    sampleCount: count,
  };
}

function kSamplingFromMetadata(value: unknown): FrequencyDomainResultEvidence["kSampling"] | null {
  return samplingFromRecord(record(record(value)?.sampling));
}

function kSamplingFromRequestedExecution(
  requested: Record<string, unknown> | null,
): FrequencyDomainResultEvidence["kSampling"] | null {
  const requestedSampling = requested?.k_sampling;
  const sampling = record(requestedSampling);
  const structuredSampling = samplingFromRecord(sampling);
  if (requestedSampling !== undefined) {
    if (structuredSampling) return structuredSampling;
    return null;
  }
  const vector = vector3(
    requested?.k_vector_rad_per_m ??
      requested?.k_vector ??
      requested?.wavevector_kf,
  );
  return vector ? { kind: "single", vectorRadPerM: vector } : null;
}

function pathWavevectorAtSample(
  value: unknown,
  sampleIndex: number,
): readonly [number, number, number] | null {
  const sampling = record(record(value)?.sampling);
  if (sampling?.kind !== "path" || !Number.isInteger(sampleIndex) || sampleIndex < 0) {
    return null;
  }
  const points = Array.isArray(sampling.points)
    ? sampling.points.map((point) => vector3(record(point)?.k_vector))
    : [];
  const counts = Array.isArray(sampling.samples_per_segment)
    ? sampling.samples_per_segment.map(finiteNumber)
    : [];
  if (points.length < 2 || counts.some((count) => count === null || !Number.isInteger(count) || count <= 0)) {
    return null;
  }
  let segmentStart = 0;
  for (let segmentIndex = 0; segmentIndex < counts.length; segmentIndex += 1) {
    const count = counts[segmentIndex]!;
    if (sampleIndex > segmentStart + count) {
      segmentStart += count;
      continue;
    }
    const start = points[segmentIndex];
    const end = points[segmentIndex + 1] ?? (sampling.closed === true ? points[0] : null);
    if (!start || !end) return null;
    const fraction = (sampleIndex - segmentStart) / count;
    return [
      start[0] + (end[0] - start[0]) * fraction,
      start[1] + (end[1] - start[1]) * fraction,
      start[2] + (end[2] - start[2]) * fraction,
    ];
  }
  return null;
}

function gridWavevectorAtSample(
  value: unknown,
  sampleIndex: number,
): readonly [number, number, number] | null {
  const sampling = record(record(value)?.sampling);
  if (sampling?.kind !== "grid" || !Number.isInteger(sampleIndex) || sampleIndex < 0) {
    return null;
  }
  const points = Array.isArray(sampling.points) ? sampling.points : [];
  const point = points[sampleIndex];
  return vector3(point) ?? vector3(record(point)?.k_vector ?? record(point)?.vector_rad_per_m);
}

function kSamplingForFrequencyContext(
  sampling: NonNullable<FrequencyDomainResultEvidence["kSampling"]>,
): Record<string, unknown> {
  if (sampling.kind === "single") {
    return {
      kind: "single",
      vector_rad_per_m: sampling.vectorRadPerM,
    };
  }
  if (sampling.kind === "grid") {
    return {
      kind: "grid",
      sample_count: sampling.sampleCount,
    };
  }
  return {
    kind: "path",
    sample_count: sampling.sampleCount,
    ...(sampling.label ? { label: sampling.label } : {}),
  };
}

const UNICODE_MINUS = "\u2212";
const THIN_SPACE = "\u2009";

export function formatPhysicalFrequencySi(frequencyHz: number): string {
  if (!Number.isFinite(frequencyHz)) return "";
  const sign = frequencyHz < 0 ? UNICODE_MINUS : "";
  const absHz = Math.abs(frequencyHz);
  if (absHz >= 1e12) return `${sign}${(absHz / 1e12).toFixed(2)}${THIN_SPACE}THz`;
  if (absHz >= 1e9) return `${sign}${(absHz / 1e9).toFixed(2)}${THIN_SPACE}GHz`;
  if (absHz >= 1e6) return `${sign}${(absHz / 1e6).toFixed(2)}${THIN_SPACE}MHz`;
  if (absHz >= 1e3) return `${sign}${(absHz / 1e3).toFixed(2)}${THIN_SPACE}kHz`;
  return `${sign}${absHz.toFixed(1)}${THIN_SPACE}Hz`;
}

export function formatPhysicalModeLeafLabel(
  rawModeIndex: number,
  frequencyHz: number,
  kPathCoordinateRadPerM?: number,
): string {
  const modeNumber =
    Number.isFinite(rawModeIndex) && rawModeIndex >= 0
      ? Math.floor(rawModeIndex) + 1
      : 1;
  const freqLabel = formatPhysicalFrequencySi(frequencyHz);
  const base = freqLabel ? `Mode ${modeNumber} · ${freqLabel}` : `Mode ${modeNumber}`;
  if (
    typeof kPathCoordinateRadPerM === "number" &&
    Number.isFinite(kPathCoordinateRadPerM) &&
    Math.abs(kPathCoordinateRadPerM) > 1e-6
  ) {
    const kRadPerUm = kPathCoordinateRadPerM / 1e6;
    const sign = kRadPerUm < 0 ? UNICODE_MINUS : "";
    return `${base} · k = ${sign}${Math.abs(kRadPerUm).toFixed(1)}${THIN_SPACE}rad/µm`;
  }
  return base;
}

export function formatPhysicalResponseLeafLabel(
  frequencyHz: number,
  frequencyIndex?: number,
): string {
  const freqLabel = formatPhysicalFrequencySi(frequencyHz);
  if (freqLabel) return `Response · ${freqLabel}`;
  const oneBased =
    typeof frequencyIndex === "number" && Number.isFinite(frequencyIndex) && frequencyIndex >= 0
      ? Math.floor(frequencyIndex) + 1
      : 1;
  return `Response ${oneBased}`;
}

function modalFieldTargets({
  dispersion,
  kSampling,
  spectrum,
}: {
  dispersion?: (ResultResourceLike & { path_metadata?: unknown; text?: string | null }) | null;
  kSampling?: FrequencyDomainResultEvidence["kSampling"];
  spectrum?: (ResultResourceLike & { payload?: unknown }) | null;
}): PhysicsFirstAnalysisFieldTarget[] {
  if (kSampling?.kind === "path") {
    return buildEigenDispersionChartModel(dispersionArtifact(dispersion)).points.flatMap((point) => {
      if (
        !eigenModeFieldAvailable(point) ||
        !point.modeFieldId ||
        !point.modeFieldResourceKey
      ) return [];
      const wavevectorKf = point.wavevectorKf ??
        pathWavevectorAtSample(dispersion?.path_metadata, point.sampleIndex);
      if (!wavevectorKf || !Number.isFinite(point.pathS)) return [];
      return [{
        fieldId: point.modeFieldId,
        frequencyHz: point.frequencyHz,
        kPathCoordinateRadPerM: point.pathS,
        label: formatPhysicalModeLeafLabel(point.rawModeIndex, point.frequencyHz, point.pathS),
        ...(point.modeId ? { modeId: point.modeId } : {}),
        modeIndex: point.rawModeIndex,
        representation: "complex-vector-xyz" as const,
        resourceRef: point.modeFieldResourceKey,
        ...(point.sampleId ? { sampleId: point.sampleId } : {}),
        sampleIndex: point.sampleIndex,
        source: "eigen-mode" as const,
        view: "phase_rotated_real" as const,
        wavevectorKf,
      }];
    });
  }
  const fixedWavevector = kSampling?.kind === "single" ? kSampling.vectorRadPerM : undefined;
  return buildEigenSpectrumChartModel(jsonArtifact(spectrum)).points.flatMap((point) =>
    eigenModeFieldAvailable(point) &&
    point.modeFieldId &&
    point.modeFieldResourceKey
      ? [{
          fieldId: point.modeFieldId,
          frequencyHz: point.frequencyHz,
          label: formatPhysicalModeLeafLabel(point.rawModeIndex, point.frequencyHz),
          ...(point.modeId ? { modeId: point.modeId } : {}),
          modeIndex: point.rawModeIndex,
          representation: "complex-vector-xyz" as const,
          resourceRef: point.modeFieldResourceKey,
          ...(point.sampleId ? { sampleId: point.sampleId } : {}),
          sampleIndex: point.sampleIndex,
          source: "eigen-mode" as const,
          view: "phase_rotated_real" as const,
          ...(fixedWavevector
            ? { wavevectorKf: fixedWavevector }
            : kSampling?.kind === "grid"
              ? (() => {
                  const wavevectorKf = gridWavevectorAtSample(
                    dispersion?.path_metadata,
                    point.sampleIndex,
                  );
                  return wavevectorKf ? { wavevectorKf } : {};
                })()
              : {}),
        }]
      : [],
  );
}

function responseFieldTargets(
  manifestPayload: unknown,
  responseSweep: (ResultResourceLike & { payload?: unknown }) | null | undefined,
  kSampling: FrequencyDomainResultEvidence["kSampling"] | undefined,
): PhysicsFirstAnalysisFieldTarget[] {
  const fieldIds = new Map(
    responseFieldResourcesFromManifest(manifestPayload).map((resource) => [
      resource.frequencyIndex,
      resource.fieldResourceId,
    ]),
  );
  const fixedWavevector = kSampling?.kind === "single" ? kSampling.vectorRadPerM : undefined;
  const seen = new Set<number>();
  return buildFrequencyResponseChartModel(jsonArtifact(responseSweep)).points.flatMap((point) => {
    if (point.frequencyIndex === null || seen.has(point.frequencyIndex)) return [];
    const fieldId = point.fieldId ?? fieldIds.get(point.frequencyIndex);
    if (!fieldId) return [];
    seen.add(point.frequencyIndex);
    return [{
      fieldId,
      frequencyHz: point.frequencyHz,
      frequencyIndex: point.frequencyIndex,
      label: formatPhysicalResponseLeafLabel(point.frequencyHz, point.frequencyIndex),
      observableId: point.observableId,
      representation: "complex-vector-xyz" as const,
      resourceRef: fieldVectorResourceKey(fieldId),
      source: "frequency-response" as const,
      view: "phase_rotated_real" as const,
      ...(fixedWavevector ? { wavevectorKf: fixedWavevector } : {}),
    }];
  });
}

function observablesFromPayload(value: unknown): FrequencyDomainResultEvidence["observables"] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    const candidate = record(item);
    const kind = nonEmptyString(candidate?.kind);
    const identity = nonEmptyString(candidate?.identity);
    const unit = nonEmptyString(candidate?.unit);
    if (
      !identity ||
      !unit ||
      !kind ||
      !["absorbed_power", "drive_projected_response", "response_amplitude", "rf_coupling", "susceptibility"].includes(kind)
    ) {
      return [];
    }
    return [{ identity, kind, unit } as FrequencyDomainResultEvidence["observables"][number]];
  });
}

export function physicsFirstResultsSnapshotFromResources(
  input: PhysicsFirstResultResourceInput,
): PhysicsFirstResultAdaptation {
  const runId = input.currentRun?.run_id ?? "";
  const resultManifest = input.manifest?.result_manifest;
  const payload = ready(resultManifest) ? record(resultManifest?.payload) : null;
  const contractGaps: string[] = [...(input.contractGaps ?? [])];
  const contractGapSet = new Set(contractGaps);
  const addContractGap = (gap: string) => {
    if (contractGapSet.has(gap)) return;
    contractGapSet.add(gap);
    contractGaps.push(gap);
  };
  const postprocessing =
    input.artifacts || input.tableCatalog
      ? {
          ...(input.artifacts ? { artifactCatalog: input.artifacts } : {}),
          ...(input.tableCatalog ? { tableCatalog: input.tableCatalog } : {}),
        }
      : undefined;
  const emptySnapshot: PhysicsFirstResultsSnapshot = {
    contractGaps,
    entries: [],
    ...(input.observationFrames ? { observationFrames: input.observationFrames } : {}),
    ...(input.pinnedObservationFrameId
      ? { pinnedObservationFrameId: input.pinnedObservationFrameId }
      : {}),
    ...(postprocessing ? { postprocessing } : {}),
    resultContextRunId: runId,
  };
  if (!runId || !payload) return { contractGaps, snapshot: emptySnapshot };
  if (resultManifest?.run_id && resultManifest.run_id !== runId) {
    addContractGap("Frequency-domain artifact belongs to a different run");
    return { contractGaps, snapshot: emptySnapshot };
  }

  const studyProduct = nonEmptyString(payload.study_product);
  const spectrum = input.spectrum;
  const spectrumStageId =
    studyProduct === "modal_eigen" && ready(spectrum) &&
    resultManifest?.run_id === runId && spectrum?.run_id === runId &&
    spectrum.generation_status === "member_verified_owner_bound" &&
    spectrum.generation_id && spectrum.generation_id === resultManifest.generation_id
      ? nonEmptyString(spectrum.stage_id)
      : null;
  const manifestStageId = nonEmptyString(payload.stage_id) ??
    nonEmptyString(resultManifest?.stage_id);
  const publishedStageId = manifestStageId ?? spectrumStageId;
  // The CLI artifact can omit stage_id. Resolve it only from an unambiguous
  // published catalog entry for the run that owns this artifact.
  const stageCandidates = !publishedStageId && resultManifest?.run_id === runId
    ? input.datasets?.filter((dataset) =>
        dataset.run_id === runId &&
        dataset.product_kind === studyProduct &&
        dataset.status.resource === "ready" &&
        dataset.status.execution === "published",
      ) ?? []
    : [];
  const stageId = publishedStageId ??
    (stageCandidates.length === 1 ? nonEmptyString(stageCandidates[0]?.stage_id) : null);
  const equilibriumId = nonEmptyString(payload.equilibrium_identity);
  const requested = record(payload.requested_execution);
  const boundaryContext = nonEmptyString(requested?.boundary_context) ??
    nonEmptyString(payload.boundary_context);
  if (!equilibriumId) {
    addContractGap("Frequency-domain artifact does not publish equilibrium_identity");
  }
  if (boundaryContext !== "finite_open" && boundaryContext !== "floquet_periodic") {
    addContractGap("Frequency-domain artifact does not publish boundary_context");
  }
  if (
    !stageId ||
    !equilibriumId ||
    (studyProduct !== "modal_eigen" && studyProduct !== "driven_response") ||
    (boundaryContext !== "finite_open" && boundaryContext !== "floquet_periodic")
  ) {
    return { contractGaps, snapshot: emptySnapshot };
  }

  const kSampling =
    kSamplingFromMetadata(input.dispersion?.path_metadata) ??
    samplingFromRecord(record(payload.k_sampling)) ??
    kSamplingFromRequestedExecution(requested);
  if (boundaryContext === "floquet_periodic" && !kSampling) {
    addContractGap("Periodic/Floquet artifact does not publish a supported k sampling resource");
    return {
      contractGaps,
      snapshot: { ...emptySnapshot, contractGaps: [...contractGaps] },
    };
  }
  const frequencyContext = frequencyDomainResultContextFromManifest({
    ...payload,
    ...(kSampling ? { k_sampling: kSamplingForFrequencyContext(kSampling) } : {}),
    run_id: runId,
    stage_id: stageId,
  }, { meshGenerationId: resultManifest?.mesh_generation_id });
  for (const gap of frequencyContext.contractGaps) {
    addContractGap(gap);
  }
  const artifactRevision =
    nonEmptyString(payload.revision) ??
    (!manifestStageId ? resultManifest?.revision : null) ??
    input.currentRun?.revision ?? 0;
  const products: PhysicsFirstResultProducts =
    studyProduct === "modal_eigen"
      ? {
          ...(frequencyContext.classification?.fmrQualified
            ? { coupling: true }
            : {}),
          // A modal f(k) table can be published without eigenvector or branch artifacts.
          ...(boundaryContext === "floquet_periodic" && kSampling &&
              ready(input.dispersion) && input.dispersion?.text?.trim() &&
              (!input.dispersion.run_id || input.dispersion.run_id === runId) &&
              (!input.dispersion.stage_id || input.dispersion.stage_id === stageId)
            ? { dispersionRelation: true } : {}),
          modeBranches: ready(input.branches),
          modeShapes: ready(input.spectrum),
          spectrum: ready(input.spectrum),
        }
      : {
          frequencyPoints: ready(input.responseSweep),
          peaks: ready(input.responseSweep),
          responseFields: ready(input.responseSweep),
          responseMap: ready(
            input.responseMap ??
              (record(payload.response_map) as ResultResourceLike | null),
          ),
          responseSpectrum: ready(input.responseSweep),
        };
  const drive = frequencyContext.evidence?.drive;
  const entry: PhysicsFirstResultEntry = {
    analysisFieldTargets:
      studyProduct === "modal_eigen"
        ? modalFieldTargets({
            dispersion: input.dispersion,
            ...(kSampling ? { kSampling } : {}),
            spectrum: input.spectrum,
          })
        : responseFieldTargets(payload, input.responseSweep, kSampling ?? undefined),
    artifactRevision,
    boundaryContext,
    ...(drive ? { drive } : {}),
    equilibriumId,
    ...(kSampling ? { kSampling } : {}),
    observables: observablesFromPayload(payload.observables),
    ...(frequencyContext.normalization ? { normalization: frequencyContext.normalization } : {}),
    products,
    runId,
    stageId,
    stageLabel: nonEmptyString(payload.stage_label) ??
      input.datasets?.find((dataset) =>
        dataset.run_id === runId && dataset.stage_id === stageId &&
        dataset.product_kind === studyProduct,
      )?.title ?? stageId,
    studyProduct,
  };

  return {
    contractGaps,
    snapshot: {
      contractGaps: [...contractGaps],
      entries: [entry],
      ...(input.fieldCatalog?.quantities?.length
        ? { fieldQuantities: input.fieldCatalog.quantities }
        : {}),
      ...(input.observationFrames ? { observationFrames: input.observationFrames } : {}),
      ...(input.pinnedObservationFrameId
        ? { pinnedObservationFrameId: input.pinnedObservationFrameId }
        : {}),
      ...(postprocessing ? { postprocessing } : {}),
      resultContextRunId: runId,
    },
  };
}

function key(identity: string): string {
  return encodeURIComponent(identity);
}

function observationFramesRoot(
  parentId: string,
  snapshot: PhysicsFirstResultsSnapshot,
): ExplorerNode {
  const id = `${parentId}:observation-frames`;
  const resource = snapshot.observationFrames;
  const frames = resource?.data?.frames ?? [];
  const resourceReady = resource ? resourceHasDisplayableData(resource) : false;
  const resourceFailed = resource?.status === "error";
  const children = frames.map((frame) => {
    const pinned = frame.frame_id === snapshot.pinnedObservationFrameId;
    return node(
      `${id}:${key(frame.frame_id)}`,
      "results.observation_frame",
      `Step ${frame.accepted_state_ref.id.accepted_step}`,
      id,
      {
        badge: pinned ? "pinned" : frame.stage_id,
        icon: "database",
        observationFrame: frame,
      },
    );
  });
  return node(id, "results.observation_frames.root", "State snapshots", parentId, {
    availability: resourceReady ? "available" : "unavailable",
    badge: resourceReady ? String(frames.length) : resourceFailed ? "error" : "loading",
    children,
    executionState: resourceReady ? "completed" : "not_started",
    resourceState: resource?.status ?? "idle",
    status: resourceFailed ? "failed" : resourceReady ? "ready" : "unavailable",
  });
}

function node(
  id: string,
  kind: ExplorerNodeKind,
  label: string,
  parentId: string | null,
  overrides: Partial<ExplorerNode> = {},
): ExplorerNode {
  return {
    availability: "available",
    executionState: "completed",
    icon: "folder",
    id,
    kind,
    label,
    parentId,
    resourceState: "ready",
    status: "ready",
    ...overrides,
  };
}

function leaf(
  stageId: string,
  suffix: string,
  kind: ExplorerNodeKind,
  label: string,
  entry: PhysicsFirstResultEntry,
  overrides: Partial<ExplorerNode> = {},
): ExplorerNode {
  const classification = classifyFrequencyDomainResult(entry);
  return node(`${stageId}:${suffix}`, kind, label, stageId, {
    analysisRunId: entry.runId,
    analysisStageId: entry.stageId,
    artifactRevision: entry.artifactRevision,
    badge: String(entry.artifactRevision),
    equilibriumId: entry.equilibriumId,
    kContextKind: classification.kContext.kind,
    resourceRef: `artifact-revision:${entry.artifactRevision}`,
    ...(entry.normalization ? { normalization: entry.normalization } : {}),
    studyProduct: entry.studyProduct,
    ...overrides,
  });
}

function analysisFieldTargetNodes(
  parentId: string,
  entry: PhysicsFirstResultEntry,
  kind:
    | "results.dispersion.driven.field_at_k"
    | "results.dispersion.modal.mode_at_k"
    | "results.resonance.driven.field"
    | "results.resonance.modal.mode",
): ExplorerNode[] {
  const classification = classifyFrequencyDomainResult(entry);
  return (entry.analysisFieldTargets ?? []).map((target) =>
    node(
      kind === "results.resonance.modal.mode"
        ? modalResultModeNodeId(entry.runId, entry.stageId, target.fieldId)
        : `${parentId}:${target.source}:${key(target.fieldId)}`,
      kind,
      target.label,
      parentId,
      {
        analysisFieldRepresentation: target.representation,
        analysisFieldSource: target.source,
        analysisFieldView: target.view,
        analysisRunId: entry.runId,
        analysisStageId: entry.stageId,
        artifactRevision: entry.artifactRevision,
        equilibriumId: entry.equilibriumId,
        fieldId: target.fieldId,
        frequencyHz: target.frequencyHz,
        ...(target.frequencyIndex !== undefined
          ? { frequencyIndex: target.frequencyIndex }
          : {}),
        kContextKind: classification.kContext.kind,
        ...(target.kPathCoordinateRadPerM !== undefined
          ? { kPathCoordinateRadPerM: target.kPathCoordinateRadPerM }
          : {}),
        ...(target.modeId ? { modeId: target.modeId } : {}),
        ...(target.modeIndex !== undefined ? { modeIndex: target.modeIndex } : {}),
        ...(target.observableId ? { observableId: target.observableId } : {}),
        resourceRef: target.resourceRef,
        ...(entry.normalization ? { normalization: entry.normalization } : {}),
        ...(target.sampleId ? { sampleId: target.sampleId } : {}),
        ...(target.sampleIndex !== undefined ? { sampleIndex: target.sampleIndex } : {}),
        studyProduct: entry.studyProduct,
        ...(target.wavevectorKf ? { wavevectorKf: target.wavevectorKf } : {}),
        contextCommands: [PIN_MODE_VISUALIZATION_COMMAND],
      },
    ),
  );
}

function resultProvenanceNode(
  family: "resonance" | "dispersion",
  studyProduct: PhysicsFirstResultEntry["studyProduct"],
): { kind: ExplorerNodeKind; label: string } {
  if (family === "resonance") {
    return studyProduct === "modal_eigen"
      ? {
          kind: "results.resonance.modal.provenance",
          label: "Modal Equilibrium & Provenance",
        }
      : {
          kind: "results.resonance.driven.provenance",
          label: "Driven Equilibrium & Provenance",
        };
  }

  return studyProduct === "modal_eigen"
    ? {
        kind: "results.dispersion.modal.provenance",
        label: "Modal Dispersion Provenance",
      }
    : {
        kind: "results.dispersion.driven.provenance",
        label: "Driven Response-Map Provenance",
      };
}

function hasPublishedProduct(products: PhysicsFirstResultProducts): boolean {
  return Object.values(products).some(Boolean);
}

function resonanceStage(
  rootId: string,
  entry: PhysicsFirstResultEntry,
): ExplorerNode | null {
  if (!hasPublishedProduct(entry.products)) return null;
  const classification = classifyFrequencyDomainResult(entry);
  if (classification.family !== "resonance") return null;
  const method = entry.studyProduct === "modal_eigen" ? "Modal" : "Driven";
  const stageId = `${rootId}:stage:${key(entry.stageId)}:${entry.studyProduct}`;
  const children: ExplorerNode[] = [];

  if (entry.studyProduct === "modal_eigen") {
    if (entry.products.spectrum) {
      children.push(
        leaf(
          stageId,
          "spectrum",
          "results.resonance.modal.spectrum",
          classification.resultLabel,
          entry,
        ),
      );
    }
    if (entry.products.modeShapes) {
      const parentId = `${stageId}:modes`;
      children.push(leaf(stageId, "modes", "results.resonance.modal.modes", "Mode Shapes", entry, {
        children: analysisFieldTargetNodes(
          parentId,
          entry,
          "results.resonance.modal.mode",
        ),
      }));
    }
    if (entry.products.coupling && classification.fmrQualified) {
      children.push(
        leaf(
          stageId,
          "rf-coupling",
          "results.resonance.modal.coupling",
          "RF Coupling / FMR Activity",
          entry,
        ),
      );
    }
  } else {
    if (entry.products.responseSpectrum) {
      children.push(
        leaf(
          stageId,
          "response-spectrum",
          "results.resonance.driven.spectrum",
          classification.resultLabel,
          entry,
        ),
      );
    }
    if (entry.products.peaks) {
      children.push(leaf(stageId, "peaks", "results.resonance.driven.peaks", "Resonance Peaks", entry));
    }
    if (entry.products.frequencyPoints) {
      children.push(
        leaf(stageId, "frequency-points", "results.resonance.driven.frequency_points", "Frequency Points", entry),
      );
    }
    if (entry.products.responseFields) {
      const parentId = `${stageId}:response-fields`;
      children.push(
        leaf(stageId, "response-fields", "results.resonance.driven.fields", "Response Fields", entry, {
          children: analysisFieldTargetNodes(
            parentId,
            entry,
            "results.resonance.driven.field",
          ),
        }),
      );
    }
  }
  const provenance = resultProvenanceNode("resonance", entry.studyProduct);
  children.push(leaf(stageId, "provenance", provenance.kind, provenance.label, entry));

  return node(
    stageId,
    entry.studyProduct === "modal_eigen"
      ? "results.resonance.modal.stage"
      : "results.resonance.driven.stage",
    `${entry.stageLabel} · ${method}`,
    rootId,
    {
    analysisRunId: entry.runId,
    analysisStageId: entry.stageId,
    artifactRevision: entry.artifactRevision,
    badge: classification.kContext.label,
    children,
    equilibriumId: entry.equilibriumId,
    kContextKind: classification.kContext.kind,
    studyProduct: entry.studyProduct,
    },
  );
}

function kResolvedStage(
  rootId: string,
  entry: PhysicsFirstResultEntry,
): ExplorerNode | null {
  if (!hasPublishedProduct(entry.products)) return null;
  const classification = classifyFrequencyDomainResult(entry);
  if (classification.family !== "k_resolved") return null;
  const method = entry.studyProduct === "modal_eigen" ? "Modal" : "Driven";
  const stageId = `${rootId}:stage:${key(entry.stageId)}:${entry.studyProduct}`;
  const children: ExplorerNode[] = [
    leaf(stageId, "k-sampling", "results.dispersion.k_sampling", classification.kContext.label, entry),
  ];

  if (entry.studyProduct === "modal_eigen") {
    if (entry.products.dispersionRelation || entry.products.spectrum || entry.products.modeBranches) {
      children.push(
        leaf(stageId, "dispersion", "results.dispersion.modal.relation", classification.resultLabel, entry),
      );
    }
    if (entry.products.modeBranches) {
      children.push(leaf(stageId, "branches", "results.dispersion.modal.branches", "Mode Branches", entry));
    }
    if (entry.products.modeShapes) {
      const parentId = `${stageId}:modes-at-k`;
      children.push(leaf(stageId, "modes-at-k", "results.dispersion.modal.modes_at_k", "Modes at k", entry, {
        children: analysisFieldTargetNodes(
          parentId,
          entry,
          "results.dispersion.modal.mode_at_k",
        ),
      }));
    }
  } else if (entry.products.responseMap) {
    const parentId = `${stageId}:response-map`;
    children.push(
      leaf(stageId, "response-map", "results.dispersion.driven.response_map", classification.resultLabel, entry, {
        children: analysisFieldTargetNodes(
          parentId,
          entry,
          "results.dispersion.driven.field_at_k",
        ),
      }),
    );
  }
  const provenance = resultProvenanceNode("dispersion", entry.studyProduct);
  children.push(leaf(stageId, "provenance", provenance.kind, provenance.label, entry));

  return node(
    stageId,
    entry.studyProduct === "modal_eigen"
      ? "results.dispersion.modal.stage"
      : "results.dispersion.driven.stage",
    `${entry.stageLabel} · ${method}`,
    rootId,
    {
    analysisRunId: entry.runId,
    analysisStageId: entry.stageId,
    artifactRevision: entry.artifactRevision,
    badge: classification.kContext.label,
    children,
    equilibriumId: entry.equilibriumId,
    kContextKind: classification.kContext.kind,
    studyProduct: entry.studyProduct,
    },
  );
}

/**
 * Adds a "Pinned visualizations" group to each analysis family for the
 * user-created definitions it owns (ADR 0054, spec 32 §8). A pinned node is a
 * copy of the published mode node with the same run, dataset, revision, field,
 * and optional sample/item identity, so selecting it reopens that exact mode.
 * An unpublished or ambiguous owner stays visible as unavailable.
 */
export function withPinnedAnalysisDefinitions(
  tree: readonly ExplorerNode[],
  definitions: readonly AnalysisPostprocessingDefinition[],
): ExplorerNode[] {
  if (definitions.length === 0) return [...tree];
  return tree.map((resultsRoot) => ({
    ...resultsRoot,
    children: resultsRoot.children?.map((family) => {
      const moduleId = family.analysisModuleId;
      if (!moduleId) return family;
      const owned = definitions.filter(
        (definition) =>
          definition.module_id === moduleId &&
          definition.node_kind === `${moduleId}.mode_visualization` &&
          definition.data_ref?.run_id === resultsRoot.analysisRunId,
      );
      if (owned.length === 0) return family;
      const groupId = `${family.id}:pinned`;
      const publishedByBaseOwner = new Map<
        string,
        { identity: ModeVisualizationOwnerIdentity; node: ExplorerNode }[]
      >();
      const collect = (nodes: readonly ExplorerNode[] | undefined) => {
        for (const candidate of nodes ?? []) {
          if (
            candidate.fieldId &&
            candidate.analysisRunId &&
            candidate.datasetId &&
            candidate.datasetRevision
          ) {
            const identity: ModeVisualizationOwnerIdentity = {
              moduleId,
              runId: candidate.analysisRunId,
              datasetId: candidate.datasetId,
              datasetRevision: candidate.datasetRevision,
              fieldId: candidate.fieldId,
              sampleId: candidate.sampleId ?? null,
              itemId: candidate.modeId ?? null,
            };
            const ownerKey = modeVisualizationBaseOwnerKey(identity);
            const matches = publishedByBaseOwner.get(ownerKey) ?? [];
            matches.push({ identity, node: candidate });
            publishedByBaseOwner.set(ownerKey, matches);
          }
          collect(candidate.children);
        }
      };
      collect(family.children);
      const pinned = owned.map((definition): ExplorerNode => {
        const id = `${groupId}:${key(definition.definition_id)}`;
        const dataRef = definition.data_ref;
        const baseIdentity: ModeVisualizationOwnerIdentity | null = dataRef
          ? {
              moduleId,
              runId: dataRef.run_id,
              datasetId: dataRef.dataset_id,
              datasetRevision: dataRef.dataset_revision,
              fieldId: dataRef.field_id ?? null,
            }
          : null;
        const candidates =
          baseIdentity && dataRef?.field_id
            ? publishedByBaseOwner.get(modeVisualizationBaseOwnerKey(baseIdentity)) ?? []
            : [];
        const matching = dataRef
          ? candidates.filter(
              ({ identity }) =>
                (dataRef.sample_id == null || dataRef.sample_id === identity.sampleId) &&
                (dataRef.item_id == null || dataRef.item_id === identity.itemId),
            )
          : [];
        // Legacy definitions without optional IDs remain usable when their
        // mandatory identity resolves to exactly one published mode.
        const published = matching.length === 1 ? matching[0].node : undefined;
        const unpin = {
          contextCommandInputs: {
            [UNPIN_POSTPROCESSING_DEFINITION_COMMAND]: { definitionId: definition.definition_id },
          },
          contextCommands: [UNPIN_POSTPROCESSING_DEFINITION_COMMAND],
        };
        if (!published) {
          return node(id, "results.pinned_visualizations.root", definition.label, groupId, {
            ...unpin,
            analysisModuleId: moduleId,
            availability: "unavailable",
            badge: "not published",
            executionState: "not_started",
            resourceState: "idle",
            status: "unavailable",
          });
        }
        return {
          ...published,
          ...unpin,
          children: undefined,
          id,
          label: definition.label,
          parentId: groupId,
        };
      });
      const group = node(groupId, "results.pinned_visualizations.root", "Pinned visualizations", family.id, {
        analysisModuleId: moduleId,
        analysisPinnedGroup: true,
        analysisRunId: resultsRoot.analysisRunId,
        badge: String(pinned.length),
        children: pinned,
        icon: "wave",
      });
      return { ...family, children: [...(family.children ?? []), group] };
    }),
  }));
}

/** Keeps an analysis family only when it has published children, tagged with its owning module. */
/**
 * Families published only through the typed results catalog (plan stage 8):
 * hysteresis loops, and a Comparison family once the run has more than one
 * dataset or a saved reference to compare against.
 */
export function withCatalogAnalysisFamilies(
  tree: readonly ExplorerNode[],
  datasets: readonly AnalysisResultDatasetSummaryResource[],
  definitions: readonly AnalysisPostprocessingDefinition[] = [],
): ExplorerNode[] {
  return tree.map((resultsRoot) => {
    const runDatasets = datasets.filter((dataset) => dataset.run_id === resultsRoot.analysisRunId);
    const existingKinds = new Set((resultsRoot.children ?? []).map((child) => child.kind));
    const families: ExplorerNode[] = [];
    const loops = runDatasets.filter((dataset) => dataset.product_kind === "hysteresis_loop");
    if (loops.length > 0 && !existingKinds.has("results.hysteresis.root")) {
      const familyId = `${resultsRoot.id}:hysteresis`;
      families.push(
        withAnalysisModule(
          node(familyId, "results.hysteresis.root", "Hysteresis", resultsRoot.id, {
            analysisRunId: resultsRoot.analysisRunId,
            children: loops.map((dataset) =>
              node(`${familyId}:${key(dataset.dataset_id)}`, "results.hysteresis.dataset", dataset.title, familyId, {
                analysisRunId: dataset.run_id,
                analysisStageId: dataset.stage_id,
                datasetId: dataset.dataset_id,
                datasetRevision: dataset.dataset_revision,
                badge: dataset.stage_id,
                icon: "activity",
                studyProduct: dataset.product_kind,
              }),
            ),
            icon: "activity",
          }),
          "analysis.hysteresis",
        ),
      );
    }
    const references = definitions.filter(
      (definition) =>
        definition.node_kind === "analysis.dispersion.reference" &&
        definition.data_ref?.run_id === resultsRoot.analysisRunId,
    );
    if (
      (runDatasets.length > 1 || references.length > 0) &&
      !existingKinds.has("results.frequency_domain.comparison")
    ) {
      families.push(
        node(`${resultsRoot.id}:comparison`, "results.frequency_domain.comparison", "Comparison", resultsRoot.id, {
          analysisRunId: resultsRoot.analysisRunId,
          badge: `${runDatasets.length + references.length} sources`,
          icon: "activity",
        }),
      );
    }
    const augmentedRoot = families.length === 0
      ? resultsRoot
      : {
          ...resultsRoot,
          availability: "available" as const,
          executionState: "completed" as const,
          resourceState: resultsRoot.resourceState === "error" ? "error" as const : "ready" as const,
          status: resultsRoot.status === "failed" ? "failed" as const : "ready" as const,
          children: [...(resultsRoot.children ?? []), ...families],
        };
    return withCatalogDatasetIdentity(augmentedRoot, runDatasets);
  });
}

/** Joins legacy frequency-domain result nodes only to one exact catalog identity. */
function withCatalogDatasetIdentity(
  node: ExplorerNode,
  datasets: readonly AnalysisResultDatasetSummaryResource[],
): ExplorerNode {
  const catalogJoinOwnedKind =
    node.kind.startsWith("results.dispersion.") ||
    node.kind.startsWith("results.resonance.") ||
    node.kind.startsWith("results.eigen.");
  const catalogJoinCandidate =
    catalogJoinOwnedKind &&
    Boolean(node.analysisRunId && node.analysisStageId && node.studyProduct);
  const matches = catalogJoinCandidate
    ? datasets.filter(
        (dataset) =>
          dataset.run_id === node.analysisRunId &&
          dataset.stage_id === node.analysisStageId &&
          dataset.product_kind === node.studyProduct,
      )
    : [];
  const canonical = matches.length === 1 ? matches[0] : undefined;
  const children = node.children?.map((child) =>
    withCatalogDatasetIdentity(child, datasets),
  );
  const childrenChanged = Boolean(
    node.children && children?.some((child, index) => child !== node.children?.[index]),
  );
  const identityChanged = Boolean(
    canonical &&
      (node.datasetId !== canonical.dataset_id ||
        node.datasetRevision !== canonical.dataset_revision),
  );
  const clearStaleIdentity =
    catalogJoinCandidate &&
    !canonical &&
    (node.datasetId !== undefined || node.datasetRevision !== undefined);
  if (!childrenChanged && !identityChanged && !clearStaleIdentity) return node;

  const nextNode: ExplorerNode = { ...node };
  if (clearStaleIdentity) {
    delete nextNode.datasetId;
    delete nextNode.datasetRevision;
  }
  if (canonical) {
    nextNode.datasetId = canonical.dataset_id;
    nextNode.datasetRevision = canonical.dataset_revision;
  }
  if (childrenChanged) nextNode.children = children;
  return nextNode;
}

function publishedAnalysisRoot(
  root: ExplorerNode | null,
  analysisModuleId?: AnalysisModuleId,
): ExplorerNode[] {
  if (!root || (root.children?.length ?? 0) === 0) return [];
  return [analysisModuleId ? withAnalysisModule(root, analysisModuleId) : root];
}

/** Every node of a module-owned family records its owner so view, Inspector and ribbon hosts can resolve it. */
function withAnalysisModule(node: ExplorerNode, analysisModuleId: AnalysisModuleId): ExplorerNode {
  return {
    ...node,
    analysisModuleId,
    ...(node.children
      ? { children: node.children.map((child) => withAnalysisModule(child, analysisModuleId)) }
      : {}),
  };
}

/** Snapshots are shown while loading or failed so the state stays visible; an empty ready catalog is omitted. */
function observationFramesPublished(snapshot: PhysicsFirstResultsSnapshot): boolean {
  const resource = snapshot.observationFrames;
  if (!resource) return false;
  if (resource.status !== "ready") return true;
  return (resource.data?.frames.length ?? 0) > 0;
}

function rootWithChildren(
  id: string,
  kind: ExplorerNodeKind,
  label: string,
  parentId: string,
  children: readonly (ExplorerNode | null)[],
): ExplorerNode {
  const materializedChildren = children.filter(
    (child): child is ExplorerNode => child !== null,
  );
  return node(id, kind, label, parentId, {
    children: materializedChildren,
    ...(materializedChildren.length === 0
      ? {
          availability: "unavailable" as const,
          executionState: "not_started" as const,
          resourceState: "idle" as const,
          status: "unavailable" as const,
        }
      : {}),
  });
}

function postprocessingChildren(
  parentId: string,
  kind: PostprocessingDefinition["kind"],
  definitions: readonly PostprocessingDefinition[],
): ExplorerNode[] {
  const nodeKind = `results.${kind === "analysis_view" ? "analysis_views" : kind === "derived_value" ? "derived_values" : kind === "table" ? "tables" : "exports"}.definition` as ExplorerNodeKind;
  return definitions
    .filter((definition) => definition.kind === kind)
    .sort((left, right) => left.id.localeCompare(right.id))
    .map((definition) => {
      const available = definition.ownerReadiness === "available-ready" &&
        definition.availability === "available" &&
        definition.owner !== null;
      const owner = definition.owner;
      const status = postprocessingNodeStatus(definition.ownerReadiness);
      const tableAction = available && definition.kind === "table" && owner?.kind === "table"
        ? {
            contextCommands: ["analysis-plots.open" as const],
            contextCommandInputs: {
              "analysis-plots.open": {
                datasetRef: definition.datasetRef,
                surface: "dynamics" as const,
                tableId: owner.tableId,
              },
            },
          }
        : {};
      return node(
        `${parentId}:${key(definition.id)}`,
        nodeKind,
        definition.label,
        parentId,
        {
          artifactPath: owner?.kind === "artifact" ? owner.path : undefined,
          availability: available ? "available" : "unavailable",
          badge: available ? "published" : postprocessingReadinessBadge(definition.ownerReadiness),
          executionState: available ? "completed" : "not_started",
          postprocessingCatalogRevision: definition.catalogRevision,
          postprocessingContractGap: definition.contractGap,
          postprocessingDefinitionKind: definition.kind,
          postprocessingFreshness: definition.freshness,
          postprocessingOwnerId:
            owner?.kind === "table"
              ? owner.tableId
              : owner?.kind === "artifact"
                ? owner.path
                : null,
          postprocessingOwnerKind: owner?.kind ?? null,
          postprocessingOwnerReadiness: definition.ownerReadiness,
          postprocessingResourceRevision: definition.resourceRevision ?? null,
          postprocessingSchemaRevision:
            owner?.kind === "table" ? owner.schemaRevision : null,
          ...(owner?.kind === "table" ? { tableId: owner.tableId } : {}),
          ...(owner?.kind === "artifact"
            ? { postprocessingArtifactKind: owner.artifactKind }
            : {}),
          ...(definition.datasetRef
            ? { resourceRef: definition.datasetRef }
            : {}),
          resourceState: definition.resourceStatus,
          status,
          ...tableAction,
        },
      );
    });
}

function unavailableDefinition(
  kind: PostprocessingDefinition["kind"],
  state?: ReturnType<typeof postprocessingCatalogState>,
): PostprocessingDefinition {
  const labels: Record<PostprocessingDefinition["kind"], string> = {
    analysis_view: "Analysis Views unavailable",
    derived_value: "Derived Values unavailable",
    export: "Exports unavailable",
    table: "Tables unavailable",
  };
  return definePostprocessing({
    id: `${kind}:contract-gap`,
    kind,
    label: labels[kind],
    ...(state ? { contractGap: state.reason, ownerState: state } : {}),
  });
}

function postprocessingNodeStatus(
  readiness: PostprocessingOwnerReadiness,
): ExplorerNode["status"] {
  if (readiness === "available-ready") return "ready";
  if (readiness === "loading") return "warning";
  if (readiness === "stale") return "stale";
  if (readiness === "error") return "failed";
  return "unavailable";
}

function postprocessingReadinessBadge(
  readiness: PostprocessingOwnerReadiness,
): string {
  if (readiness === "loading") return "loading";
  if (readiness === "stale") return "stale";
  if (readiness === "error") return "error";
  return "contract gap";
}

function postprocessingRootState(
  kind: PostprocessingDefinitionKind,
  catalog: PostprocessingCatalogSnapshot<unknown> | null | undefined,
) {
  if (kind === "analysis_view" || kind === "derived_value") {
    return {
      freshness: "unknown" as const,
      readiness: "unavailable" as const,
      reason: POSTPROCESSING_OWNER_CONTRACT_GAP,
      revision: null,
      status: "error" as const,
    };
  }
  return postprocessingCatalogState(catalog, kind === "table" ? "Table" : "Artifact");
}

function postprocessingRootWithChildren(
  id: string,
  explorerKind: ExplorerNodeKind,
  label: string,
  parentId: string,
  kind: PostprocessingDefinitionKind,
  catalog: PostprocessingCatalogSnapshot<unknown> | null | undefined,
  children: readonly ExplorerNode[],
): ExplorerNode {
  const state = postprocessingRootState(kind, catalog);
  const available = state.readiness === "available-ready";
  return node(id, explorerKind, label, parentId, {
    availability: available ? "available" : "unavailable",
    children: [...children],
    executionState: available ? "completed" : "not_started",
    postprocessingCatalogRevision: state.revision,
    postprocessingContractGap: state.reason,
    postprocessingDefinitionKind: kind,
    postprocessingFreshness: state.freshness,
    postprocessingOwnerReadiness: state.readiness,
    resourceState: state.status,
    status: postprocessingNodeStatus(state.readiness),
  });
}

function postprocessingDefinitions(
  snapshot: PhysicsFirstPostprocessingSnapshot | undefined,
): PostprocessingDefinition[] {
  const tableCatalog = snapshot?.tableCatalog;
  const artifactCatalog = snapshot?.artifactCatalog;
  const definitions = [
    ...(tableCatalog?.data?.tables ?? []).map((table) =>
      postprocessingDefinitionFromTable(table, tableCatalog),
    ),
    ...(artifactCatalog?.data ?? []).map((artifact) =>
      postprocessingDefinitionFromArtifact(artifact, artifactCatalog),
    ),
    ...(snapshot?.analysisViews ?? []).map((definition) =>
      definePostprocessing(definition),
    ),
    ...(snapshot?.derivedValues ?? []).map((definition) =>
      definePostprocessing(definition),
    ),
  ];
  if (tableCatalog !== undefined && !resourceHasDisplayableData(tableCatalog)) {
    definitions.push(
      unavailableDefinition(
        "table",
        postprocessingCatalogState(tableCatalog, "Table"),
      ),
    );
  }
  if (artifactCatalog !== undefined && !resourceHasDisplayableData(artifactCatalog)) {
    definitions.push(
      unavailableDefinition(
        "export",
        postprocessingCatalogState(artifactCatalog, "Artifact"),
      ),
    );
  }
  return definitions;
}

export function buildPhysicsFirstResultsTree(snapshot: PhysicsFirstResultsSnapshot): ExplorerNode[] {
  for (const entry of snapshot.entries) {
    if (entry.runId !== snapshot.resultContextRunId) {
      throw new Error(
        `Result entry ${entry.runId} does not belong to context ${snapshot.resultContextRunId}`,
      );
    }
  }

  const runKey = key(snapshot.resultContextRunId);
  const resultsId = `results:run:${runKey}`;
  const resonanceId = `${resultsId}:resonance`;
  const dispersionId = `${resultsId}:k-resolved`;
  const resonanceStages = snapshot.entries.map((entry) => resonanceStage(resonanceId, entry));
  const dispersionStages = snapshot.entries.map((entry) => kResolvedStage(dispersionId, entry));
  const definitions = postprocessingDefinitions(snapshot.postprocessing);
  const analysisViewChildren = postprocessingChildren(
    `${resultsId}:analysis-views`,
    "analysis_view",
    definitions,
  );
  const derivedValueChildren = postprocessingChildren(
    `${resultsId}:derived-values`,
    "derived_value",
    definitions,
  );
  const tableChildren = postprocessingChildren(
    `${resultsId}:tables`,
    "table",
    definitions,
  );
  const exportChildren = postprocessingChildren(
    `${resultsId}:exports`,
    "export",
    definitions,
  );
  const contractGap = snapshot.contractGaps?.filter(Boolean).join("; ") ?? "";
  const resultHasPublishedProducts = snapshot.entries.some((entry) =>
    hasPublishedProduct(entry.products),
  ) || (snapshot.observationFrames?.data?.frames.length ?? 0) > 0;

  return [
    node(resultsId, "results.root", "Results", null, {
      analysisRunId: snapshot.resultContextRunId,
      ...(contractGap ? { badge: "contract gap", postprocessingContractGap: contractGap } : {}),
      ...(!resultHasPublishedProducts
        ? {
            availability: "unavailable" as const,
            executionState: "not_started" as const,
            resourceState: contractGap ? ("error" as const) : ("idle" as const),
            status: contractGap ? ("failed" as const) : ("unavailable" as const),
          }
        : {}),
      children: [
        // Analysis families exist only for what this run published (ADR 0054);
        // there is no placeholder family for analyses that did not run.
        ...publishedAnalysisRoot(
          observationFramesPublished(snapshot)
            ? rootWithChildren(
                `${resultsId}:dynamics`,
                "results.dynamics.root",
                "Dynamics",
                resultsId,
                [observationFramesRoot(`${resultsId}:dynamics`, snapshot)],
              )
            : null,
        ),
        ...publishedAnalysisRoot(
          rootWithChildren(resonanceId, "results.resonance.root", "Resonance & FMR", resultsId, resonanceStages),
          "analysis.resonance",
        ),
        ...publishedAnalysisRoot(
          rootWithChildren(
            dispersionId,
            "results.dispersion.root",
            "Dispersion & k-resolved response",
            resultsId,
            dispersionStages,
          ),
          "analysis.dispersion",
        ),
        ...(snapshot.fieldQuantities ?? []).map((q) =>
          node(
            `results:field:${q.id}`,
            "results.field_quantity",
            q.label ?? q.id,
            resultsId,
            {
              ...(q.unit ? { badge: q.unit } : {}),
              status: "completed",
            },
          ),
        ),
        ...(analysisViewChildren.length > 0
          ? [
              postprocessingRootWithChildren(
                `${resultsId}:analysis-views`,
                "results.analysis_views.root",
                "Analysis Views",
                resultsId,
                "analysis_view",
                undefined,
                analysisViewChildren,
              ),
            ]
          : []),
        ...(derivedValueChildren.length > 0
          ? [
              postprocessingRootWithChildren(
                `${resultsId}:derived-values`,
                "results.derived_values.root",
                "Derived Values",
                resultsId,
                "derived_value",
                undefined,
                derivedValueChildren,
              ),
            ]
          : []),
        ...(snapshot.postprocessing?.tableCatalog !== undefined || tableChildren.length > 0
          ? [
              postprocessingRootWithChildren(
                `${resultsId}:tables`,
                "results.tables.root",
                "Tables",
                resultsId,
                "table",
                snapshot.postprocessing?.tableCatalog,
                tableChildren,
              ),
            ]
          : []),
        ...(snapshot.postprocessing?.artifactCatalog !== undefined || exportChildren.length > 0
          ? [
              postprocessingRootWithChildren(
                `${resultsId}:exports`,
                "results.exports.root",
                "Exports",
                resultsId,
                "export",
                snapshot.postprocessing?.artifactCatalog,
                exportChildren,
              ),
            ]
          : []),
      ],
    }),
  ];
}

import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type {
  StudyResultStateResource,
  StudyStageResult,
} from "@/kernel/api/apiTypes";
import type { DecodedTopology } from "@/kernel/api/codecs";
import type { DecodedSavedSupport } from "@/kernel/api/codecs/savedSupportCodec";
import { studyResultCacheKey, type StudyResultDisplay } from "@/kernel/api/studyResultPlayback";

import type {
  ActiveResultFieldRef,
  AnalyzeSpatialQuantityOption,
  OpenAnalyzeForSourceInput,
} from "./analysisContextTypes";
import {
  derivedDatasetRegistry,
  type DerivedDatasetRegistry,
} from "./derivedDatasetRegistry";

export interface SavedStudyStageResultSpatialPayload {
  readonly kind: "saved-study-stage-result";
  readonly state: StudyResultStateResource;
  readonly topology: DecodedTopology | null;
  readonly support: DecodedSavedSupport | null;
  readonly magnetization: Float64Array;
  readonly trace?: StudyResultDisplay["trace"];
  readonly label: string;
}

export const SAVED_STUDY_MAGNETIZATION_QUANTITY: AnalyzeSpatialQuantityOption = {
  id: "m",
  label: "Magnetization (m)",
  unit: "1",
  vector: true,
  components: [
    { value: "direction", label: "Direction (HSL)", outputKind: "vector" },
    { value: "x", label: "m_x", outputKind: "scalar" },
    { value: "y", label: "m_y", outputKind: "scalar" },
    { value: "z", label: "m_z", outputKind: "scalar" },
    { value: "magnitude", label: "|m|", outputKind: "scalar" },
  ],
};

/** The explorer and Study inspector open the same pinned product in different views. */
export function buildSavedStudyResultTarget(
  result: StudyStageResult,
  viewSurface: "charts" | "analyze-3d",
  field?: ActiveResultFieldRef,
): OpenAnalyzeForSourceInput {
  const stageId = result.authored_stage_id ?? result.source.step_id;
  const stageResultId = studyResultCacheKey(result);
  const sourceId = `saved-run:${result.source.run_id}:${encodeURIComponent(stageResultId)}`;
  return {
    source: {
      kind: "saved-run",
      id: sourceId,
      runId: result.source.run_id,
      projectId: result.project_id,
      stageResultId,
      studyStageResult: structuredClone(result),
      ...(field ? { discretization: field.discretization === "fem" ? "fem" : "fdm" } : {}),
      label: `${stageId} · ${result.source.case_id} · ${result.source.run_id}`,
    },
    openIntent: "open-result",
    resultId: result.artifact_id,
    datasetRevision: result.artifact_sha256,
    viewId: "magnetization",
    moduleId: "analysis.time-traces",
    focus: { stageId },
    viewSurface,
    splitMode: "solo",
    activeResultFieldRef: { ...(field ?? buildSavedStudyStageResultFieldRef(result)), sourceId },
    availableSpatialQuantities: [SAVED_STUDY_MAGNETIZATION_QUANTITY],
  };
}

export function savedStudyStageResultIdentityKey(
  result: StudyStageResult,
): string {
  return `${result.source.step_id}:${result.source.case_id}:${result.source.attempt_id}`;
}

export function savedStudyStageResultPayloadLeaseId(
  result: StudyStageResult,
): string {
  return `saved-study-result:${studyResultCacheKey(result)}`;
}

export function isSavedStudyStageResultSpatialPayload(
  value: unknown,
): value is SavedStudyStageResultSpatialPayload {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Partial<SavedStudyStageResultSpatialPayload>;
  return (
    candidate.kind === "saved-study-stage-result" &&
    Boolean(candidate.state) &&
    candidate.magnetization instanceof Float64Array
  );
}

export function buildSavedStudyStageResultFieldRef(
  result: StudyStageResult,
  state?: StudyResultStateResource | null,
): ActiveResultFieldRef {
  const stageLabel = result.authored_stage_id ?? result.source.step_id;
  const identityKey = savedStudyStageResultIdentityKey(result);
  const leaseId = savedStudyStageResultPayloadLeaseId(result);
  const discretization: "fdm" | "fem" =
    state?.geometry.kind === "fem" ? "fem" : "fdm";
  const label = state
    ? `${stageLabel} · ${result.source.case_id} · step ${state.step}`
    : `${stageLabel} · ${result.source.case_id} · ${result.source.run_id}`;

  return {
    id: `saved-study-result:${result.project_id}:${result.source.run_id}:${identityKey}:${result.artifact_id}`,
    sourceId: `saved-run:${result.source.run_id}:${identityKey}`,
    sourceKind: "saved-field",
    discretization,
    label,
    runId: result.source.run_id,
    projectId: result.project_id,
    stageId: stageLabel,
    datasetId: `study-result:${identityKey}`,
    datasetRevision: result.artifact_sha256,
    quantityId: "m",
    payloadLeaseId: leaseId,
    studyStageResult: structuredClone(result),
    representation: "phasor",
    component: "z",
    showNodes: false,
    showArrows: true,
    plane: "xy",
    sliceFraction: 0.5,
  };
}

export interface LoadSavedStudyStageResultOptions {
  readonly datasetRegistry?: DerivedDatasetRegistry;
  readonly signal?: AbortSignal;
}

export interface LoadedSavedStudyStageResult {
  readonly state: StudyResultStateResource;
  readonly payload: SavedStudyStageResultSpatialPayload;
  readonly fieldRef: ActiveResultFieldRef;
}

type StudyResultProjectsApi = Pick<
  ControlRoomApi["persistence"]["projects"],
  | "studyResultState"
  | "studyResultTopology"
  | "studyResultSupport"
  | "studyResultMagnetization"
> & Partial<Pick<ControlRoomApi["persistence"]["projects"], "studyResultDisplay">>;

export function hasStudyResultProjectsApi(
  api: ControlRoomApi | null | undefined,
): api is ControlRoomApi & {
  readonly persistence: { readonly projects: StudyResultProjectsApi };
} {
  const projects = api?.persistence?.projects;
  return Boolean(
    projects &&
      typeof projects.studyResultState === "function" &&
      typeof projects.studyResultTopology === "function" &&
      typeof projects.studyResultSupport === "function" &&
      typeof projects.studyResultMagnetization === "function",
  );
}

/**
 * Loads a selected saved `StudyStageResult` state descriptor, topology,
 * magnetic support, and magnetization, stores the heavy buffers in
 * `DerivedDatasetRegistry` under its canonical identity lease, and returns the
 * `ActiveResultFieldRef` ready for Analyze 3D/2D.
 */
export async function loadSavedStudyStageResultIntoCache(
  api: { readonly persistence: { readonly projects: StudyResultProjectsApi } },
  result: StudyStageResult,
  options: LoadSavedStudyStageResultOptions = {},
): Promise<LoadedSavedStudyStageResult> {
  const registry = options.datasetRegistry ?? derivedDatasetRegistry;
  const leaseId = savedStudyStageResultPayloadLeaseId(result);
  const cached = registry.getPayload(leaseId);
  if (isSavedStudyStageResultSpatialPayload(cached)) {
    return {
      state: cached.state,
      payload: cached,
      fieldRef: buildSavedStudyStageResultFieldRef(result, cached.state),
    };
  }

  const projects = api.persistence.projects;
  const state = await projects.studyResultState(result, {
    signal: options.signal,
  });
  const [topology, support, display] = await Promise.all([
    projects.studyResultTopology(state, { signal: options.signal }),
    projects.studyResultSupport(state, { signal: options.signal }),
    projects.studyResultDisplay
      ? projects.studyResultDisplay(state, { signal: options.signal })
      : projects.studyResultMagnetization(state, { signal: options.signal })
          .then((samples): StudyResultDisplay => ({ samples })),
  ]);

  const stageLabel = result.authored_stage_id ?? result.source.step_id;
  const payload: SavedStudyStageResultSpatialPayload = {
    kind: "saved-study-stage-result",
    state,
    topology,
    support,
    magnetization: display.samples,
    ...(display.trace ? { trace: display.trace } : {}),
    label: `${stageLabel} · ${result.source.case_id} · step ${state.step}`,
  };
  registry.putPayload(leaseId, payload);

  return {
    state,
    payload,
    fieldRef: buildSavedStudyStageResultFieldRef(result, state),
  };
}

"use client";

import { useCallback, useEffect, useMemo, useRef } from "react";
import { fieldCatalogResourceKey, fieldCatalogRevisionKey } from "./fieldCatalogScope";

import {
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V3_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
  ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH,
  ANALYSIS_FREQUENCY_RESPONSE_MAGNETIC_SWEEP_V1_PATH,
  ANALYSIS_HYSTERESIS_POINTS_PATH,
  ANALYSIS_HYSTERESIS_METRICS_PATH,
  ANALYSIS_HYSTERESIS_SATURATION_PATH,
  ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH,
  ANALYSIS_HYSTERESIS_BOOKMARKS_PATH,
  ANALYSIS_HYSTERESIS_BRANCHES_PATH,
  ANALYSIS_HYSTERESIS_FAMILY_PATH,
  ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH,
  ANALYSIS_HYSTERESIS_POINT_PATH,
  ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH,
  ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH,
  ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH,
  ANALYSIS_HYSTERESIS_SUPERVISOR_LOG_PATH,
  ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH,
  DATA_FIELD_META_PATH,
  DATA_ARTIFACTS_PATH,
  DATA_FIELDS_PATH,
  DATA_QUANTITIES_PATH,
  DATA_SCALARS_PATH,
  DATA_TABLE_COLUMNS_PATH,
  DATA_TABLE_PATH,
  DATA_TABLE_ROWS_PATH,
  DATA_TABLES_PATH,
  DIAGNOSTICS_CPU_PATH,
  DIAGNOSTICS_ENGINE_LOG_PATH,
  DIAGNOSTICS_GPU_PATH,
  DIAGNOSTICS_RUN_PERFORMANCE_PATH,
  DIAGNOSTICS_SOLVER_PROFILE_PATH,
  MESHING_PERIODIC_PAIRS_PATH,
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  MESHING_BUILDS_CURRENT_PATH,
  MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
  MESHING_SUMMARY_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
  MODEL_SCENE_PATH,
  PERSISTENCE_CHECKPOINT_PATH,
  PERSISTENCE_CHECKPOINTS_PATH,
  SIMULATION_COMMAND_DETAIL_PATH,
  SIMULATION_COMMANDS_PATH,
  SIMULATION_OBJECT_METRICS_PATH,
  SIMULATION_RUN_CURRENT_PATH,
  SIMULATION_RUN_PATH,
  SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH,
  SIMULATION_STAGE_HYSTERESIS_ORIENTATION_PATH,
  SIMULATION_STAGE_HYSTERESIS_PLAN_PATH,
  SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH,
  SIMULATION_STAGE_HYSTERESIS_PROTOCOL_PATH,
  SIMULATION_STAGE_HYSTERESIS_SATURATION_PATH,
  SIMULATION_STAGE_HYSTERESIS_SETTLE_PIPELINE_PATH,
  SIMULATION_SOLVER_ENERGIES_CURRENT_PATH,
  SIMULATION_SOLVER_ENERGIES_HISTORY_PATH,
  SIMULATION_SOLVER_STATUS_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
} from "../api/apiPaths";
import { ControlRoomApiError, PERFORMANCE_OBSERVATION_BUSY_CODE } from "../api/ControlRoomApi";
import {
  describeSessionAuthoringDiscretization,
  hasSessionActiveLaneDeclaration,
  projectFlatActiveLaneDiscretization,
  resolveSessionDiscretization,
  type SessionDiscretizationCapabilitiesProjection,
} from "./sessionDiscretization";
import type {
  BinaryResourceResult,
  ArtifactResource,
  CommandQueueStatusResource,
  CommandDetailResource,
  CheckpointEntry,
  CheckpointListResource,
  CurrentRunResource,
  EngineLogResource,
  FieldCatalogResource,
  QuantityCatalogResource,
  ResourceRevision,
  FieldMetaResource,
  FieldMetaQuery,
  CpuTelemetryResource,
  GpuTelemetryResource,
  RunPerformanceResource,
  LiveStatusResource,
  FrequencyDomainFieldResource,
  FrequencyDomainJsonArtifactResource,
  FrequencyDomainManifestResource,
  FrequencyDomainSweepProgressResource,
  FrequencyDomainTextArtifactResource,
  JsonObject,
  JsonValue,
  MagneticResponseSweepResource,
  MeshPeriodicPairsResource,
  ModelReadinessResource,
  ObjectMetricsResource,
  SolverEnergyCurrentResource,
  SolverEnergyHistoryResource,
  SolverProfileResource,
  SolverStatusResource,
  StageExecutionResource,
  ScalarWindowQuery,
  ScalarWindowResource,
  TableColumnMeta,
  TableListResource,
  TableResource,
  TableSeriesResponseMetadata,
  TableRowsQuery,
  TableRowsResource,
  HysteresisAdaptiveRefinementResource,
  HysteresisAngularFamilyResource,
  HysteresisBookmarksResource,
  HysteresisBranchesResource,
  HysteresisBranchSchema,
  HysteresisMinorLoopsResource,
  HysteresisMinorLoopSchema,
  HysteresisPointSchema,
  HysteresisPointsResource,
  HysteresisMetricsResource,
  HysteresisReversalFieldsResource,
  HysteresisExecutionTreeResource,
  HysteresisOrientationSchema,
  HysteresisProgressSchema,
  HysteresisProtocolSchema,
  HysteresisSaturationResource,
  HysteresisSettlePipelineSchema,
  HysteresisSettleTraceEntrySchema,
  HysteresisSettleTraceResource,
  HysteresisSupervisorLogResource,
  HysteresisStagePlanSchema,
  HysteresisStageSaturationSchema,
  TopologicalChargeQuery,
  TopologicalChargeResource,
} from "../api/apiTypes";
import { normalizeQuantityIdOrDefault } from "../api/quantityIds";
import type { DecodedTableRows } from "../api/codecs";
import { useKernel } from "../KernelContext";
import {
  createSolverTraceObserver,
  solverTraceNow,
} from "../diagnostics/solverTrace";
import { tableRowsMinRefetchIntervalMs } from "../realtime/communicationPolicy";

import {
  useGeometryValidationResource,
  useMeshBuildCurrent,
  useMeshBuildLatestSuccessful,
  useMeshSharedDomainManifestResource,
  useMeshSummaryResource,
  useSceneResource,
  useScriptSceneReady,
} from "./geometryLifecycleResources";
import {
  SESSION_STATUS_RESOURCE_KEY,
  useSessionStatusSelector,
} from "./useSessionStatus";
import { emitResourceLoadFailed } from "./resourceLoadFailure";
import type { ResourceResult } from "./resourceTypes";
import type { ResourceRetryPolicy } from "./ResourceRuntimeStore";
import { useResource } from "./useResource";
import { sessionScopedResourceKey, type SessionResourceIdentity } from "./sessionResourceIdentity";
import { useSessionScopedResourceKey } from "./useSessionScopedResourceKey";
import { hasCurrentSimulationRun } from "./simulationResourceAvailability";

/** Browser trace state is bounded and mutates only on sampled profile events. */
export const solverTraceObserver = createSolverTraceObserver();

export function ignoreMissingResource<T>(error: unknown): T | null {
  if (error instanceof ControlRoomApiError && error.status === 404) {
    return null;
  }
  throw error;
}

function shouldNotifyMeshPeriodicPairsFailure(error: unknown): boolean {
  return !(
    error &&
    typeof error === "object" &&
    "name" in error &&
    (error as { name?: unknown }).name === "TimeoutError"
  );
}

function ignoreMissingFieldMetaResource<T>({
  bus,
  error,
  resourceKey,
}: {
  bus: ReturnType<typeof useKernel>["bus"];
  error: unknown;
  resourceKey: string;
}): T | null {
  if (error instanceof ControlRoomApiError && error.status === 404) {
    emitResourceLoadFailed({
      bus,
      error,
      resourceKey,
      revision: null,
      situation: "Loading field metadata for the selected quantity",
    });
    return null;
  }
  throw error;
}

interface RuntimeResourceOptions {
  enabled?: boolean;
}

interface SessionScopedResourceOptions<TData> {
  abortStaleInflight?: boolean;
  enabled?: boolean;
  load: (context: { sessionScopeKey?: string; signal: AbortSignal }) => Promise<TData>;
  minRefetchIntervalMs?: number;
  notifyOnError?: boolean | ((error: unknown) => boolean);
  pauseLoad?: boolean;
  retryPolicy?: ResourceRetryPolicy | null;
  resolveRevision?: (data: TData) => ResourceRevision | null;
  resourceKey: string;
}

function useSessionScopedResource<TData>({
  enabled = true,
  resourceKey: unscopedResourceKey,
  ...options
}: SessionScopedResourceOptions<TData>) {
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  return useResource<TData>({
    ...options,
    enabled: enabled && sessionIdentity !== null,
    resourceKey,
  });
}

interface RuntimeCommandControlResourceOptions extends RuntimeResourceOptions {
  includeSharedDomainReadiness?: boolean;
  includeStageExecution?: boolean;
}

export const STUDY_RUNTIME_CONTROL_RESOURCE_KEYS = [
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  MESHING_BUILDS_CURRENT_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
  SESSION_STATUS_RESOURCE_KEY,
  SIMULATION_COMMANDS_PATH,
  SIMULATION_SOLVER_STATUS_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
] as const;

const RUNTIME_COMMAND_CONTROL_STATUS_RESOURCE_KEYS = [
  "command_completion_revision",
  "commands_revision",
  "domain_generation_id",
  "mesh_build_revision",
  "mesh_revision",
  "region_coefficients_revision",
  "region_initial_state_revision",
  "region_membership_revision",
  "region_topology_revision",
  "scene_revision",
  "stages_revision",
] as const satisfies ReadonlyArray<keyof LiveStatusResource["resources"]>;

type StudyRuntimeCommandSessionStatus = {
  capabilities: Pick<
    LiveStatusResource["capabilities"],
    "binary_fields" | "explicit_topology"
  > & SessionDiscretizationCapabilitiesProjection;
  domain: Pick<LiveStatusResource["domain"], "discretization">;
  resources: Pick<
    LiveStatusResource["resources"],
    | "artifact_revision"
    | "artifacts_revision"
    | (typeof RUNTIME_COMMAND_CONTROL_STATUS_RESOURCE_KEYS)[number]
  >;
  run: Pick<NonNullable<LiveStatusResource["run"]>, "run_id"> | null;
  session: Pick<LiveStatusResource["session"], "session_epoch" | "session_id">;
};

export function selectStudyRuntimeCommandSessionStatus(status: {
  data: LiveStatusResource | null;
}): StudyRuntimeCommandSessionStatus | null {
  if (!status.data) return null;
  const capabilities: StudyRuntimeCommandSessionStatus["capabilities"] = {
    binary_fields: status.data.capabilities?.binary_fields ?? false,
    explicit_topology: status.data.capabilities?.explicit_topology ?? false,
  };
  const sourceCapabilities = status.data.capabilities;
  const flatLane = projectFlatActiveLaneDiscretization(sourceCapabilities);
  if (
    Object.prototype.hasOwnProperty.call(
      sourceCapabilities ?? {},
      "active_lane",
    )
  ) {
    capabilities.active_lane = sourceCapabilities?.active_lane ?? null;
  }
  if (flatLane) capabilities.active_lane_discretization = flatLane.value;
  return {
    capabilities,
    domain: {
      discretization: status.data.domain.discretization,
    },
    resources: {
      artifact_revision: status.data.resources.artifact_revision,
      artifacts_revision: status.data.resources.artifacts_revision,
      command_completion_revision:
        status.data.resources.command_completion_revision,
      commands_revision: status.data.resources.commands_revision,
      domain_generation_id: status.data.resources.domain_generation_id,
      mesh_build_revision: status.data.resources.mesh_build_revision,
      mesh_revision: status.data.resources.mesh_revision,
      region_coefficients_revision: status.data.resources.region_coefficients_revision,
      region_initial_state_revision: status.data.resources.region_initial_state_revision,
      region_membership_revision: status.data.resources.region_membership_revision,
      region_topology_revision: status.data.resources.region_topology_revision,
      scene_revision: status.data.resources.scene_revision,
      stages_revision: status.data.resources.stages_revision,
    },
    run: status.data.run ? { run_id: status.data.run.run_id } : null,
    session: {
      session_epoch: status.data.session.session_epoch,
      session_id: status.data.session.session_id,
    },
  };
}

export function studyRuntimeCommandSessionStatusEquals(
  previous: StudyRuntimeCommandSessionStatus | null,
  next: StudyRuntimeCommandSessionStatus | null,
): boolean {
  if (previous === next) return true;
  if (!previous || !next) return previous === next;
  return (
    Object.prototype.hasOwnProperty.call(previous.capabilities, "active_lane") ===
      Object.prototype.hasOwnProperty.call(next.capabilities, "active_lane") &&
    previous.capabilities.active_lane?.resolved?.discretization ===
      next.capabilities.active_lane?.resolved?.discretization &&
    Object.prototype.hasOwnProperty.call(
      previous.capabilities,
      "active_lane_discretization",
    ) ===
      Object.prototype.hasOwnProperty.call(
        next.capabilities,
        "active_lane_discretization",
      ) &&
    previous.capabilities.active_lane_discretization ===
      next.capabilities.active_lane_discretization &&
    previous.capabilities.binary_fields === next.capabilities.binary_fields &&
    previous.capabilities.explicit_topology ===
      next.capabilities.explicit_topology &&
    hasPublishedFemMeshEvidence(previous) === hasPublishedFemMeshEvidence(next) &&
    previous.domain.discretization === next.domain.discretization &&
    previous.resources.artifact_revision === next.resources.artifact_revision &&
    previous.resources.artifacts_revision === next.resources.artifacts_revision &&
    RUNTIME_COMMAND_CONTROL_STATUS_RESOURCE_KEYS.every(
      (key) => previous.resources[key] === next.resources[key],
    ) &&
    previous.run?.run_id === next.run?.run_id &&
    previous.session.session_id === next.session.session_id &&
    previous.session.session_epoch === next.session.session_epoch
  );
}

export function selectRuntimeCommandControlSessionStatus(status: {
  data: LiveStatusResource | null;
}): LiveStatusResource | null {
  return status.data;
}

export function runtimeCommandControlSessionStatusEquals(
  previous: LiveStatusResource | null,
  next: LiveStatusResource | null,
): boolean {
  if (previous === next) return true;
  if (!previous || !next) return previous === next;
  const previousCapabilities = previous.capabilities as
    LiveStatusResource["capabilities"] & SessionDiscretizationCapabilitiesProjection;
  const nextCapabilities = next.capabilities as
    LiveStatusResource["capabilities"] & SessionDiscretizationCapabilitiesProjection;
  if (
    Object.prototype.hasOwnProperty.call(
      previousCapabilities,
      "active_lane",
    ) !==
      Object.prototype.hasOwnProperty.call(nextCapabilities, "active_lane") ||
    resolveSessionDiscretization(previous) !==
      resolveSessionDiscretization(next)
  ) {
    return false;
  }
  const previousFlatLane =
    projectFlatActiveLaneDiscretization(previousCapabilities);
  const nextFlatLane = projectFlatActiveLaneDiscretization(nextCapabilities);
  if (
    Boolean(previousFlatLane) !== Boolean(nextFlatLane) ||
    previousFlatLane?.value !== nextFlatLane?.value
  ) {
    return false;
  }
  if (previous.capabilities.binary_fields !== next.capabilities.binary_fields) {
    return false;
  }
  if (
    previous.capabilities.explicit_topology !==
    next.capabilities.explicit_topology
  ) {
    return false;
  }
  if (hasPublishedFemMeshEvidence(previous) !== hasPublishedFemMeshEvidence(next)) {
    return false;
  }
  if (previous.domain.discretization !== next.domain.discretization) {
    return false;
  }
  if (previous.session.session_id !== next.session.session_id) {
    return false;
  }
  if (previous.session.session_epoch !== next.session.session_epoch) {
    return false;
  }
  if (previous.run?.run_id !== next.run?.run_id) {
    return false;
  }

  return RUNTIME_COMMAND_CONTROL_STATUS_RESOURCE_KEYS.every(
    (key) => previous.resources[key] === next.resources[key],
  );
}

export function shouldLoadRuntimeStageExecution(
  enabled: boolean,
  status:
    | {
        resources: Pick<
          LiveStatusResource["resources"],
          "stages_revision"
        >;
      }
    | null
    | undefined,
): boolean {
  if (!enabled) return false;
  return hasPositiveRevision(status?.resources.stages_revision);
}

export function shouldLoadRuntimeCommandQueue(
  enabled: boolean,
  status:
    | {
        resources: Pick<
          LiveStatusResource["resources"],
          "commands_revision"
        >;
      }
    | null
    | undefined,
): boolean {
  if (!enabled) return false;
  return hasPositiveRevision(status?.resources.commands_revision);
}

export function shouldLoadRuntimeMeshBuild(
  enabled: boolean,
  status:
    | {
        resources: Pick<
          LiveStatusResource["resources"],
          "mesh_build_revision"
        >;
      }
    | null
    | undefined,
): boolean {
  if (!enabled) return false;
  return hasPositiveRevision(status?.resources.mesh_build_revision);
}

export function shouldLoadRuntimeMeshSummary(
  enabled: boolean,
  status:
    | {
        resources: Pick<
          LiveStatusResource["resources"],
          "mesh_build_revision" | "mesh_revision"
        >;
      }
    | null
    | undefined,
): boolean {
  if (!enabled) return false;
  return (
    hasPositiveRevision(status?.resources.mesh_revision) ||
    hasPositiveRevision(status?.resources.mesh_build_revision)
  );
}

type PublishedFemMeshStatus = {
  capabilities: Pick<LiveStatusResource["capabilities"], "explicit_topology"> &
    SessionDiscretizationCapabilitiesProjection;
  domain: Pick<LiveStatusResource["domain"], "discretization">;
  resources: Pick<LiveStatusResource["resources"], "mesh_revision"> &
    Partial<Pick<LiveStatusResource["resources"], "domain_generation_id">>;
};

/** Published topology permits inspection, never solver execution or physics. */
export function hasPublishedFemMeshEvidence(
  status: PublishedFemMeshStatus | null | undefined,
): boolean {
  if (!status || status.capabilities.explicit_topology !== true ||
      status.domain.discretization !== "fem" ||
      !(hasPositiveRevision(status.resources.mesh_revision) ||
        hasPositiveRevision(status.resources.domain_generation_id))) return false;
  // Retained DomainMeta and legacy lane hints alone are not a publication proof.
  const activeLane = status.capabilities.active_lane;
  if (!activeLane) return false;
  if (activeLane.resolved != null) {
    const resolved = describeSessionAuthoringDiscretization({
      capabilities: { active_lane: { authored: activeLane.resolved } },
    });
    return resolved.state === "known" && resolved.method === "fem";
  }
  if (activeLane.resolved !== null || !activeLane.authored) return false;
  const authored = describeSessionAuthoringDiscretization(status);
  return authored.state === "known" && authored.method === "fem";
}

export function shouldLoadRuntimeMeshManifest(
  enabled: boolean,
  status: PublishedFemMeshStatus | null | undefined,
): boolean {
  if (!enabled || !status) return false;
  const laneDeclared = hasSessionActiveLaneDeclaration(status);
  const lane = resolveSessionDiscretization(status);
  const requiresSharedDomain = laneDeclared
    ? lane === "fem" || hasPublishedFemMeshEvidence(status)
    : status.capabilities.explicit_topology || lane === "fem";
  return (
    requiresSharedDomain &&
    (hasPositiveRevision(status.resources.mesh_revision) ||
      hasPositiveRevision(status.resources.domain_generation_id))
  );
}

export function shouldLoadRuntimeCurrentRun(
  enabled: boolean,
  status: { run?: unknown | null } | null | undefined,
): boolean {
  if (!enabled) return false;
  return status?.run != null;
}

export function shouldLoadRuntimeScalars(
  enabled: boolean,
  status:
    | {
        resources: Pick<
          LiveStatusResource["resources"],
          "scalars_revision"
        >;
      }
    | null
    | undefined,
): boolean {
  if (!enabled) return false;
  return hasPositiveRevision(status?.resources.scalars_revision);
}

type SolverEnergyReadinessStatus = Pick<
  LiveStatusResource,
  "resources" | "session" | "run" | "solver_energy_current_available"
>;

type SolverEnergyStatusRevision = {
  available: boolean;
  revision: string;
  sourceIdentity: string;
};

type SourceScopedSolverEnergyCurrentResource = SolverEnergyCurrentResource & {
  source_identity: string;
};

export function shouldLoadSolverEnergyCurrent(
  enabled: boolean,
  status: SolverEnergyReadinessStatus | null | undefined,
): boolean {
  return enabled && status?.solver_energy_current_available === true;
}

export function solverEnergyCurrentStatusForResource(
  status: SolverEnergyReadinessStatus,
): string {
  return JSON.stringify([
    status.session.session_id,
    status.session.session_epoch,
    status.session.request_scope_epoch,
    status.run?.run_id ?? null,
    status.resources.stages_revision,
  ]);
}

export function solverEnergyCurrentStatusRevision(
  status: SolverEnergyReadinessStatus,
): string {
  return JSON.stringify([
    solverEnergyCurrentStatusForResource(status),
    status.resources.scalars_revision,
    status.resources.fields_revision,
    status.resources.stages_revision,
    status.solver_energy_current_available === true,
  ]);
}

export function solverEnergyCurrentDataForStatus<
  TData extends { source_identity: string },
>(
  data: TData | null | undefined,
  status:
    | SolverEnergyReadinessStatus
    | SolverEnergyStatusRevision
    | null
    | undefined,
): TData | null {
  if (!data || !status) return null;
  if ("available" in status
    ? !status.available
    : status.solver_energy_current_available !== true) {
    return null;
  }
  const sourceIdentity =
    "sourceIdentity" in status
      ? status.sourceIdentity
      : solverEnergyCurrentStatusForResource(status);
  return data.source_identity === sourceIdentity ? data : null;
}

function solverEnergyStatusRevisionsEqual(
  previous: SolverEnergyStatusRevision | null,
  next: SolverEnergyStatusRevision | null,
): boolean {
  return (
    previous?.available === next?.available &&
    previous?.revision === next?.revision &&
    previous?.sourceIdentity === next?.sourceIdentity
  );
}

export function shouldLoadFrequencyDomainManifest(
  enabled: boolean,
  status:
    | {
        resources: Pick<
          LiveStatusResource["resources"],
          "artifact_revision" | "artifacts_revision" | "stages_revision"
        >;
      }
    | null
    | undefined,
): boolean {
  if (!enabled) return false;
  return (
    hasPositiveRevision(status?.resources.artifact_revision) ||
    hasPositiveRevision(status?.resources.artifacts_revision) ||
    hasPositiveRevision(status?.resources.stages_revision)
  );
}

export function frequencyDomainManifestRevision(
  data: FrequencyDomainManifestResource | null,
): string | null {
  if (!data) return null;
  const progress = data.response_progress;
  const cancelRequested = data.response_cancel_requested;
  const resultManifest = data.result_manifest;
  return [
    data.schema_version,
    data.response.status,
    data.eigenmodes.status,
    progress
      ? `progress:${frequencyDomainSweepProgressRevision(progress)}`
      : "progress:null",
    cancelRequested
      ? `cancel:${frequencyDomainSweepProgressRevision(cancelRequested)}`
      : "cancel:null",
    resultManifest
      ? `result:${resultManifest.status}:${resultManifest.artifact_path}:${resultManifest.resource_key}`
      : "result:null",
  ].join("|");
}

export function frequencyDomainSweepProgressRevision(
  data: FrequencyDomainSweepProgressResource | null,
): string | null {
  return data
    ? [
        data.status,
        data.state,
        data.complete,
        data.completed_frequency_points,
        data.total_frequency_points,
        data.current_frequency_hz,
        data.frequency_min_hz,
        data.frequency_max_hz,
        data.demag_mode,
        data.progress_json,
        data.written_frequency_point_artifacts,
        data.partial_artifacts_available,
        data.latest_artifact_manifest_path,
      ].join(":")
    : null;
}

type FrequencyDomainArtifactGenerationMetadata = Pick<
  FrequencyDomainJsonArtifactResource,
  "generation_id" | "generation_status"
>;

export function frequencyDomainTextArtifactRevision(
  data: (FrequencyDomainTextArtifactResource & FrequencyDomainArtifactGenerationMetadata) | null,
): string | null {
  if (!data) return null;
  const text = data.text ?? "";
  let checksum = 0;
  for (let index = 0; index < text.length; index += 1) {
    checksum = Math.imul(31, checksum) + text.charCodeAt(index);
    checksum >>>= 0;
  }
  return JSON.stringify([
    data.schema_version,
    data.status,
    data.artifact_path,
    data.resource_key,
    data.content_type,
    data.revision ?? "",
    data.content_digest ?? "",
    data.artifact_set_id ?? "",
    data.session_id ?? "",
    data.run_id ?? "",
    data.stage_id ?? "",
    data.mesh_generation_id ?? "",
    data.generation_id ?? "",
    data.generation_status ?? "",
    data.path_metadata == null ? "" : JSON.stringify(data.path_metadata),
    data.missing_reason ?? "",
    text.length,
    checksum.toString(16),
  ]);
}

export function frequencyDomainJsonArtifactRevision(
  data: Pick<
    FrequencyDomainJsonArtifactResource,
    | "artifact_path"
    | "artifact_set_id"
    | "session_id"
    | "content_digest"
    | "mesh_generation_id"
    | "missing_reason"
    | "revision"
    | "run_id"
    | "stage_id"
    | "status"
  > & FrequencyDomainArtifactGenerationMetadata | null,
): string | null {
  if (!data) return null;
  return JSON.stringify([
    data.status,
    data.artifact_path,
    data.artifact_set_id ?? "",
    data.session_id ?? "",
    data.revision ?? "",
    data.content_digest ?? "",
    data.run_id ?? "",
    data.stage_id ?? "",
    data.mesh_generation_id ?? "",
    data.generation_id ?? "",
    data.generation_status ?? "",
    data.missing_reason ?? "",
  ]);
}

export function frequencyDomainFieldRevision(
  data: Pick<
    FrequencyDomainFieldResource,
    "artifact_path" | "content_digest" | "missing_reason" | "revision" | "status"
  > | null,
): string | null {
  if (!data) return null;
  return [
    data.status,
    data.artifact_path,
    data.revision ?? "",
    data.content_digest ?? "",
    data.missing_reason ?? "",
  ].join(":");
}

export function frequencyDomainJsonArtifactPayload(
  data: FrequencyDomainJsonArtifactResource | JsonValue | null,
): JsonValue | null {
  const payload =
    data && typeof data === "object" && !Array.isArray(data) && "payload" in data
      ? data.payload
      : data;
  return jsonArtifactValue(payload) ?? null;
}

function jsonArtifactValue(value: unknown): JsonValue | undefined {
  if (
    value === null ||
    typeof value === "boolean" ||
    typeof value === "number" ||
    typeof value === "string"
  ) {
    return value;
  }
  if (Array.isArray(value)) {
    const items: JsonValue[] = [];
    for (const item of value) {
      const converted = jsonArtifactValue(item);
      if (converted !== undefined) items.push(converted);
    }
    return items;
  }
  if (!value || typeof value !== "object") return undefined;
  const object: JsonObject = {};
  for (const [key, entry] of Object.entries(value)) {
    const converted = jsonArtifactValue(entry);
    if (converted !== undefined) object[key] = converted;
  }
  return object;
}

function hasPositiveRevision(
  revision: number | string | null | undefined,
): boolean {
  return (
    (typeof revision === "number" && revision > 0) ||
    (typeof revision === "string" && /^[1-9]\d*$/.test(revision))
  );
}

export function useCommandQueueResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    SIMULATION_COMMANDS_PATH,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.commands.list({ sessionScopeKey, signal }),
    [api],
  );

  return useResource<CommandQueueStatusResource>({
    enabled: enabled && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useCommandDetailResource(
  commandId: string | null | undefined,
) {
  const { api } = useKernel();
  const unscopedResourceKey = commandId
    ? SIMULATION_COMMAND_DETAIL_PATH.replace("{command_id}", commandId)
    : `${SIMULATION_COMMANDS_PATH}:none`;
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      commandId
        ? api.commands
            .detail(commandId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<CommandDetailResource>)
        : Promise.resolve(null),
    [api, commandId],
  );

  return useResource<CommandDetailResource | null>({
    enabled: Boolean(commandId) && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data?.seq ?? null,
    resourceKey,
  });
}

export function useCurrentRunResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    SIMULATION_RUN_CURRENT_PATH,
  );
  const runAvailable = useSessionStatusSelector(
    (status) => hasCurrentSimulationRun(status.data),
    { enabled: sessionIdentity !== null },
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.simulation
        .currentRun({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<CurrentRunResource>),
    [api],
  );

  return useResource<CurrentRunResource | null>({
    enabled: enabled && sessionIdentity !== null && runAvailable,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useResultContextRunResource(
  runId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const unscopedResourceKey = runId
    ? SIMULATION_RUN_PATH.replace("{run_id}", runId)
    : `${SIMULATION_RUN_PATH}:none`;
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      runId
        ? api.simulation
            .run(runId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<CurrentRunResource>)
        : Promise.resolve(null),
    [api, runId],
  );

  return useResource<CurrentRunResource | null>({
    enabled: enabled && Boolean(runId) && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export interface StageExecutionSessionIdentity {
  runId: string | null;
  sessionEpoch: string;
  sessionId: string;
}

type StageExecutionSessionStatus = Pick<
  ResourceResult<LiveStatusResource>,
  "data" | "status"
>;

function nonEmptyStageExecutionIdentityValue(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

export function selectStageExecutionSessionIdentity(
  status: StageExecutionSessionStatus,
): StageExecutionSessionIdentity | null {
  // A retained status snapshot keeps its last-good identity during refresh failure;
  // the stage payload is still exposed only after an exact tuple match.
  if (
    !status.data ||
    (status.status !== "ready" && status.status !== "stale" &&
      status.status !== "error")
  ) return null;

  const sessionId = nonEmptyStageExecutionIdentityValue(
    status.data.session?.session_id,
  );
  const sessionEpoch = nonEmptyStageExecutionIdentityValue(
    status.data.session?.session_epoch,
  );
  if (!sessionId || !sessionEpoch) return null;

  let runId: string | null;
  if (status.data.run === null) {
    runId = null;
  } else {
    runId = nonEmptyStageExecutionIdentityValue(status.data.run?.run_id);
    if (!runId) return null;
  }

  return { runId, sessionEpoch, sessionId };
}

export function stageExecutionSessionIdentityEquals(
  previous: StageExecutionSessionIdentity | null,
  next: StageExecutionSessionIdentity | null,
): boolean {
  return (
    previous === next ||
    (previous !== null &&
      next !== null &&
      previous.runId === next.runId &&
      previous.sessionEpoch === next.sessionEpoch &&
      previous.sessionId === next.sessionId)
  );
}

export function stageExecutionMatchesSessionIdentity(
  stageExecution: StageExecutionResource | null,
  identity: StageExecutionSessionIdentity | null,
): boolean {
  return (
    stageExecution !== null &&
    identity !== null &&
    stageExecution.session_id === identity.sessionId &&
    stageExecution.session_epoch === identity.sessionEpoch &&
    stageExecution.run_id === identity.runId
  );
}

export function completedResponseSweepRefresh(
  execution: StageExecutionResource,
  scope: SessionResourceIdentity,
): { resourceKey: string; revision: string } | null {
  if (
    !execution.run_id ||
    execution.session_id !== scope.sessionId ||
    execution.session_epoch !== scope.sessionEpoch ||
    execution.request_scope_epoch !== scope.requestScopeEpoch
  ) return null;

  const published = execution.stages.findLast((stage) =>
    stage.status === "completed" &&
    (stage.kind === "frequency_response" || stage.kind === "flat_frequency_response"),
  );
  if (!published?.stage_id) return null;
  return {
    resourceKey: sessionScopedResourceKey(
      scope,
      ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
    ),
    revision: `response-published:${JSON.stringify([
      execution.run_id,
      published.stage_id,
      published.completed_at_unix_ms,
    ])}`,
  };
}

function stageExecutionIdentityRefreshRevision(
  identity: StageExecutionSessionIdentity,
): string {
  // This is a local cache invalidation token, separate from payload revision.
  return `stage-execution-identity:${JSON.stringify([
    identity.sessionId,
    identity.sessionEpoch,
    identity.runId,
  ])}`;
}

class StageIdentityPending extends Error {
  readonly code = "not_ready";
}

function notifyStageFailure(error: unknown): boolean {
  return !(error instanceof StageIdentityPending);
}

export function useStageExecutionResource({
  enabled = true,
}: RuntimeResourceOptions = {}): ResourceResult<StageExecutionResource | null> {
  const { api, resources } = useKernel();
  const { resourceKey, sessionIdentity: resourceSessionIdentity } = useSessionScopedResourceKey(
    SIMULATION_STAGES_EXECUTION_PATH,
  );
  const sessionIdentity = useSessionStatusSelector(
    selectStageExecutionSessionIdentity,
    {
      enabled: enabled && resourceSessionIdentity !== null,
      isEqual: stageExecutionSessionIdentityEquals,
    },
  );
  const requestedIdentityRef =
    useRef<StageExecutionSessionIdentity | null>(null);
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.simulation.stages
        .execution({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<StageExecutionResource>)
        .then((data) => {
          if (data !== null && sessionIdentity !== null &&
              !stageExecutionMatchesSessionIdentity(data, sessionIdentity)) {
            // A successful GET can race the server's run transition. Do not
            // settle this external revision with another run's snapshot;
            // the shared runtime applies its bounded materialization retry.
            throw new StageIdentityPending("Stage execution has not reached the current run identity");
          }
          return data;
        }),
    [api, sessionIdentity],
  );

  const stageExecutionResource = useResource<StageExecutionResource | null>({
    enabled: enabled && resourceSessionIdentity !== null && sessionIdentity !== null,
    notifyOnError: notifyStageFailure,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
  const {
    data: stageExecutionData,
    status: stageExecutionStatus,
  } = stageExecutionResource;

  useEffect(() => {
    if (!sessionIdentity) return;

    const readyDataMatches =
      stageExecutionStatus === "ready" &&
      stageExecutionMatchesSessionIdentity(
        stageExecutionData,
        sessionIdentity,
      );
    if (readyDataMatches) {
      requestedIdentityRef.current = sessionIdentity;
      return;
    }

    if (
      !stageExecutionSessionIdentityEquals(
        requestedIdentityRef.current,
        sessionIdentity,
      )
    ) {
      const firstIdentity = requestedIdentityRef.current === null;
      requestedIdentityRef.current = sessionIdentity;
      // Let useResource's normal, deduplicated loader satisfy the first
      // unsettled identity. A settled cache can belong to another run, so
      // advance the shared resource revision when it needs refreshing.
      if (firstIdentity && stageExecutionStatus === "loading") return;
      resources.invalidate(
        resourceKey,
        stageExecutionIdentityRefreshRevision(sessionIdentity),
      );
      return;
    }

    if (
      stageExecutionStatus === "ready" &&
      stageExecutionData !== null &&
      !stageExecutionMatchesSessionIdentity(stageExecutionData, sessionIdentity)
    ) {
      resources.invalidate(
        resourceKey,
        stageExecutionIdentityRefreshRevision(sessionIdentity),
      );
    }
  }, [
    sessionIdentity,
    stageExecutionData,
    stageExecutionStatus,
    resourceKey,
    resources,
  ]);

  const stageExecutionStatusCanRetainData =
    stageExecutionResource.status === "ready" ||
    stageExecutionResource.status === "stale" ||
    stageExecutionResource.status === "error";
  const stageExecutionMatches =
    sessionIdentity !== null &&
    stageExecutionStatusCanRetainData &&
    stageExecutionMatchesSessionIdentity(
      stageExecutionResource.data,
      sessionIdentity,
    );
  // A pre-Compute sweep may be cached as missing. Stage completion is also
  // delivered without an individual artifact event. Share one refresh token
  // across every observer, independent of later progress in other stages.
  const publication = enabled && stageExecutionMatches &&
    stageExecutionStatus === "ready" && stageExecutionData && resourceSessionIdentity
    ? completedResponseSweepRefresh(stageExecutionData, resourceSessionIdentity)
    : null;
  const sweepKey = publication?.resourceKey;
  const sweepRevision = publication?.revision;
  useEffect(() => {
    if (sweepKey && sweepRevision) resources.invalidate(sweepKey, sweepRevision);
  }, [resources, sweepKey, sweepRevision]);

  const readyDataMismatch =
    sessionIdentity !== null &&
    stageExecutionResource.status === "ready" &&
    stageExecutionResource.data !== null &&
    !stageExecutionMatchesSessionIdentity(
      stageExecutionResource.data,
      sessionIdentity,
    );

  return {
    ...stageExecutionResource,
    data: stageExecutionMatches ? stageExecutionResource.data : null,
    status: readyDataMismatch ? "loading" : stageExecutionResource.status,
  };
}

export function useArtifactsResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    DATA_ARTIFACTS_PATH,
  );
  const load = useCallback(
    async ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      const response = await api.data.artifacts.list({ sessionScopeKey, signal });
      return Array.isArray(response) ? response : [];
    },
    [api],
  );

  return useResource<ArtifactResource[]>({
    enabled: enabled && sessionIdentity !== null,
    load,
    resolveRevision: (artifacts) =>
      (Array.isArray(artifacts) ? artifacts : [])
        .map((artifact) => {
          const autosave = artifact.stage_autosave;
          return autosave
            ? `${artifact.path}:${autosave.stages.map((stage) => `${stage.stage_id}:${stage.status}:${stage.table_sample_count}:${stage.field_sample_count}`).join(",")}`
            : `${artifact.path}:${artifact.kind}`;
        })
        .join("|"),
    resourceKey,
  });
}

export function useMeshPeriodicPairsResource({
  enabled = true,
  pauseLoad = false,
}: RuntimeResourceOptions & { pauseLoad?: boolean } = {}) {
  const { api } = useKernel();
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    MESHING_PERIODIC_PAIRS_PATH,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.meshing
        .periodicPairs({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<MeshPeriodicPairsResource>),
    [api],
  );

  return useResource<MeshPeriodicPairsResource | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    // Periodic pairs are an optional overlay. Keep the error state for
    // degraded/unavailable consumers without turning its timeout into a
    // viewport-wide resource failure notification. Other failures remain
    // visible to the global error surface.
    notifyOnError: shouldNotifyMeshPeriodicPairsFailure,
    pauseLoad,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisStagePlanResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? SIMULATION_STAGE_HYSTERESIS_PLAN_PATH.replace("{stage_id}", stageId)
    : `${SIMULATION_STAGE_HYSTERESIS_PLAN_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      const plan = api.simulation?.stages?.hysteresis?.plan;
      return stageId && plan
        ? plan(stageId, { sessionScopeKey, signal }).catch(
            ignoreMissingResource<HysteresisStagePlanSchema>,
          )
        : Promise.resolve(null);
    },
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisStagePlanSchema | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisProtocolResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? SIMULATION_STAGE_HYSTERESIS_PROTOCOL_PATH.replace("{stage_id}", stageId)
    : `${SIMULATION_STAGE_HYSTERESIS_PROTOCOL_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.simulation.stages.hysteresis
            .protocol(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisProtocolSchema>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisProtocolSchema | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisStageSaturationResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? SIMULATION_STAGE_HYSTERESIS_SATURATION_PATH.replace(
        "{stage_id}",
        stageId,
      )
    : `${SIMULATION_STAGE_HYSTERESIS_SATURATION_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.simulation.stages.hysteresis
            .saturation(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisStageSaturationSchema>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisStageSaturationSchema | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisOrientationResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? SIMULATION_STAGE_HYSTERESIS_ORIENTATION_PATH.replace("{stage_id}", stageId)
    : `${SIMULATION_STAGE_HYSTERESIS_ORIENTATION_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.simulation.stages.hysteresis
            .orientation(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisOrientationSchema>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisOrientationSchema | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisSettlePipelineResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? SIMULATION_STAGE_HYSTERESIS_SETTLE_PIPELINE_PATH.replace(
        "{stage_id}",
        stageId,
      )
    : `${SIMULATION_STAGE_HYSTERESIS_SETTLE_PIPELINE_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.simulation.stages.hysteresis
            .settlePipeline(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisSettlePipelineSchema>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisSettlePipelineSchema | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisExecutionTreeResource(
  stageId: string | null | undefined,
  {
    after = 3,
    before = 2,
    enabled = true,
    include_bookmarks = true,
    include_snapshots = true,
    include_warnings = true,
    window = "active",
  }: RuntimeResourceOptions & {
    after?: number;
    before?: number;
    include_bookmarks?: boolean;
    include_snapshots?: boolean;
    include_warnings?: boolean;
    window?: string;
  } = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? resolveHysteresisExecutionTreeResourceKey(stageId, {
        after,
        before,
        include_bookmarks,
        include_snapshots,
        include_warnings,
        window,
      })
    : `${SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.simulation.stages.hysteresis
            .executionTree(
              stageId,
              {
                after,
                before,
                include_bookmarks,
                include_snapshots,
                include_warnings,
                window,
              },
              { sessionScopeKey, signal },
            )
            .catch(ignoreMissingResource<HysteresisExecutionTreeResource>)
        : Promise.resolve(null),
    [
      after,
      api,
      before,
      include_bookmarks,
      include_snapshots,
      include_warnings,
      stageId,
      window,
    ],
  );

  return useSessionScopedResource<HysteresisExecutionTreeResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function resolveHysteresisExecutionTreeResourceKey(
  stageId: string,
  query: {
    after: number;
    before: number;
    include_bookmarks: boolean;
    include_snapshots: boolean;
    include_warnings: boolean;
    window: string;
  },
): string {
  const path = SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH.replace(
    "{stage_id}",
    encodeURIComponent(stageId),
  );
  const params = [
    ["after", String(query.after)],
    ["before", String(query.before)],
    ["include_bookmarks", String(query.include_bookmarks)],
    ["include_snapshots", String(query.include_snapshots)],
    ["include_warnings", String(query.include_warnings)],
    ["window", query.window],
  ];
  return `${path}?${params
    .map(([key, value]) => `${key}=${encodeURIComponent(value)}`)
    .join("&")}`;
}

export function useHysteresisProgressResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH.replace("{stage_id}", stageId)
    : `${SIMULATION_STAGE_HYSTERESIS_PROGRESS_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.simulation.stages.hysteresis
            .progress(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisProgressSchema>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisProgressSchema | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useSolverStatusResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.simulation.solver
        .status({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<SolverStatusResource>),
    [api],
  );

  return useSessionScopedResource<SolverStatusResource | null>({
    enabled,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey: SIMULATION_SOLVER_STATUS_PATH,
  });
}

export function useSolverEnergyCurrentResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const statusRevision = useSessionStatusSelector(
    (status) => {
      const current = status.data;
      if (!current) return null;
      const readinessStatus = current;
      return {
        available: shouldLoadSolverEnergyCurrent(true, readinessStatus),
        revision: solverEnergyCurrentStatusRevision(readinessStatus),
        sourceIdentity: solverEnergyCurrentStatusForResource(readinessStatus),
      } satisfies SolverEnergyStatusRevision;
    },
    { enabled, isEqual: solverEnergyStatusRevisionsEqual },
  );
  const currentEnergyAvailable = statusRevision?.available === true;
  const load = useCallback(
    async ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      const data = await api.simulation.solver.energies
        .current({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<SolverEnergyCurrentResource>);
      return data
        ? { ...data, source_identity: statusRevision?.sourceIdentity ?? "" }
        : null;
    },
    [api, statusRevision?.sourceIdentity],
  );

  const resource = useSessionScopedResource<
    SourceScopedSolverEnergyCurrentResource | null
  >({
    abortStaleInflight: true,
    enabled: enabled && currentEnergyAvailable,
    load,
    resolveRevision: (data) =>
      data ? `${data.source_identity}:${data.revision}` : null,
    resourceKey: SIMULATION_SOLVER_ENERGIES_CURRENT_PATH,
  });
  const { refetch } = resource;
  const lastStatusRevision = useRef<SolverEnergyStatusRevision | null>(null);
  useEffect(() => {
    if (!enabled || statusRevision === null) return;
    const previous = lastStatusRevision.current;
    lastStatusRevision.current = statusRevision;
    if (
      statusRevision.available &&
      resource.status === "ready" &&
      (previous === null ||
        !previous.available ||
        previous.sourceIdentity !== statusRevision.sourceIdentity ||
        previous.revision !== statusRevision.revision)
    ) {
      // Empty and in-flight entries are handled by the ordinary gated load.
      // Force only a settled entry when readiness/source identity advances.
      refetch();
    }
  }, [enabled, refetch, resource.status, statusRevision]);
  return {
    ...resource,
    data: solverEnergyCurrentDataForStatus(resource.data, statusRevision),
  };
}

export function useSolverEnergyHistoryResource(
  limit = 200,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = `${SIMULATION_SOLVER_ENERGIES_HISTORY_PATH}?limit=${limit}`;
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.simulation.solver.energies
        .history(limit, { sessionScopeKey, signal })
        .catch(ignoreMissingResource<SolverEnergyHistoryResource>),
    [api, limit],
  );

  return useSessionScopedResource<SolverEnergyHistoryResource | null>({
    enabled,
    load,
    // Each scalar row invalidates the history window; keep the refetch at the
    // table-rows cadence instead of one full window per projector tick.
    minRefetchIntervalMs: tableRowsMinRefetchIntervalMs(),
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useMagneticResponseSweepResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyResponse
        .magneticSweepV1({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<MagneticResponseSweepResource>),
    [api],
  );

  return useSessionScopedResource<MagneticResponseSweepResource | null>({
    enabled,
    load,
    resourceKey: ANALYSIS_FREQUENCY_RESPONSE_MAGNETIC_SWEEP_V1_PATH,
  });
}

export function useFrequencyDomainManifestResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain
        .manifestV1({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<FrequencyDomainManifestResource>),
    [api],
  );

  return useSessionScopedResource<FrequencyDomainManifestResource | null>({
    enabled: shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainManifestRevision,
    resourceKey: ANALYSIS_FREQUENCY_DOMAIN_MANIFEST_V1_PATH,
  });
}

export function useFrequencyDomainEigenSpectrumResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain.eigenSpectrumV2({ sessionScopeKey, signal }),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V2_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainEigenSpectrumV3Resource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain.eigenSpectrumV3({ sessionScopeKey, signal }),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_EIGEN_SPECTRUM_V3_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainEigenFieldSweepResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain
        .eigenFieldSweep({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<FrequencyDomainJsonArtifactResource>),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_EIGEN_FIELD_SWEEP_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainFmrPeaksResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain
        .fmrPeaks({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<FrequencyDomainJsonArtifactResource>),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_FMR_PEAKS_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainFmrResonanceFitsResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain
        .fmrResonanceFits({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<FrequencyDomainJsonArtifactResource>),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_FMR_RESONANCE_FITS_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainFmrKittelFitResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain
        .fmrKittelFit({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<FrequencyDomainJsonArtifactResource>),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_FMR_KITTEL_FIT_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainEigenBranchesResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain.eigenBranchesV2({ sessionScopeKey, signal }),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_EIGEN_BRANCHES_V2_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainEigenDiagnosticsResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain.eigenDiagnosticsV2({ sessionScopeKey, signal }),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DIAGNOSTICS_V2_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainEigenDispersionResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain.eigenDispersion({ sessionScopeKey, signal }),
    [api],
  );
  return useSessionScopedResource<FrequencyDomainTextArtifactResource | null>({
    enabled: shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainTextArtifactRevision,
    resourceKey: ANALYSIS_FREQUENCY_DOMAIN_EIGEN_DISPERSION_PATH,
  });
}

export function useFrequencyDomainEigenModeResource(
  sampleIndex: number | null | undefined,
  modeIndex: number | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  const resourceKey =
    sampleIndex != null && modeIndex != null
      ? ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH
          .replace("{sample_index}", String(sampleIndex))
          .replace("{mode_index}", String(modeIndex))
      : `${ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_PATH}:none`;
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      sampleIndex != null && modeIndex != null
        ? api.analysis.frequencyDomain
            .eigenMode(sampleIndex, modeIndex, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<FrequencyDomainJsonArtifactResource>)
        : Promise.resolve(null),
    [api, modeIndex, sampleIndex],
  );
  return useSessionScopedResource<FrequencyDomainJsonArtifactResource | null>({
    enabled:
      sampleIndex != null &&
      modeIndex != null &&
      shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainJsonArtifactRevision,
    resourceKey,
  });
}

export function useFrequencyDomainResponseSweepResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain.responseMagneticSweep({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<FrequencyDomainJsonArtifactResource>),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_MAGNETIC_SWEEP_PATH,
    load,
    enabled,
  );
}

export function useMagneticResponseSweepV2Resource(
  options: RuntimeResourceOptions = {},
) {
  return useFrequencyDomainResponseSweepResource(options);
}

export function useFrequencyDomainResponseProgressResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain.responseProgressV1({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<FrequencyDomainSweepProgressResource>),
    [api],
  );
  return useSessionScopedResource<FrequencyDomainSweepProgressResource | null>({
    enabled: shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainSweepProgressRevision,
    resourceKey: ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_PROGRESS_V1_PATH,
  });
}

export function useFrequencyDomainResponseCancelRequestedResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain
        .responseCancelRequestedV1({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<FrequencyDomainSweepProgressResource>),
    [api],
  );
  return useSessionScopedResource<FrequencyDomainSweepProgressResource | null>({
    enabled: shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainSweepProgressRevision,
    resourceKey: ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_CANCEL_REQUESTED_V1_PATH,
  });
}

export function useFrequencyDomainResponseDiagnosticsResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.frequencyDomain.responseDiagnosticsV1({ sessionScopeKey, signal }),
    [api],
  );
  return useFrequencyDomainJsonResource(
    ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_DIAGNOSTICS_V1_PATH,
    load,
    enabled,
  );
}

export function useFrequencyDomainEigenModeFieldMetaResource(
  sampleIndex: number | null | undefined,
  modeIndex: number | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  const unscopedResourceKey =
    sampleIndex != null && modeIndex != null
      ? ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH
          .replace("{sample_index}", String(sampleIndex))
          .replace("{mode_index}", String(modeIndex))
      : `${ANALYSIS_FREQUENCY_DOMAIN_EIGEN_MODE_FIELD_META_PATH}:none`;
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      sampleIndex != null && modeIndex != null
        ? api.analysis.frequencyDomain.eigenModeFieldMeta(
            sampleIndex,
            modeIndex,
            {
              sessionScopeKey,
              signal,
            },
          )
        : Promise.resolve(null),
    [api, modeIndex, sampleIndex],
  );
  return useResource<FrequencyDomainFieldResource | null>({
    enabled:
      sampleIndex != null &&
      modeIndex != null &&
      sessionIdentity !== null &&
      shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainFieldRevision,
    resourceKey,
  });
}

export function useFrequencyDomainResponseFrequencyPointResource(
  frequencyIndex: number | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey =
    frequencyIndex != null
      ? ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH.replace(
          "{frequency_index}",
          String(frequencyIndex),
        )
      : `${ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FREQUENCY_POINT_PATH}:none`;
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      frequencyIndex != null
        ? api.analysis.frequencyDomain.responseFrequencyPoint(frequencyIndex, {
            sessionScopeKey,
            signal,
          })
        : Promise.resolve(null),
    [api, frequencyIndex],
  );
  return useFrequencyDomainIndexedJsonResource(resourceKey, load, enabled);
}

export function useFrequencyResponsePointResource(
  frequencyIndex: number | null | undefined,
  options: RuntimeResourceOptions = {},
) {
  return useFrequencyDomainResponseFrequencyPointResource(frequencyIndex, options);
}

export function useFrequencyDomainResponseFieldMetaResource(
  frequencyIndex: number | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  const resourceKey =
    frequencyIndex != null
      ? ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH.replace(
          "{frequency_index}",
          String(frequencyIndex),
        )
      : `${ANALYSIS_FREQUENCY_DOMAIN_RESPONSE_FIELD_META_PATH}:none`;
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      frequencyIndex != null
        ? api.analysis.frequencyDomain.responseFieldMeta(frequencyIndex, { sessionScopeKey, signal })
        : Promise.resolve(null),
    [api, frequencyIndex],
  );
  return useSessionScopedResource<FrequencyDomainFieldResource | null>({
    enabled:
      frequencyIndex != null &&
      shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainFieldRevision,
    resourceKey,
  });
}

export function useFrequencyResponseFieldMetaResource(
  frequencyIndex: number | null | undefined,
  options: RuntimeResourceOptions = {},
) {
  return useFrequencyDomainResponseFieldMetaResource(frequencyIndex, options);
}

function useFrequencyDomainJsonResource(
  resourceKey: string,
  load: (context: { sessionScopeKey?: string; signal: AbortSignal }) => Promise<FrequencyDomainJsonArtifactResource | null>,
  enabled: boolean,
) {
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  return useSessionScopedResource<FrequencyDomainJsonArtifactResource | null>({
    enabled: shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainJsonArtifactRevision,
    resourceKey,
  });
}

function useFrequencyDomainIndexedJsonResource(
  resourceKey: string,
  load: (context: { sessionScopeKey?: string; signal: AbortSignal }) => Promise<FrequencyDomainJsonArtifactResource | null>,
  enabled: boolean,
) {
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  return useSessionScopedResource<FrequencyDomainJsonArtifactResource | null>({
    enabled: shouldLoadFrequencyDomainManifest(enabled, sessionStatus),
    load,
    resolveRevision: frequencyDomainJsonArtifactRevision,
    resourceKey,
  });
}

export function useHysteresisPointsResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_POINTS_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_POINTS_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .points(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisPointsResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisPointsResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisMetricsResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_METRICS_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_METRICS_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .metrics(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisMetricsResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisMetricsResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisSaturationResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_SATURATION_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_SATURATION_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .saturation(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisSaturationResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisSaturationResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisAdaptiveRefinementResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_ADAPTIVE_REFINEMENT_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .adaptiveRefinement(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisAdaptiveRefinementResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisAdaptiveRefinementResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export type HysteresisBranch = HysteresisBranchSchema;
export type HysteresisMinorLoop = HysteresisMinorLoopSchema;
export type HysteresisSettleTraceEntry = HysteresisSettleTraceEntrySchema;

export function useHysteresisStageSettleTraceResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_STAGE_SETTLE_TRACE_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .stageSettleTrace(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisSettleTraceResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisSettleTraceResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisBookmarksResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_BOOKMARKS_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_BOOKMARKS_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .bookmarks(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisBookmarksResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisBookmarksResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisBranchesResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_BRANCHES_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_BRANCHES_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .branches(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisBranchesResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisBranchesResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisFamilyResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_FAMILY_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_FAMILY_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .family(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisAngularFamilyResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisAngularFamilyResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisMinorLoopsResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_MINOR_LOOPS_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .minorLoops(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisMinorLoopsResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisMinorLoopsResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisPointResource(
  stageId: string | null | undefined,
  pointId: number | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey =
    stageId && pointId != null
      ? ANALYSIS_HYSTERESIS_POINT_PATH
          .replace("{stage_id}", stageId)
          .replace("{point_id}", String(pointId))
      : `${ANALYSIS_HYSTERESIS_POINT_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId && pointId != null
        ? api.analysis.hysteresis
            .point(stageId, pointId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisPointSchema>)
        : Promise.resolve(null),
    [api, pointId, stageId],
  );

  return useSessionScopedResource<HysteresisPointSchema | null>({
    enabled: enabled && Boolean(stageId) && pointId != null,
    load,
    resourceKey,
  });
}

export function useHysteresisSettleTraceResource(
  stageId: string | null | undefined,
  pointId: number | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey =
    stageId && pointId != null
      ? ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH
          .replace("{stage_id}", stageId)
          .replace("{point_id}", String(pointId))
      : `${ANALYSIS_HYSTERESIS_SETTLE_TRACE_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId && pointId != null
        ? api.analysis.hysteresis
            .settleTrace(stageId, pointId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisSettleTraceEntry[]>)
        : Promise.resolve(null),
    [api, pointId, stageId],
  );

  return useSessionScopedResource<HysteresisSettleTraceEntry[] | null>({
    enabled: enabled && Boolean(stageId) && pointId != null,
    load,
    resolveRevision: (data) => data?.length ?? null,
    resourceKey,
  });
}

export function useHysteresisReversalFieldsResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_REVERSAL_FIELDS_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .reversalFields(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisReversalFieldsResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisReversalFieldsResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useHysteresisSupervisorLogResource(
  stageId: string | null | undefined,
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const resourceKey = stageId
    ? ANALYSIS_HYSTERESIS_SUPERVISOR_LOG_PATH.replace("{stage_id}", stageId)
    : `${ANALYSIS_HYSTERESIS_SUPERVISOR_LOG_PATH}:none`;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      stageId
        ? api.analysis.hysteresis
            .supervisorLog(stageId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<HysteresisSupervisorLogResource>)
        : Promise.resolve(null),
    [api, stageId],
  );

  return useSessionScopedResource<HysteresisSupervisorLogResource | null>({
    enabled: enabled && Boolean(stageId),
    load,
    resolveRevision: (data) => data?.revision ?? data?.events.length ?? null,
    resourceKey,
  });
}

export function useFieldCatalogResource({
  enabled = true,
  stageId,
  runId,
}: RuntimeResourceOptions & { stageId?: string | null; runId?: string | null } = {}) {
  const { api } = useKernel();
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    fieldCatalogResourceKey(DATA_FIELDS_PATH, stageId, runId),
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.fields.catalog({ sessionScopeKey, signal }, stageId == null ? {} : { stage_id: stageId }),
    [api, stageId],
  );

  return useResource<FieldCatalogResource>({
    enabled: enabled && sessionIdentity !== null && (stageId == null || stageId.length > 0),
    load,
    resolveRevision: (data) => data.revision,
    resourceKey,
  });
}

export function useQuantityCatalogResource({
  enabled = true,
  stageId,
  runId,
}: RuntimeResourceOptions & { stageId?: string | null; runId?: string | null } = {}) {
  const { api } = useKernel();
  const activeRunId = useSessionStatusSelector(
    ({ data }) => data?.run?.run_id ?? null,
    { enabled },
  );
  const catalogRunId = runId === undefined ? activeRunId : runId;
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    fieldCatalogResourceKey(DATA_QUANTITIES_PATH, stageId, catalogRunId),
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.quantities.catalog({ sessionScopeKey, signal }, stageId == null ? {} : { stage_id: stageId }),
    [api, stageId],
  );

  return useResource<QuantityCatalogResource>({
    enabled: enabled && sessionIdentity !== null && (stageId == null || stageId.length > 0),
    load,
    resolveRevision: (data) => JSON.stringify([
      data.schema_version,
      data.quantities.map((entry) => [
        entry.id,
        entry.capability_state,
        entry.solver_capability,
        entry.requestable,
        entry.renderable,
        entry.materializable,
        entry.materialization_state,
        entry.materialization_reason_code,
        entry.resolved_capability,
      ]),
    ]),
    resourceKey,
    revisionKey: fieldCatalogRevisionKey(DATA_QUANTITIES_PATH, stageId),
  });
}

function fieldMetaQueryEntries(query: FieldMetaQuery): Array<[string, string]> {
  const entries: Array<[string, string]> = [];
  const push = (key: keyof FieldMetaQuery) => {
    const value =
      key === "scope_id"
        ? normalizeFieldMetaScopeId(query.scope_kind, query.scope_id)
        : query[key];
    if (typeof value === "string" && value.length > 0) {
      entries.push([key, value]);
    }
  };
  push("carrier_id");
  push("expected_carrier_revision");
  push("view");
  push("component");
  push("owner_object_id");
  push("scope_id");
  push("scope_kind");
  push("snapshot_id");
  push("stage_id");
  return entries;
}

function normalizeFieldMetaScopeId(
  scopeKind: FieldMetaQuery["scope_kind"],
  scopeId: FieldMetaQuery["scope_id"],
): string | null | undefined {
  if (
    scopeKind === "object" &&
    typeof scopeId === "string" &&
    scopeId.startsWith("object:")
  ) {
    return scopeId.slice("object:".length);
  }
  return scopeId;
}

export function resolveFieldMetaResourceKey(
  quantityId: string,
  query: FieldMetaQuery = {},
): string {
  const path = DATA_FIELD_META_PATH.replace(
    "{quantity_id}",
    encodeURIComponent(normalizeQuantityIdOrDefault(quantityId)),
  );
  const params = fieldMetaQueryEntries(query)
    .map(([key, value]) => `${key}=${encodeURIComponent(value)}`)
    .join("&");
  return params ? `${path}?${params}` : path;
}

export function resolveFieldMetaResourceKeyWithComponent(
  quantityId: string,
  component: string | null | undefined,
): string {
  return resolveFieldMetaResourceKey(quantityId, { component });
}

export function fieldMetaFreshnessRevision(
  data: FieldMetaResource | null,
): string | null {
  if (!data) return null;
  return [
    data.observation_frame?.observation_frame_id ?? "observation-frame:unavailable",
    data.field_revision,
    data.state,
    data.source_revision,
    data.source_step,
    data.stale_by_steps,
    data.materialized_at_unix_ms,
    data.materialization_wall_time_ns,
    data.materialization_error ?? "",
  ].join(":");
}

export function useFieldMetaResource({
  enabled = true,
  strictErrors = false,
  carrier_id = null,
  expected_carrier_revision = null,
  view = null,
  component = null,
  owner_object_id = null,
  scope_id = null,
  scope_kind = null,
  snapshot_id = null,
  stage_id = null,
  quantityId,
}: RuntimeResourceOptions & FieldMetaQuery & { quantityId: string; strictErrors?: boolean }) {
  const { api, bus } = useKernel();
  const resolvedQuantityId = useMemo(
    () => normalizeQuantityIdOrDefault(quantityId),
    [quantityId],
  );
  const query = useMemo(
    () => ({
      carrier_id, expected_carrier_revision, view,
      component,
      ...(owner_object_id ? { owner_object_id } : {}),
      scope_id,
      scope_kind,
      snapshot_id,
      stage_id,
    }),
    [carrier_id, expected_carrier_revision, view, component, owner_object_id, scope_id, scope_kind, snapshot_id, stage_id],
  );
  const unscopedResourceKey = useMemo(
    () => resolveFieldMetaResourceKey(resolvedQuantityId, query),
    [query, resolvedQuantityId],
  );
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.fields
        .meta(resolvedQuantityId, query, { sessionScopeKey, signal })
        .catch((error: unknown) =>
          strictErrors ? Promise.reject(error) : ignoreMissingFieldMetaResource<FieldMetaResource>({
            bus,
            error,
            resourceKey,
          }),
        ),
    [api, bus, query, resolvedQuantityId, resourceKey, strictErrors],
  );

  return useResource<FieldMetaResource | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    resolveRevision: fieldMetaFreshnessRevision,
    resourceKey,
  });
}

export function useScalarWindowResource({
  columns,
  enabled = true,
  limit = 200,
  sinceRevision,
  tail,
}: ScalarWindowQuery & { enabled?: boolean } = {}) {
  const { api } = useKernel();
  const unscopedResourceKey = scalarWindowResourceKey({
    columns,
    limit,
    sinceRevision,
    tail,
  });
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.scalars
        .window({ columns, limit, sinceRevision, tail }, { sessionScopeKey, signal })
        .catch(ignoreMissingResource<ScalarWindowResource>),
    [api, columns, limit, sinceRevision, tail],
  );

  return useResource<ScalarWindowResource | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    minRefetchIntervalMs: tableRowsMinRefetchIntervalMs(),
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useTableListResource({ enabled = true }: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    DATA_TABLES_PATH,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.tables
        .list({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<TableListResource>),
    [api],
  );

  return useResource<TableListResource | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useTableResource(
  tableId = "default",
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const unscopedResourceKey = DATA_TABLE_PATH.replace("{table_id}", tableId);
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.tables
        .detail(tableId, { sessionScopeKey, signal })
        .catch(ignoreMissingResource<TableResource>),
    [api, tableId],
  );

  return useResource<TableResource | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useTableColumnsResource(
  tableId = "default",
  { enabled = true }: RuntimeResourceOptions = {},
) {
  const { api } = useKernel();
  const unscopedResourceKey = DATA_TABLE_COLUMNS_PATH.replace(
    "{table_id}",
    tableId,
  );
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.tables
        .columns(tableId, { sessionScopeKey, signal })
        .catch(ignoreMissingResource<TableColumnMeta[]>),
    [api, tableId],
  );

  return useResource<TableColumnMeta[] | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data?.length ?? null,
    resourceKey,
  });
}

export function useTableRowsResource(
  tableId = "default",
  {
    columns,
    cursor,
    decimation,
    enabled = true,
    fromRow,
    fromT,
    includeTail,
    limit = 5_000,
    targetPoints,
    toRow,
    toT,
  }: TableRowsQuery & { enabled?: boolean } = {},
) {
  const { api } = useKernel();
  const unscopedResourceKey = tableRowsResourceKey(tableId, {
    columns,
    cursor,
    decimation,
    fromRow,
    fromT,
    includeTail,
    limit,
    targetPoints,
    toRow,
    toT,
  });
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.tables
        .rows(
          tableId,
          {
            columns,
            cursor,
            decimation,
            fromRow,
            fromT,
            includeTail,
            limit,
            targetPoints,
            toRow,
            toT,
          },
          { sessionScopeKey, signal },
        )
        .catch(ignoreMissingResource<TableRowsResource>),
    [
      api,
      columns,
      cursor,
      decimation,
      fromRow,
      fromT,
      includeTail,
      limit,
      tableId,
      targetPoints,
      toRow,
      toT,
    ],
  );

  return useResource<TableRowsResource | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    minRefetchIntervalMs: tableRowsMinRefetchIntervalMs(),
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useTableRowsBinaryResource(
  tableId = "default",
  {
    columns,
    cursor,
    decimation,
    enabled = true,
    pauseLoad = false,
    seriesScope,
    fromRow,
    fromT,
    includeTail,
    limit = 5_000,
    targetPoints,
    toRow,
    toT,
  }: TableRowsQuery & { enabled?: boolean; pauseLoad?: boolean; seriesScope?: string } = {},
) {
  const { api } = useKernel();
  const unscopedResourceKey = tableRowsBinaryResourceKey(
    tableId,
    {
      columns,
      cursor,
      decimation,
      fromRow,
      fromT,
      includeTail,
      limit,
      targetPoints,
      toRow,
      toT,
    },
    seriesScope,
  );
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.data.tables
        .rowsBinary(
          tableId,
          {
            columns,
            cursor,
            decimation,
            fromRow,
            fromT,
            includeTail,
            limit,
            targetPoints,
            toRow,
            toT,
          },
          { sessionScopeKey, signal },
        )
        .catch(ignoreMissingResource<BinaryResourceResult<DecodedTableRows, TableSeriesResponseMetadata>>),
    [
      api,
      columns,
      cursor,
      decimation,
      fromRow,
      fromT,
      includeTail,
      limit,
      tableId,
      targetPoints,
      toRow,
      toT,
    ],
  );

  return useResource<BinaryResourceResult<DecodedTableRows, TableSeriesResponseMetadata> | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    minRefetchIntervalMs: tableRowsMinRefetchIntervalMs(),
    pauseLoad,
    resolveRevision: (data) =>
      data?.status === "ready" ? data.data.revision : null,
    resourceKey,
  });
}

export function useCheckpointCatalogResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    PERSISTENCE_CHECKPOINTS_PATH,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.persistence.checkpoints
        .list({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<CheckpointListResource>),
    [api],
  );

  return useResource<CheckpointListResource | null>({
    enabled: enabled && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data?.checkpoints.at(0)?.created_at ?? null,
    resourceKey,
  });
}

export function useCheckpointDetailResource(
  checkpointId: string | null | undefined,
) {
  const { api } = useKernel();
  const unscopedResourceKey = checkpointId
    ? PERSISTENCE_CHECKPOINT_PATH.replace("{checkpoint_id}", checkpointId)
    : `${PERSISTENCE_CHECKPOINTS_PATH}:none`;
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    unscopedResourceKey,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      checkpointId
        ? api.persistence.checkpoints
            .detail(checkpointId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<CheckpointEntry>)
        : Promise.resolve(null),
    [api, checkpointId],
  );

  return useResource<CheckpointEntry | null>({
    enabled: Boolean(checkpointId) && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data?.created_at ?? null,
    resourceKey,
  });
}

export function useEngineLogResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.diagnostics
        .engineLog({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<EngineLogResource>),
    [api],
  );

  return useSessionScopedResource<EngineLogResource | null>({
    enabled,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey: DIAGNOSTICS_ENGINE_LOG_PATH,
  });
}

export function useGpuTelemetryResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const hasEndpoint = typeof api?.diagnostics?.gpuTelemetry === "function";
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.diagnostics.gpuTelemetry({ sessionScopeKey, signal }),
    [api],
  );

  return useResource<GpuTelemetryResource>({
    enabled: enabled && hasEndpoint,
    load,
    resolveRevision: (data) => data.sample_time_unix_ms,
    resourceKey: DIAGNOSTICS_GPU_PATH,
  });
}

export function useCpuTelemetryResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.diagnostics.cpuTelemetry({ sessionScopeKey, signal }),
    [api],
  );

  return useResource<CpuTelemetryResource>({
    enabled,
    load,
    resolveRevision: (data) => data.sample_time_unix_ms,
    resourceKey: DIAGNOSTICS_CPU_PATH,
  });
}

export function useSolverProfileResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    async ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      const startedAtMs = solverTraceNow();
      const profile = await api.diagnostics
        .solverProfile({ sessionScopeKey, signal })
        .catch(ignoreMissingResource<SolverProfileResource>);
      solverTraceObserver.observeProfileLoad(
        profile,
        startedAtMs,
        solverTraceNow(),
      );
      return profile;
    },
    [api],
  );

  const resource = useSessionScopedResource<SolverProfileResource | null>({
    enabled,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey: DIAGNOSTICS_SOLVER_PROFILE_PATH,
  });

  useEffect(() => {
    if (!enabled || !resource.data) return;
    solverTraceObserver.observeProfileCommit(resource.data);
  }, [enabled, resource.data]);

  const mergedProfile = useMemo(
    () => solverTraceObserver.mergeProfile(resource.data),
    [resource.data],
  );
  return { ...resource, data: mergedProfile };
}

export const RUN_PERFORMANCE_RETRY_POLICY: ResourceRetryPolicy = {
  // Preserve the resource hook's existing first-response/timeout budget.
  // Only the explicitly typed busy conflict gains a retry path.
  deadlineMs: 30_000,
  maxAttempts: 3,
  maxConflictAttempts: 41,
  retryAfterMs: 500,
  retryableConflictReasonCodes: [PERFORMANCE_OBSERVATION_BUSY_CODE],
};

export function useRunPerformanceResource({
  enabled = true,
}: RuntimeResourceOptions = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.diagnostics.runPerformance({ sessionScopeKey, signal }),
    [api],
  );

  return useSessionScopedResource<RunPerformanceResource>({
    enabled,
    load,
    notifyOnError: shouldNotifyRunPerformanceResourceError,
    retryPolicy: RUN_PERFORMANCE_RETRY_POLICY,
    resolveRevision: (data) => data.revision,
    resourceKey: DIAGNOSTICS_RUN_PERFORMANCE_PATH,
  });
}

export function isRunPerformanceObservationBusyError(error: unknown): boolean {
  return (
    error instanceof ControlRoomApiError &&
    error.status === 409 &&
    error.code === PERFORMANCE_OBSERVATION_BUSY_CODE
  );
}

export function shouldNotifyRunPerformanceResourceError(error: unknown): boolean {
  return !isRunPerformanceObservationBusyError(error);
}

export function useModelReadinessResource({
  enabled: requested = true,
}: RuntimeResourceOptions = {}) {
  const enabled = useScriptSceneReady(requested);
  const { api } = useKernel();
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => api.model.readiness({ sessionScopeKey, signal }),
    [api],
  );

  const preparedFieldRevision = useSessionStatusSelector(({ data }) => {
    const solver = data?.lifecycle?.solver;
    if (!data || (solver !== "ready" && solver !== "idle" && solver !== "awaiting_command")) {
      return null;
    }
    return JSON.stringify([
      data.session.session_id,
      data.session.session_epoch,
      data.resources.domain_generation_id,
      data.resources.region_initial_state_revision,
      data.resources.fields_revision,
    ]);
  }, { enabled });
  const resource = useSessionScopedResource<ModelReadinessResource>({
    enabled,
    load,
    resolveRevision: (data) => data.scene_revision,
    resourceKey: MODEL_READINESS_PATH,
  });
  const { refetch } = resource;
  const lastPreparedFieldRevision = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    if (!enabled) return;
    const previous = lastPreparedFieldRevision.current;
    lastPreparedFieldRevision.current = preparedFieldRevision;
    if (previous !== undefined && preparedFieldRevision !== null && previous !== preparedFieldRevision) {
      refetch();
    }
  }, [enabled, preparedFieldRevision, refetch]);
  return resource;
}

export function readyCommandResourceData<T>(
  data: T | null,
  status: string,
): T | null {
  return status === "ready" ? data : null;
}

interface RuntimeCommandControlResourceDataInput {
  commandQueue: unknown;
  geometryValidation: unknown;
  meshBuildCurrent: unknown;
  meshManifest: unknown;
  modelReadinessData: ModelReadinessResource | null;
  modelReadinessStatus: string;
  sessionStatus: unknown;
  solverStatus: unknown;
  stageExecution: unknown;
}

export function buildRuntimeCommandControlResourceData({
  commandQueue,
  geometryValidation,
  meshBuildCurrent,
  meshManifest,
  modelReadinessData,
  modelReadinessStatus,
  sessionStatus,
  solverStatus,
  stageExecution,
}: RuntimeCommandControlResourceDataInput): Readonly<Record<string, unknown>> {
  return {
    [MESHING_SHARED_DOMAIN_MANIFEST_PATH]: meshManifest,
    [MESHING_BUILDS_CURRENT_PATH]: meshBuildCurrent,
    [MODEL_GEOMETRY_VALIDATION_PATH]: geometryValidation,
    [MODEL_READINESS_PATH]: readyCommandResourceData(
      modelReadinessData,
      modelReadinessStatus,
    ),
    [SESSION_STATUS_RESOURCE_KEY]: sessionStatus,
    [SIMULATION_COMMANDS_PATH]: commandQueue,
    [SIMULATION_SOLVER_STATUS_PATH]: solverStatus,
    [SIMULATION_STAGES_EXECUTION_PATH]: stageExecution,
  };
}

export function useStudyRuntimeCommandResourceData({
  enabled = true,
}: RuntimeResourceOptions = {}): Readonly<Record<string, unknown>> {
  const sessionStatus = useSessionStatusSelector(
    selectStudyRuntimeCommandSessionStatus,
    { enabled, isEqual: studyRuntimeCommandSessionStatusEquals },
  );
  const commandQueue = useCommandQueueResource({
    enabled: shouldLoadRuntimeCommandQueue(enabled, sessionStatus),
  });
  const currentRun = useCurrentRunResource({
    enabled: shouldLoadRuntimeCurrentRun(enabled, sessionStatus),
  });
  const geometryValidation = useGeometryValidationResource({ enabled });
  const modelReadiness = useModelReadinessResource({ enabled });
  const meshBuildCurrent = useMeshBuildCurrent({
    enabled: shouldLoadRuntimeMeshBuild(enabled, sessionStatus),
  });
  const meshBuildLatest = useMeshBuildLatestSuccessful({
    enabled: shouldLoadRuntimeMeshBuild(enabled, sessionStatus),
  });
  const meshManifest = useMeshSharedDomainManifestResource({
    enabled: shouldLoadRuntimeMeshManifest(enabled, sessionStatus),
  });
  const meshSummary = useMeshSummaryResource({
    enabled: shouldLoadRuntimeMeshSummary(enabled, sessionStatus),
  });
  const scene = useSceneResource({ enabled });
  const stageExecution = useStageExecutionResource({
    enabled: shouldLoadRuntimeStageExecution(enabled, sessionStatus),
  });
  const solverStatus = useSolverStatusResource({ enabled });
  const solverProfile = useSolverProfileResource({ enabled });
  const checkpointCatalog = useCheckpointCatalogResource({ enabled });

  return useMemo(
    () => ({
      ...buildRuntimeCommandControlResourceData({
        commandQueue: commandQueue.data,
        geometryValidation: geometryValidation.data,
        meshBuildCurrent: meshBuildCurrent.data,
        meshManifest: meshManifest.data,
        modelReadinessData: modelReadiness.data,
        modelReadinessStatus: modelReadiness.status,
        sessionStatus: enabled ? sessionStatus : null,
        solverStatus: solverStatus.data,
        stageExecution: stageExecution.data,
      }),
      [DIAGNOSTICS_SOLVER_PROFILE_PATH]: solverProfile.data,
      [MESHING_BUILDS_LATEST_SUCCESSFUL_PATH]: meshBuildLatest.data,
      [MESHING_SUMMARY_PATH]: meshSummary.data,
      [MODEL_SCENE_PATH]: scene.data,
      [PERSISTENCE_CHECKPOINTS_PATH]: checkpointCatalog.data,
      [SIMULATION_RUN_CURRENT_PATH]: currentRun.data,
    }),
    [
      checkpointCatalog.data,
      commandQueue.data,
      currentRun.data,
      enabled,
      geometryValidation.data,
      meshBuildCurrent.data,
      meshBuildLatest.data,
      meshManifest.data,
      meshSummary.data,
      modelReadiness.data,
      modelReadiness.status,
      scene.data,
      sessionStatus,
      solverProfile.data,
      solverStatus.data,
      stageExecution.data,
    ],
  );
}

export function useRuntimeCommandControlResourceData({
  enabled = true,
  includeSharedDomainReadiness = true,
  includeStageExecution = true,
}: RuntimeCommandControlResourceOptions = {}): Readonly<Record<string, unknown>> {
  const sessionStatus = useSessionStatusSelector(selectRuntimeCommandControlSessionStatus, {
    enabled,
    isEqual: runtimeCommandControlSessionStatusEquals,
  });
  const commandQueue = useCommandQueueResource({
    enabled: shouldLoadRuntimeCommandQueue(enabled, sessionStatus),
  });
  const geometryValidation = useGeometryValidationResource({ enabled });
  const modelReadiness = useModelReadinessResource({ enabled });
  const meshBuildCurrent = useMeshBuildCurrent({
    enabled:
      includeSharedDomainReadiness &&
      shouldLoadRuntimeMeshBuild(enabled, sessionStatus),
  });
  const meshManifest = useMeshSharedDomainManifestResource({
    enabled:
      includeSharedDomainReadiness &&
      shouldLoadRuntimeMeshManifest(enabled, sessionStatus),
  });
  const solverStatus = useSolverStatusResource({ enabled });
  const stageExecution = useStageExecutionResource({
    enabled:
      includeStageExecution &&
      shouldLoadRuntimeStageExecution(enabled, sessionStatus),
  });

  return useMemo(
    () =>
      buildRuntimeCommandControlResourceData({
        commandQueue: commandQueue.data,
        geometryValidation: geometryValidation.data,
        meshBuildCurrent: meshBuildCurrent.data,
        meshManifest: meshManifest.data,
        modelReadinessData: modelReadiness.data,
        modelReadinessStatus: modelReadiness.status,
        sessionStatus: enabled ? sessionStatus : null,
        solverStatus: solverStatus.data,
        stageExecution: stageExecution.data,
      }),
    [
      commandQueue.data,
      enabled,
      geometryValidation.data,
      meshBuildCurrent.data,
      meshManifest.data,
      modelReadiness.data,
      modelReadiness.status,
      sessionStatus,
      solverStatus.data,
      stageExecution.data,
    ],
  );
}

export function useObjectMetricsResource(objectId: string | null | undefined) {
  const { api } = useKernel();
  const resourceKey = objectId
    ? SIMULATION_OBJECT_METRICS_PATH.replace("{object_id}", objectId)
    : `${SIMULATION_OBJECT_METRICS_PATH}:none`;
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      objectId
        ? api.simulation.objects
            .metrics(objectId, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<ObjectMetricsResource>)
        : Promise.resolve(null),
    [api, objectId],
  );

  return useSessionScopedResource<ObjectMetricsResource | null>({
    enabled: Boolean(objectId),
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useObjectTopologicalChargeResource(
  objectId: string | null | undefined,
  options: RuntimeResourceOptions & {
    pauseLoad?: boolean;
    query?: TopologicalChargeQuery;
  } = {},
) {
  const { api } = useKernel();
  const queryToken = JSON.stringify(options.query ?? {});
  const resourceKey = objectId
    ? `${ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH.replace("{object_id}", objectId)}?${queryToken}`
    : `${ANALYSIS_OBJECT_TOPOLOGICAL_CHARGE_PATH}:none`;
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      objectId
        ? api.analysis.extensions.objects
            .topologicalCharge(objectId, JSON.parse(queryToken) as TopologicalChargeQuery, { sessionScopeKey, signal })
            .catch(ignoreMissingResource<TopologicalChargeResource>)
        : Promise.resolve(null),
    [api, objectId, queryToken],
  );

  return useSessionScopedResource<TopologicalChargeResource | null>({
    enabled: Boolean(objectId) && options.enabled !== false,
    load,
    pauseLoad: options.pauseLoad,
    resolveRevision: (data) => data?.resource_revision ?? null,
    resourceKey,
  });
}

function scalarWindowResourceKey({
  columns,
  limit,
  sinceRevision,
  tail,
}: ScalarWindowQuery): string {
  const params = new URLSearchParams();
  if (limit !== undefined) {
    params.set("limit", String(limit));
  }
  if (sinceRevision !== undefined) {
    params.set("since_revision", String(sinceRevision));
  }
  if (tail !== undefined) {
    params.set("tail", String(tail));
  }
  if (columns && columns.length > 0) {
    params.set("columns", columns.join(","));
  }
  const query = params.toString();
  return query ? `${DATA_SCALARS_PATH}?${query}` : DATA_SCALARS_PATH;
}

function tableRowsResourceKey(
  tableId: string,
  {
    columns,
    cursor,
    decimation,
    fromRow,
    fromT,
    includeTail,
    limit,
    targetPoints,
    toRow,
    toT,
  }: TableRowsQuery,
): string {
  const params = new URLSearchParams();
  if (columns && columns.length > 0) {
    params.set("columns", columns.join(","));
  }
  if (cursor !== undefined) {
    params.set("cursor", String(cursor));
  }
  if (decimation !== undefined) {
    params.set("decimation", decimation);
  }
  if (fromRow !== undefined) {
    params.set("from_row", String(fromRow));
  }
  if (fromT !== undefined) {
    params.set("from_t", String(fromT));
  }
  if (includeTail !== undefined) {
    params.set("include_tail", String(includeTail));
  }
  if (limit !== undefined) {
    params.set("limit", String(limit));
  }
  if (targetPoints !== undefined) {
    params.set("target_points", String(targetPoints));
  }
  if (toRow !== undefined) {
    params.set("to_row", String(toRow));
  }
  if (toT !== undefined) {
    params.set("to_t", String(toT));
  }
  const query = params.toString();
  const path = DATA_TABLE_ROWS_PATH.replace("{table_id}", tableId);
  return query ? `${path}?${query}` : path;
}

export function tableRowsBinaryResourceKey(
  tableId: string,
  query: TableRowsQuery,
  seriesScope?: string,
): string {
  const baseResourceKey = `${tableRowsResourceKey(tableId, query)}#binary`;
  return seriesScope === undefined
    ? baseResourceKey
    : `${baseResourceKey}#series:${encodeURIComponent(seriesScope)}`;
}

export {
  DEFAULT_MODE_FIELD_LRU_CAPACITY,
  ParametricCubeTensorStore,
  ParametricModeFieldLruCache,
  sharedParametricCubeTensorStore,
  sharedParametricModeFieldLruCache,
  useParametricCubeManifestResource,
  useParametricCubeModeFieldResource,
  useParametricCubeTensorResource,
  type ParametricCubeResourceOptions,
  type ParametricCubeTensorResourceResult,
  type ParametricCubeTensorSnapshot,
  type ParametricCubeTensorStatus,
  type ParametricModeFieldConflict,
  type ParametricModeFieldResourceResult,
  type ParametricModeFieldSlice,
  type ParametricModeFieldSnapshot,
  type ParametricModeFieldStatus,
} from "./parametricCubeResources";

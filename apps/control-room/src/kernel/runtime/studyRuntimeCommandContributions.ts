import {
  ANALYSIS_HYSTERESIS_BOOKMARKS_PATH,
  DATA_FIELDS_PATH,
  DATA_FIELD_VECTOR_PATH,
  DATA_SCALARS_PATH,
  DIAGNOSTICS_ENGINE_LOG_PATH,
  DIAGNOSTICS_SOLVER_PROFILE_PATH,
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  MESHING_BUILDS_CURRENT_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
  MODEL_REGION_DIAGNOSTICS_PATH,
  MODEL_SCENE_PATH,
  MODEL_STUDY_PATH,
  PERSISTENCE_CHECKPOINTS_PATH,
  PERSISTENCE_EXPORTS_PATH,
  PERSISTENCE_FIELD_STATE_EXPORTS_PATH,
  PERSISTENCE_FIELD_STATE_IMPORT_INSPECTIONS_PATH,
  PERSISTENCE_FIELD_STATE_IMPORTS_PATH,
  PERSISTENCE_IMPORTS_PATH,
  SESSIONS_PATH,
  SIMULATION_COMMANDS_PATH,
  SIMULATION_OBJECT_METRICS_PATH,
  SIMULATION_PREPARATION_PATH,
  SIMULATION_RUN_CURRENT_PATH,
  SIMULATION_SOLVER_ENERGIES_CURRENT_PATH,
  SIMULATION_SOLVER_ENERGIES_HISTORY_PATH,
  SIMULATION_SOLVER_STATUS_PATH,
  SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
  VISUALIZATION_STATE_PATH,
} from "../api/apiPaths";
import {
  analysisContextStore,
  buildActiveStudySourceId,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
  resolveStageAnalyzeTarget,
  type ActiveResultFieldRef,
  type AnalysisContextStore,
  type AnalysisFocus,
  type AnalysisSource,
  type AnalyzeModuleId,
} from "../analysis";
import {
  ControlRoomApiError,
  isScriptSceneUnpatchedConflictError,
} from "../api/ControlRoomApi";
import type {
  CommandDetailResource,
  CommandResponse,
  JsonObject,
  SceneResource,
  RequestOptions,
  StructuredCommandRequest,
} from "../api/apiTypes";
import type {
  CheckpointEntry,
  CheckpointListResource,
  CommandQueueStatusResource,
  LiveStatusResource,
  MeshActiveBuildResource,
  MeshSharedDomainManifestResource,
  ModelReadinessResource,
  CurrentRunResource,
  FieldStateTargetRef,
  HysteresisBookmarkPointRequest,
  HysteresisPointSchema,
  RegionDiagnosticsResource,
  RuntimeCommandPrecondition,
  RuntimeCommandTarget,
  RuntimeStageInitialStateRequest,
  SimulationPreparationResource,
  SolverProfileResource,
  SolverStatusResource,
  StageExecutionResource,
} from "../api/apiTypes";
import type { CommandContext, CommandResult } from "../commands/commandTypes";
import type { CommandActiveResource } from "../commands/commandTypes";
import { sceneDocumentPayload } from "../authoring/sceneDocumentPayload";
import { exportReport, restoreReport } from "../persistence/skyrmionWorkspace";
import type { CommandContribution } from "../commands/commandTypes";
import {
  assertCurrentSessionScope,
  obsoleteSessionResult,
} from "../commands/commandSessionScope";
import { runAuthoringMutationWithHistory } from "../authoring/authoringHistoryMutation";
import { studyComputeDraftBlockedReason } from "../authoring/studyComputeDraftGuard";
import {
  meshPipelineStatusIsActive,
  normalizeMeshPipelineStatus,
  resolveMeshBuildStatusLabel,
} from "@/shared/domain/mesh/buildPipeline";
import { DEFAULT_RELAX_TORQUE_APM } from "@/shared/domain/physics/torqueUnits";
import { regionRuntimeBlockerPrefix } from "@/shared/domain/region/regionCapabilityCatalog";
import { createDefaultHysteresisStage } from "@/shared/domain/study/hysteresisDefaults";
import { findSweepNodeInTree, readStudyStageSource } from "@/shared/domain/study/studyStageSource";
import {
  buildAddStudyPipelineSweepMergePatch,
  buildRemoveStudyPipelineNodeMergePatch,
  hasStudyPipelineNode,
} from "@/shared/domain/study/sweepLoopPipelinePatch";
import {
  applyControlRoomUiState,
  exportControlRoomUiState,
} from "../persistence/controlRoomUiState";
import { bytesToBase64 } from "../persistence/ProjectDocumentController";
import {
  getLocalViewState,
  hasLocalViewChanged,
} from "../layout/localViewState";
import { markPendingTabSessionReplacement } from "../layout/tabRoutes";
import { canUseLocalDesktopFs } from "./runtimeContext";
import { remoteBackends } from "../remote/remoteBackends";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import {
  hasSessionActiveLaneDeclaration,
  resolveSessionAuthoringDiscretization,
} from "../resources/sessionDiscretization";
import {
  sessionRequestScopeKey,
  sessionResourceIdentityFromStatus,
} from "../resources/sessionResourceIdentity";
import {
  resolveActiveLaneOperation,
  type ActiveLaneOperationId,
} from "../resources/useActiveLaneCapabilities";

import { resolveArtifactAssessment } from "@/shared/domain/mesh/artifactAssessment";
import { mpiPreparesStudyMesh, routeStudyCompute } from "./computeEngineRun";
import { commandQueueNeedsRefresh, isActiveRuntimeCommandStatus } from "./runtimeCommandStatus";
import { isStudyComputeKind as isStudyCompute } from "../commands/studyComputeObservations";

import {
  buildAuthoredStudyStageCommand,
  buildStudyRuntimeCommand,
  type SimpleStudyRuntimeCommandKind,
  type StudyPhysicalStageCommandKind,
} from "./studyRuntimeCommandAdapters";
import {
  materializeCurrentLivePreparation,
  requiresSharedDomainMeshForLivePreparation,
} from "./livePreparationMaterialization";
import { addAntennaFieldSolveStudyCommand } from "./antennaFieldSolveStudyCommand";
import {
  getStageInitialStateChoice,
  matchesPreparedStageInitialState,
  preparedStageInitialStateChoice,
  stageInitialStateRequest,
} from "./studyStageInitialState";
import {
  captureStudyComputeInput,
  changedStudyComputeInput,
  regionRevisionPrecondition,
} from "./studyComputeInput";

type JsonRecord = Record<string, unknown>;
type RuntimeControlCommandKind = SimpleStudyRuntimeCommandKind | StudyPhysicalStageCommandKind;

function sessionRequestOptions(
  context: CommandContext,
): RequestOptions | undefined {
  return context.sessionScopeKey
    ? { sessionScopeKey: context.sessionScopeKey }
    : undefined;
}
type SolverProfileCommandRequest = Extract<
  StructuredCommandRequest,
  { kind: "set_solver_profile" }
>;
type RuntimeCommandWithPrecondition = StructuredCommandRequest & {
  precondition?: RuntimeCommandPrecondition | null;
};

const SOLVER_PROFILE_DEFAULT_MAX_SAMPLES = 256;
const SOLVER_PROFILE_DEFAULT_SAMPLE_INTERVAL_WALL_MS = 5_000;

interface RuntimePreconditionRefreshApi {
  sessions?: {
    current?: {
      status?: (options?: RequestOptions) => Promise<LiveStatusResource>;
    };
  };
  simulation?: {
    solver?: {
      status?: (options?: RequestOptions) => Promise<SolverStatusResource>;
    };
    stages?: {
      execution?: (options?: RequestOptions) => Promise<StageExecutionResource>;
    };
  };
}

const DEFAULT_RELAX_STAGE: JsonObject = {
  algorithm: "llg_overdamped",
  entrypoint_kind: "relax",
  kind: "relax",
  max_steps: "50000",
  torque_tolerance_apm: DEFAULT_RELAX_TORQUE_APM,
};

const DEFAULT_RUN_STAGE: JsonObject = {
  entrypoint_kind: "flat_run",
  kind: "run",
  until_seconds: "1e-9",
};

const DEFAULT_TABLE_AUTOSAVE_STAGE: JsonObject = {
  enabled: true,
  entrypoint_kind: "flat_table_autosave",
  kind: "table_autosave",
  table_autosave: {
    kind: "table_autosave",
    quantities: ["t", "step", "mx", "my", "mz", "e_drive"],
    sample_period_s: 5e-13,
    table_id: "default",
  },
};

const DEFAULT_AUTOSAVE_STAGE: JsonObject = {
  enabled: true,
  entrypoint_kind: "flat_autosave",
  kind: "autosave",
  output: { every_seconds: 2e-12, kind: "field", name: "m" },
  quantity: "m",
};

const DEFAULT_FFT_RESPONSE_STAGE: JsonObject = {
  enabled: true,
  entrypoint_kind: "flat_fft_response",
  kind: "fft_response",
  request: {
    analysis: "gamma",
    detrend: "linear",
    response_component: "my",
    schema_version: "spin_wave_response.request.v1",
    susceptibility_floor_fraction: 1e-6,
    weighting: "Ms_times_lumped_volume",
    window: "hann",
  },
};

const DEFAULT_ADD_FIELD_DRIVE_STAGE: JsonObject = {
  drive: {
    activation: { kind: "all_time_evolution" },
    amplitude_B_T: 1e-3,
    direction: [0, 1, 0],
    enabled: true,
    id: "k0-sinc-antenna",
    kind: "regional",
    name: "Uniform transverse k0 sinc antenna",
    spatial_profile: { kind: "uniform" },
    target: { kind: "global" },
    time_origin: "stage_local",
    waveform: {
      amplitude: 1,
      cutoff_hz: 40e9,
      kind: "sinc_pulse",
      t0: 50e-12,
    },
  },
  entrypoint_kind: "flat_add_field_drive",
  kind: "add_field_drive",
};

const DEFAULT_EIGENMODES_STAGE: JsonObject = {
  bc: "free",
  count: 10,
  damping_policy: "ignore",
  eigen_count: 10,
  eigen_damping_policy: "ignore",
  eigen_equilibrium_source: "relax",
  eigen_include_demag: true,
  eigen_magnetostatic_bc: "open",
  eigen_normalization: "unit_l2",
  eigen_spin_wave_bc: "free",
  eigen_target: "lowest",
  eigen_frequency_min: "",
  eigen_frequency_max: "",
  entrypoint_kind: "flat_eigenmodes",
  equilibrium_source: "relax",
  include_demag: true,
  kind: "eigenmodes",
  magnetostatic_bc: "open",
  normalization: "unit_l2",
  target: "lowest",
  frequency_min: "",
  frequency_max: "",
};

const DEFAULT_FREQUENCY_RESPONSE_STAGE: JsonObject = {
  bc: "free",
  damping_policy: "ignore",
  entrypoint_kind: "flat_frequency_response",
  equilibrium_source: "provided",
  excitation_field_au_per_m: [0, 0, 1],
  excitation_phase_rad: 0,
  frequencies_hz: [1e9],
  frequency_damping_policy: "ignore",
  frequency_equilibrium_source: "provided",
  frequency_excitation_field_au_per_m: [0, 0, 1],
  frequency_excitation_phase_rad: 0,
  frequency_include_demag: true,
  frequency_normalization: "unit_l2",
  frequency_observable: "susceptibility_tensor",
  frequency_solver_method: "auto",
  frequency_spin_wave_bc: "free",
  frequency_values_hz: [1e9],
  include_demag: true,
  kind: "frequency_response",
  normalization: "unit_l2",
  observable: "susceptibility_tensor",
};

const DEFAULT_HYSTERESIS_STAGE: JsonObject = createDefaultHysteresisStage();

const DEFAULT_SAVE_STATE_STAGE: JsonObject = {
  artifact_name: "state_snapshot",
  entrypoint_kind: "flat_save_state",
  kind: "save_state",
};

// Runtime states in which no durable run can be stopped any more.
const TERMINAL_RUNTIME_STATES: ReadonlySet<string> = new Set([
  "cancelled",
  "closed",
  "closing",
  "completed",
  "failed",
  "stopped",
  "succeeded",
]);

function disabledWithoutApi(context: CommandContext): string | null {
  return context.api ? null : "Control-room API is unavailable.";
}

function livePreparationDisabledReason(context: CommandContext): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;
  const preparation = resourceData<SimulationPreparationResource>(
    context,
    SIMULATION_PREPARATION_PATH,
  );
  if (!preparation) return "Simulation preparation is unavailable.";
  return preparation.status === "ready"
    ? null
    : `Live preparation is not ready (status: ${preparation.status}).`;
}

function isApiAvailable(context: CommandContext): boolean {
  return Boolean(context.api);
}

function isStageControlCommandKind(kind: RuntimeControlCommandKind): boolean {
  return (
    kind === "pause" ||
    kind === "resume" ||
    kind === "save_vtk" ||
    kind === "skip" ||
    kind === "stop"
  );
}

function runtimeCommandDisabledReason(
  context: CommandContext,
  kind: RuntimeControlCommandKind,
): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;

  if (isStudyCompute(kind)) {
    const draftReason = studyComputeDraftBlockedReason(context);
    if (draftReason) return draftReason;
  }

  const queue = resourceData<CommandQueueStatusResource>(
    context,
    SIMULATION_COMMANDS_PATH,
  );
  const backendControl = backendRuntimeControl(queue, kind);

  const state = runtimeState(context);
  if (!state) return "Runtime state is unavailable.";
  const queueState = runtimeCommandQueueState(context, queue, state);
  if (isStudyCompute(kind) && queueState === "refreshing") {
    return "Checking Compute status.";
  }
  const staleQueue = queueState !== "current";
  if (
    isStudyCompute(kind) &&
    !staleQueue &&
    queue?.commands.some((command) =>
      isActiveRuntimeCommandStatus(command.status),
    )
  ) {
    return "A runtime command is already active.";
  }
  // Accepted runtimes (Docker API-only) stop a durable run through task
  // cancellation, which is legal before the solver runs: waiting for
  // Compute/Solve, awaiting a command, or still preparing. The backend
  // readiness is the single source of truth for that lifecycle, so a fresh
  // enabled Stop control is honoured for any non-terminal local state.
  if (
    kind === "stop" &&
    backendControl?.enabled === true &&
    !staleQueue &&
    !TERMINAL_RUNTIME_STATES.has(state)
  ) {
    return null;
  }
  // Accepted Docker runs expose these two postprocessing commands after a
  // terminal result, even though the general command queue is no longer
  // accepting commands. Honor only a fresh, explicit backend readiness entry;
  // this does not enable Solve or any other mutation. Keep the field-data
  // capability check because it describes whether the browser can consume it.
  const sessionStatus = resourceData<LiveStatusResource>(context, SESSION_STATUS_RESOURCE_KEY);
  const execution = resourceData<StageExecutionResource>(context, SIMULATION_STAGES_EXECUTION_PATH);
  const finishedRun = Boolean(execution?.run_id
    && execution.run_id === sessionStatus?.run?.run_id
    && TERMINAL_RUNTIME_STATES.has(execution.runtime_state));
  if (
    (kind === "compute_fields" || kind === "compute_energies") &&
    (TERMINAL_RUNTIME_STATES.has(state) ||
      (finishedRun && (state === "awaiting_command" || state === "idle"))) &&
    state !== "closed" &&
    state !== "closing" &&
    backendControl?.enabled === true &&
    !staleQueue &&
    (kind !== "compute_fields" || sessionStatus?.capabilities.binary_fields === true)
  ) {
    return null;
  }
  const stateReason = runtimeCommandStateDisabledReason(context, kind, state);
  if (backendControl && !backendControl.enabled) {
    const backendReason = backendControl.reason ?? "Runtime command is unavailable.";
    if (
      stateReason === null &&
      (backendRuntimeControlReasonIsStateDerived(kind, backendReason) ||
        (staleQueue &&
          backendRuntimeControlReasonIsActiveCommandDerived(backendReason)))
    ) {
      return null;
    }
    return backendReason;
  }

  return stateReason;
}

function runtimeCommandStateDisabledReason(
  context: CommandContext,
  kind: RuntimeControlCommandKind,
  state: string,
): string | null {
  switch (kind) {
    case "pause":
      return state === "running" ? null : "Runtime is not running.";
    case "resume":
      return state === "paused" ? null : "Runtime is not paused.";
    case "save_vtk":
      return state === "running" || state === "paused"
        ? "Runtime is already active."
        : null;
    case "stop":
      return state === "running" || state === "paused"
        ? null
        : "Runtime is not active.";
    case "skip": {
      const stage = resourceData<StageExecutionResource>(
        context,
        SIMULATION_STAGES_EXECUTION_PATH,
      );
      if (stage?.active_stage_index == null) {
        return "No active stage is available to skip.";
      }
      if (hasStageCommandInput(context.input)) {
        const target = commandInputStageId(context.input);
        if (!target || activeStageId(stage) !== target) {
          return "Only the clicked active stage can be skipped.";
        }
      }
      return state === "running" || state === "paused"
        ? null
        : "Runtime is not in an active stage.";
    }
    case "compute_energies":
    case "compute_fields":
    case "solve":
    case "run":
    case "relax":
      if (state === "running" || state === "paused") {
        return "Runtime is already active.";
      }
      return runtimeReadinessDisabledReason(context, kind);
  }
}

function backendRuntimeControlReasonIsStateDerived(
  kind: RuntimeControlCommandKind,
  reason: string,
): boolean {
  switch (kind) {
    case "pause":
      return reason === "Runtime is not running.";
    case "resume":
      return reason === "Runtime is not paused.";
    case "stop":
      return reason === "Runtime is not active.";
    case "skip":
      return (
        reason === "No active stage is available to skip." ||
        reason === "Runtime is not in an active stage."
      );
    case "compute_energies":
    case "compute_fields":
    case "solve":
    case "run":
    case "relax":
      return false;
    case "save_vtk":
      return reason === "Runtime is already active.";
  }
}

function backendRuntimeControlReasonIsActiveCommandDerived(reason: string): boolean {
  return reason === "A runtime command is already active.";
}

function runtimeCommandQueueState(
  context: CommandContext,
  queue: CommandQueueStatusResource | null | undefined,
  state: string,
): "current" | "refreshing" | "obsolete" {
  if (state === "running" || state === "paused") return "current";
  if (state === "idle" && !queueHasActiveCommandDerivedControl(queue)) {
    return "current";
  }
  const queueRevision = numericRevision(queue?.revision);
  // The ribbon can report awaiting_command while the current run is waiting for Solve.
  if (state === "waiting_for_compute" || state === "waiting_for_solve" || state === "awaiting_command") {
    const commandsRevision = commandRevisionPrecondition(context);
    if (commandsRevision !== undefined && commandsRevision > 0) {
      return commandQueueNeedsRefresh(queueRevision, commandsRevision) ? "refreshing" : "current";
    }
  }
  const lifecycleRevision = runtimeLifecycleRevision(context);
  return queueRevision !== null && lifecycleRevision !== null && queueRevision < lifecycleRevision
    ? "obsolete"
    : "current";
}

function queueHasActiveCommandDerivedControl(
  queue: CommandQueueStatusResource | null | undefined,
): boolean {
  return Boolean(
    queue?.runtime_controls?.some(
      (entry) =>
        entry.enabled === false &&
        typeof entry.reason === "string" &&
        backendRuntimeControlReasonIsActiveCommandDerived(entry.reason),
    ),
  );
}

function numericRevision(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function runtimeLifecycleRevision(context: CommandContext): number | null {
  const solver = resourceData<SolverStatusResource>(
    context,
    SIMULATION_SOLVER_STATUS_PATH,
  );
  const stage = resourceData<StageExecutionResource>(
    context,
    SIMULATION_STAGES_EXECUTION_PATH,
  );
  const solverRevision = numericRevision(solver?.revision);
  const stageRevision = numericRevision(stage?.revision);
  if (solverRevision === null) return stageRevision;
  if (stageRevision === null) return solverRevision;
  return Math.max(solverRevision, stageRevision);
}

function backendRuntimeControl(
  queue: CommandQueueStatusResource | null | undefined,
  kind: RuntimeControlCommandKind,
): CommandQueueStatusResource["runtime_controls"][number] | null {
  return queue?.runtime_controls?.find((entry) => entry.kind === kind) ?? null;
}

function runtimeReadinessDisabledReason(
  context: CommandContext,
  kind: Extract<
    SimpleStudyRuntimeCommandKind,
    "compute_energies" | "compute_fields" | "solve"
  > | StudyPhysicalStageCommandKind,
): string | null {
  const status = resourceData<LiveStatusResource>(
    context,
    SESSION_STATUS_RESOURCE_KEY,
  );
  if (!status) return "Session status is unavailable.";

  if (isStudyCompute(kind)) {
    // Session and solver data refresh independently. Wait for both before
    // capturing the mesh revision for the first Compute.
    if (
      status.lifecycle?.solver === "materializing_script" ||
      status.solver?.state === "materializing_script" ||
      runtimeState(context) === "materializing_script"
    ) {
      return "Wait for the script model to finish loading.";
    }
    if (isMeshBuildRunning(context)) return "A mesh build is still running.";
    const readiness = resourceData<ModelReadinessResource>(
      context,
      MODEL_READINESS_PATH,
    );
    if (!readiness) return "Model readiness is unavailable.";
    const sceneRevision = status.resources.scene_revision;
    if (sceneRevision == null) return "No scene model is loaded.";
    if (readiness.scene_revision !== sceneRevision) {
      return "Model readiness is stale for the current scene.";
    }
    const displayedSceneRevision = sceneBaseRevision(resourceData<SceneResource>(context, MODEL_SCENE_PATH));
    if (displayedSceneRevision !== null && displayedSceneRevision !== sceneRevision) {
      return "The displayed Study changed. Wait for the current scene to refresh.";
    }
    if (!readiness.ready_to_run && kind === "solve" &&
        mpiPreparesStudyMesh(context, status.session?.session_id, readiness)) return null;
    return readiness.ready_to_run
      ? null
      : readiness.blockers[0] ??
          "Complete the model checklist before running.";
  }

  if (kind === "compute_fields" && !status.capabilities.binary_fields) {
    return "Field data plane is unavailable.";
  }

  const sceneRevision = status.resources.scene_revision;
  if (sceneRevision == null) return "No scene model is loaded.";

  if (hasRuntimeGeometryBlocker(context)) {
    return "Resolve geometry validation blockers before running runtime commands.";
  }

  const regionBlocker = regionOwnedRuntimeBlockerReason(context);
  if (regionBlocker) return regionBlocker;

  if (isMeshBuildRunning(context)) {
    return "A mesh build is still running.";
  }

  if (!requiresExplicitMesh(status)) return null;

  if (status.resources.mesh_revision <= 0) {
    return "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.";
  }

  const manifest = resourceData<MeshSharedDomainManifestResource>(
    context,
    MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  );
  if (!manifest) return "Shared-domain mesh manifest is unavailable.";

  const readiness = resourceData<ModelReadinessResource>(context, MODEL_READINESS_PATH);
  if (
    readiness?.scene_revision === sceneRevision &&
    manifest.revision === status.resources.mesh_revision
  ) {
    const meshCheck = readiness.checks.find((check) => check.id === "discretization");
    if (meshCheck) {
      return meshCheck.state === "complete"
        ? null
        : meshCheck.reason ?? "Build a current shared-domain mesh before running.";
    }
  }

  if (
    manifest.source_scene_revision == null &&
    manifest.validated_for_scene_revision == null
  ) {
    return sharedDomainMeshReadyWithoutSceneProvenance(context)
      ? null
      : "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.";
  }
  if (!resolveArtifactAssessment({ manifest, sceneRevision }).runAllowed) {
    return "Build a current shared-domain mesh before running. Open Mesh Jobs or Build Shared-Domain Mesh.";
  }

  return null;
}

function regionOwnedRuntimeBlockerReason(context: CommandContext): string | null {
  const resource = resourceData<RegionDiagnosticsResource>(
    context,
    MODEL_REGION_DIAGNOSTICS_PATH,
  );
  const diagnostic = resource?.diagnostics.find((entry) => {
    const gate = entry.capability_gate ?? "";
    const severity = entry.severity.toLowerCase();
    return (
      gate.startsWith("regions.") &&
      (severity === "warning" || severity === "error" || severity === "fatal")
    );
  });
  if (!diagnostic) return null;
  return `${regionRuntimeBlockerPrefix(diagnostic.capability_gate)}: ${diagnostic.message}`;
}

function isMeshBuildRunning(context: CommandContext): boolean {
  const activeBuild = resourceData<MeshActiveBuildResource>(
    context,
    MESHING_BUILDS_CURRENT_PATH,
  );
  const activeBuildRecord = asRecord(activeBuild);
  const phases = activeMeshBuildPhases(activeBuildRecord?.mesh_pipeline_status);
  // A failed build leaves unstarted downstream steps marked pending.
  // Keep explicit activity (including a retry) authoritative.
  const failed = activeBuildRecord?.active_build === null &&
    phases.some(phase => phase.status.toLowerCase() === "failed");
  const buildStatus =
    asString(activeBuildRecord?.status) ??
    resolveMeshBuildStatusLabel(
      asRecord(activeBuildRecord?.active_build),
      failed ? phases.filter(phase => phase.status.toLowerCase() !== "pending") : phases,
    );
  return meshPipelineStatusIsActive(buildStatus);
}

function activeMeshBuildPhases(value: unknown) {
  return normalizeMeshPipelineStatus(value).filter(
    (phase) => phase.id.toLowerCase() !== "ready",
  );
}

function sharedDomainMeshReadyWithoutSceneProvenance(
  context: CommandContext,
): boolean {
  const activeBuild = resourceData<MeshActiveBuildResource>(
    context,
    MESHING_BUILDS_CURRENT_PATH,
  );
  const activeBuildRecord = asRecord(activeBuild);
  const status = asString(activeBuildRecord?.status)?.toLowerCase();
  if (status && meshReadyStatus(status)) return true;

  return normalizeMeshPipelineStatus(
    activeBuildRecord?.mesh_pipeline_status,
  ).some(
    (phase) =>
      meshReadinessPhaseId(phase.id) &&
      meshReadyStatus(phase.status.toLowerCase()),
  );
}

function meshReadinessPhaseId(id: string): boolean {
  const normalized = id.toLowerCase();
  return normalized === "ready" || normalized === "readiness";
}

function meshReadyStatus(status: string): boolean {
  return (
    status === "active" ||
    status === "available" ||
    status === "completed" ||
    status === "done" ||
    status === "ready" ||
    status === "success" ||
    status === "succeeded"
  );
}

export function requiresExplicitMesh(status: LiveStatusResource): boolean {
  const lane = resolveSessionAuthoringDiscretization(status);
  return hasSessionActiveLaneDeclaration(status)
    ? lane === "fem"
    : status.capabilities.explicit_topology || lane === "fem";
}

function asRecord(value: unknown): JsonRecord | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function recordHasMessage(record: JsonRecord): boolean {
  return Boolean(
    asString(record.message) ??
      asString(record.error) ??
      asString(record.reason) ??
      asString(record.detail),
  );
}

function recordBlocksRuntime(record: JsonRecord): boolean {
  const blocks = Array.isArray(record.blocks) ? record.blocks : [];
  return blocks.some((block) =>
    [
      "compute",
      "compute_energies",
      "compute_fields",
      "run",
      "runtime",
      "solve",
      "solver",
      "solver_run",
    ].includes(String(block).toLowerCase()),
  );
}

function hasRuntimeGeometryBlocker(context: CommandContext): boolean {
  const validation = resourceData<unknown>(
    context,
    MODEL_GEOMETRY_VALIDATION_PATH,
  );

  const visit = (value: unknown, keyHint = ""): boolean => {
    if (Array.isArray(value)) return value.some((entry) => visit(entry, keyHint));
    const record = asRecord(value);
    if (!record) return false;

    const severity = asString(record.severity)?.toLowerCase();
    const status = asString(record.status)?.toLowerCase();
    const key = keyHint.toLowerCase();
    if (record.dirty === true) return true;
    const blocking =
      record.blocking === true ||
      recordBlocksRuntime(record) ||
      key.includes("runtime") ||
      key.includes("solver") ||
      severity === "error" ||
      severity === "fatal" ||
      status === "blocked" ||
      status === "invalid";
    if (blocking && recordHasMessage(record)) return true;

    return Object.entries(record).some(([childKey, child]) =>
      visit(child, childKey),
    );
  };

  return visit(validation);
}

function saveCheckpointDisabledReason(context: CommandContext): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;

  const state = runtimeState(context);
  if (state === "running" || state === "paused") return null;

  const stage = resourceData<StageExecutionResource>(
    context,
    SIMULATION_STAGES_EXECUTION_PATH,
  );
  if (stage?.active_stage_index != null) return null;

  const currentRun = resourceData<CurrentRunResource>(
    context,
    SIMULATION_RUN_CURRENT_PATH,
  );
  if (currentRun && currentRun.total_steps > 0) return null;

  return "No runtime magnetization state is available to checkpoint.";
}

function restoreCheckpointDisabledReason(context: CommandContext): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;

  const checkpoint = resolveCheckpointForRestore(context);
  if (!checkpoint) return "No checkpoint is selected.";
  if (checkpoint.resume_class !== "exact_resume") {
    return `Selected checkpoint cannot be resumed exactly (${checkpoint.resume_class}).`;
  }
  return null;
}

/** Deleting is never implicit: the caller names the checkpoint to discard. */
function discardCheckpointDisabledReason(context: CommandContext): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;
  return resolveCheckpointIdInput(context.input) === null
    ? "No checkpoint is selected."
    : null;
}

function exportStateDisabledReason(context: CommandContext): string | null {
  return disabledWithoutApi(context);
}

function discardPausedStateDisabledReason(context: CommandContext): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;

  return runtimeState(context) === "paused"
    ? null
    : "Runtime is not paused.";
}

function resourceData<T>(context: CommandContext, key: string): T | null {
  return (context.resourceData?.[key] as T | null | undefined) ?? null;
}

function solverProfileDisabledReason(context: CommandContext): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;

  const status = resourceData<LiveStatusResource>(
    context,
    SESSION_STATUS_RESOURCE_KEY,
  );
  return status ? null : "Session status is unavailable.";
}

function solverProfileResource(context: CommandContext): SolverProfileResource | null {
  return resourceData<SolverProfileResource>(
    context,
    DIAGNOSTICS_SOLVER_PROFILE_PATH,
  );
}

function solverProfileEnabled(context: CommandContext): boolean {
  const profile = solverProfileResource(context);
  return (
    profile?.config.enabled === true ||
    profile?.state === "active" ||
    profile?.state === "enabled"
  );
}

function isRuntimeCommandActive(
  context: CommandContext,
  kind: SimpleStudyRuntimeCommandKind,
  reason?: string,
): boolean {
  return Boolean(activeRuntimeCommandResource(context, kind, reason));
}

function activeRuntimeCommandResource(
  context: CommandContext,
  kind: SimpleStudyRuntimeCommandKind,
  reason?: string,
): CommandActiveResource | null {
  const queue = resourceData<CommandQueueStatusResource>(
    context,
    SIMULATION_COMMANDS_PATH,
  );
  const state = runtimeState(context);
  if (state && runtimeCommandQueueState(context, queue, state) !== "current") {
    return null;
  }
  const command = queue?.commands.find(
    (entry) =>
      entry.kind === kind &&
      isActiveRuntimeCommandStatus(entry.status) &&
      (reason === undefined || entry.reason === reason),
  );
  return command?.command_id
    ? {
        commandId: command.command_id,
        kind: "command",
        label: `${command.kind} ${command.status}`,
      }
    : null;
}

function resolveCheckpointIdInput(input: unknown): string | null {
  if (typeof input === "string" && input.length > 0) return input;
  if (input && typeof input === "object" && "checkpointId" in input) {
    const checkpointId = (input as { checkpointId?: unknown }).checkpointId;
    return typeof checkpointId === "string" && checkpointId.length > 0
      ? checkpointId
      : null;
  }
  return null;
}

function resolveCheckpointForRestore(context: CommandContext): CheckpointEntry | null {
  const checkpointId = resolveCheckpointIdInput(context.input);
  const catalog = resourceData<CheckpointListResource>(
    context,
    PERSISTENCE_CHECKPOINTS_PATH,
  );
  if (checkpointId) {
    return (
      catalog?.checkpoints.find(
        (checkpoint) => checkpoint.checkpoint_id === checkpointId,
      ) ?? ({ checkpoint_id: checkpointId, resume_class: "logical_resume" } as CheckpointEntry)
    );
  }
  return catalog?.checkpoints[0] ?? null;
}

function runtimeState(context: CommandContext): string | null {
  const solver = resourceData<SolverStatusResource>(
    context,
    SIMULATION_SOLVER_STATUS_PATH,
  );
  if (solver?.runtime_state) return solver.runtime_state;

  const stage = resourceData<StageExecutionResource>(
    context,
    SIMULATION_STAGES_EXECUTION_PATH,
  );
  return stage?.runtime_state ?? null;
}

function commandAdmissionRevision(
  status: LiveStatusResource | null | undefined,
): number | undefined {
  // The durable command journal can advance without growing the visible queue.
  const revision = status?.resources?.commands_revision;
  return typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0
    ? revision
    : undefined;
}

function commandRevisionPrecondition(context: CommandContext): number | undefined {
  return commandAdmissionRevision(
    resourceData<LiveStatusResource>(context, SESSION_STATUS_RESOURCE_KEY),
  );
}

function activeStageId(stage: StageExecutionResource | null | undefined): string | null {
  const index = stage?.active_stage_index;
  if (index == null) return null;
  return stage?.stages?.find((entry) => entry.index === index)?.stage_id
    ?? stage?.stages?.[index]?.stage_id ?? null;
}

function activeStageTarget(
  context: CommandContext,
): RuntimeCommandTarget {
  const stage = resourceData<StageExecutionResource>(
    context,
    SIMULATION_STAGES_EXECUTION_PATH,
  );
  const activeIndex = stage?.active_stage_index;
  const stageId = activeStageId(stage);
  if (stageId) {
    return { kind: "stage_id", stage_id: stageId };
  }
  if (activeIndex != null) {
    return { kind: "stage_index", stage_index: activeIndex };
  }
  return { kind: "current_stage" };
}

function runtimeCommandPrecondition(
  context: CommandContext,
  kind: RuntimeControlCommandKind,
  overrides: RuntimeCommandPrecondition = {},
): RuntimeCommandPrecondition | undefined {
  const stage = resourceData<StageExecutionResource>(
    context,
    SIMULATION_STAGES_EXECUTION_PATH,
  );
  const state = runtimeState(context);
  const commandRevision = commandRevisionPrecondition(context);
  const status = resourceData<LiveStatusResource>(context, SESSION_STATUS_RESOURCE_KEY);
  const computeInput = isStudyCompute(kind) && status
    ? captureStudyComputeInput(status)
    : regionRevisionPrecondition(status);
  const precondition: RuntimeCommandPrecondition = {
    ...computeInput,
    ...(state ? { runtime_state: state } : {}),
    ...(stage && isStageControlCommandKind(kind)
      ? { stage_execution_revision: stage.revision }
      : {}),
    ...(commandRevision === undefined
      ? {}
      : { command_revision: commandRevision }),
    ...overrides,
  };

  return Object.keys(precondition).length > 0 ? precondition : undefined;
}

function buildRuntimeCommandFromContext(
  context: CommandContext,
  kind: SimpleStudyRuntimeCommandKind,
  options: {
    precondition?: RuntimeCommandPrecondition;
    reason?: string;
    target?: RuntimeCommandTarget;
  } = {},
): StructuredCommandRequest {
  return buildStudyRuntimeCommand(kind, {
    precondition: runtimeCommandPrecondition(context, kind, options.precondition),
    reason: options.reason,
    target:
      options.target ??
      (kind === "pause" ||
      kind === "resume" ||
      kind === "save_vtk" ||
      kind === "skip" ||
      kind === "stop"
        ? activeStageTarget(context)
        : undefined),
  });
}

function buildSolverProfileCommand(
  context: CommandContext,
): SolverProfileCommandRequest {
  const requestedEnabled =
    typeof context.input === "boolean"
      ? context.input
      : !solverProfileEnabled(context);
  const current = solverProfileResource(context);
  const maxSamples = requestedEnabled
    ? Math.min(
        Math.max(current?.config.max_samples ?? SOLVER_PROFILE_DEFAULT_MAX_SAMPLES, 1),
        SOLVER_PROFILE_DEFAULT_MAX_SAMPLES,
      )
    : current?.config.max_samples ?? SOLVER_PROFILE_DEFAULT_MAX_SAMPLES;
  const sampleEvery = current?.config.sample_every ?? 1;
  const sampleIntervalWallMs = requestedEnabled
    ? Math.max(
        current?.config.sample_interval_wall_ms ??
          SOLVER_PROFILE_DEFAULT_SAMPLE_INTERVAL_WALL_MS,
        SOLVER_PROFILE_DEFAULT_SAMPLE_INTERVAL_WALL_MS,
      )
    : current?.config.sample_interval_wall_ms ?? 0;
  const reason = requestedEnabled
    ? "enable_solver_profile"
    : "disable_solver_profile";

  return {
    client_intent_id: createSolverProfileClientIntentId(reason),
    kind: "set_solver_profile",
    profile: {
      emit_engine_log: false,
      enabled: requestedEnabled,
      max_samples: maxSamples,
      persist_artifact: requestedEnabled,
      sample_every: sampleEvery,
      sample_interval_wall_ms: sampleIntervalWallMs,
    },
    reason,
    requested_at_unix_ms: Date.now(),
    target: { kind: "study" },
  };
}

function createSolverProfileClientIntentId(reason: string): string {
  const random =
    typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
      ? crypto.randomUUID()
      : Math.random().toString(36).slice(2);
  return `diagnostics:solver-profiler:${reason}:${Date.now()}:${random}`;
}

function commandRevision(response: { command_id?: string | null }, fallback: string): string {
  return response.command_id ?? `${fallback}:${Date.now()}`;
}

function invalidateRuntimeControlResources(
  context: CommandContext,
  revision: string | number,
): void {
  context.resources?.invalidate(SIMULATION_COMMANDS_PATH, revision);
  context.resources?.invalidate(SIMULATION_STAGES_EXECUTION_PATH, revision);
  context.resources?.invalidate(SIMULATION_SOLVER_STATUS_PATH, revision);
}

function invalidateSolverProfileResources(
  context: CommandContext,
  revision: string | number,
): void {
  context.resources?.invalidate(SIMULATION_COMMANDS_PATH, revision);
  context.resources?.invalidate(SESSION_STATUS_RESOURCE_KEY, revision);
  context.resources?.invalidate(DIAGNOSTICS_SOLVER_PROFILE_PATH, revision);
  context.resources?.invalidate(DIAGNOSTICS_ENGINE_LOG_PATH, revision);
}

function invalidateCheckpointResources(
  context: CommandContext,
  revision: string | number,
): void {
  context.resources?.invalidate(PERSISTENCE_CHECKPOINTS_PATH, revision);
  context.resources?.invalidate(SESSION_STATUS_RESOURCE_KEY, revision);
}

function invalidateRestoredStateResources(
  context: CommandContext,
  revision: string | number,
): void {
  invalidateCheckpointResources(context, revision);
  context.resources?.invalidate(DATA_FIELDS_PATH, revision);
  context.resources?.invalidatePrefix(DATA_FIELDS_PATH, revision);
  context.resources?.invalidate(DATA_SCALARS_PATH, revision);
  context.resources?.invalidatePrefix(DATA_SCALARS_PATH, revision);
  context.resources?.invalidate(SIMULATION_SOLVER_ENERGIES_CURRENT_PATH, revision);
  context.resources?.invalidatePrefix(SIMULATION_SOLVER_ENERGIES_HISTORY_PATH, revision);
  context.resources?.invalidatePrefix(
    SIMULATION_OBJECT_METRICS_PATH.split("{object_id}")[0],
    revision,
  );
  context.resources?.invalidate(VISUALIZATION_STATE_PATH, revision);
}

function hysteresisSnapshotArtifactRefFromLegacyResource(
  snapshotResourceRef: string | null | undefined,
): string | null {
  const trimmed = snapshotResourceRef?.trim();
  const fieldVectorPrefix = DATA_FIELD_VECTOR_PATH.split("{quantity_id}")[0];
  if (
    !trimmed ||
    trimmed.startsWith(fieldVectorPrefix) ||
    trimmed.startsWith("http://") ||
    trimmed.startsWith("https://")
  ) {
    return null;
  }
  return trimmed;
}

function invalidateHysteresisReturnToLiveResources(context: CommandContext): void {
  context.resources?.invalidatePrefix(
    DATA_FIELD_VECTOR_PATH.split("{quantity_id}")[0],
    `hysteresis-return-to-live:${Date.now()}`,
  );
}

function invalidateImportedSessionResources(
  context: CommandContext,
  revision: string | number,
): void {
  invalidateRestoredStateResources(context, revision);
  context.resources?.invalidate(SESSIONS_PATH, revision);
  context.resources?.invalidate(PERSISTENCE_IMPORTS_PATH, revision);
  context.resources?.invalidate(MODEL_SCENE_PATH, revision);
  context.resources?.invalidate(MODEL_READINESS_PATH, revision);
  context.resources?.invalidate(MODEL_STUDY_PATH, revision);
  context.resources?.invalidate(SIMULATION_RUN_CURRENT_PATH, revision);
  context.resources?.invalidate(SIMULATION_STAGES_EXECUTION_PATH, revision);
  context.resources?.invalidate(SIMULATION_SOLVER_STATUS_PATH, revision);
}

function maybeDownloadFmsExport(filename: string, fmsBase64: string): void {
  if (
    typeof document === "undefined" ||
    typeof URL === "undefined" ||
    typeof Blob === "undefined" ||
    typeof atob === "undefined"
  ) {
    return;
  }

  const binary = atob(fmsBase64);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  const url = URL.createObjectURL(
    new Blob([bytes], { type: "application/octet-stream" }),
  );
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  anchor.click();
  URL.revokeObjectURL(url);
}

function maybeDownloadBinaryExport(
  filename: string,
  data: BlobPart,
  contentType = "application/octet-stream",
): void {
  if (
    typeof document === "undefined" ||
    typeof URL === "undefined" ||
    typeof Blob === "undefined"
  ) {
    return;
  }

  const url = URL.createObjectURL(new Blob([data], { type: contentType }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  anchor.click();
  URL.revokeObjectURL(url);
}

function artifactFileName(artifactRef: string): string {
  return artifactRef.split("/").filter(Boolean).pop() ?? "field-state.h5";
}

function resolveHysteresisPointCommandInput(
  input: unknown,
): HysteresisPointCommandInput | null {
  if (!input || typeof input !== "object" || Array.isArray(input)) return null;
  const candidate = input as Partial<HysteresisPointCommandInput>;
  if (!candidate.stageId || !candidate.point) return null;
  return {
    point: candidate.point,
    stageId: candidate.stageId,
  };
}

function resolveHysteresisLoopCommandInput(
  input: unknown,
): HysteresisLoopCommandInput | null {
  if (!input || typeof input !== "object" || Array.isArray(input)) return null;
  const candidate = input as Partial<HysteresisLoopCommandInput>;
  if (!candidate.stageId || !Array.isArray(candidate.points)) return null;
  return {
    points: candidate.points,
    stageId: candidate.stageId,
  };
}

export function hysteresisPointSelectionPayload(input: HysteresisPointCommandInput) {
  return {
    kind: "analysis.chart-point" as const,
    label: `Point ${input.point.point_id} (${input.point.field_value_mT} mT)`,
    nodeId: `analysis:hysteresis:${input.stageId}:point:${input.point.point_id}`,
    objectId: null,
    ref: {
      type: "analysis-chart-point" as const,
      kind: "analysis.chart-point" as const,
      nodeId: `analysis:hysteresis:${input.stageId}:point:${input.point.point_id}`,
      chartId: `hysteresis:${input.stageId}`,
      tableId: `hysteresis:${input.stageId}`,
      seriesId: `hysteresis:${input.stageId}:m`,
      quantity: "m",
      rowIndex: input.point.point_id,
      stageId: input.stageId,
      pointId: input.point.point_id,
      x: input.point.field_value_mT,
      y: input.point.m_parallel,
      snapshotId: input.point.snapshot_id ?? null,
      targetId: `hysteresis-step:${input.stageId}:${input.point.point_id}`,
      targetKind: "hysteresis-step" as const,
      quantityId: "m",
    },
  };
}

function hysteresisPointCsv(input: HysteresisPointCommandInput): string {
  const point = input.point;
  const mAvg = point.m_avg ?? [];
  const rows: Array<[string, string | number | null | undefined]> = [
    ["stage_id", input.stageId],
    ["point_id", point.point_id],
    ["field_value_mT", point.field_value_mT],
    ["protocol_role", point.protocol_role],
    ["branch_id", point.branch_id],
    ["branch_index", point.branch_index],
    ["minor_loop_id", point.minor_loop_id],
    ["m_parallel", point.m_parallel],
    ["m_oop", point.m_oop],
    ["m_ip", point.m_ip],
    ["m_x", mAvg[0]],
    ["m_y", mAvg[1]],
    ["m_z", mAvg[2]],
    ["status", point.status],
    ["settle_status", point.settle_status],
    ["snapshot_id", point.snapshot_id],
    ["snapshot_storage_status", point.snapshot_storage_status],
    ["snapshot_resource_ref", point.snapshot_resource_ref],
  ];
  return [
    "key,value",
    ...rows.map(([key, value]) => `${csvCell(key)},${csvCell(value ?? "")}`),
  ].join("\n");
}

function hysteresisLoopCsv(input: HysteresisLoopCommandInput): string {
  const header = [
    "stage_id",
    "point_id",
    "field_value_mT",
    "protocol_role",
    "branch_id",
    "branch_index",
    "minor_loop_id",
    "m_parallel",
    "m_oop",
    "m_ip",
    "m_x",
    "m_y",
    "m_z",
    "status",
    "settle_status",
    "snapshot_id",
    "snapshot_storage_status",
    "snapshot_resource_ref",
  ];
  const rows = input.points.map((point) => {
    const mAvg = point.m_avg ?? [];
    return [
      input.stageId,
      point.point_id,
      point.field_value_mT,
      point.protocol_role,
      point.branch_id,
      point.branch_index,
      point.minor_loop_id,
      point.m_parallel,
      point.m_oop,
      point.m_ip,
      mAvg[0],
      mAvg[1],
      mAvg[2],
      point.status,
      point.settle_status,
      point.snapshot_id,
      point.snapshot_storage_status,
      point.snapshot_resource_ref,
    ];
  });
  return [
    header.map(csvCell).join(","),
    ...rows.map((row) =>
      row.map((value) => csvCell(value ?? "")).join(","),
    ),
  ].join("\n");
}

function csvCell(value: string | number): string {
  const text = String(value);
  if (!/[",\n]/.test(text)) return text;
  return `"${text.replace(/"/g, '""')}"`;
}

function hysteresisBookmarkPointRequest(
  input: HysteresisPointCommandInput,
): HysteresisBookmarkPointRequest {
  return {
    point_id: input.point.point_id,
  };
}

function invalidateHysteresisBookmarkResources(
  context: CommandContext,
  stageId: string,
  revision: number,
): void {
  const encodedStageId = encodeURIComponent(stageId);
  context.resources?.invalidate(
    ANALYSIS_HYSTERESIS_BOOKMARKS_PATH.replace("{stage_id}", encodedStageId),
    revision,
  );
  context.resources?.invalidatePrefix(
    SIMULATION_STAGE_HYSTERESIS_EXECUTION_TREE_PATH.replace(
      "{stage_id}",
      encodedStageId,
    ),
    revision,
  );
}

interface ImportStateInput {
  fmsBase64?: string;
  fms_base64?: string;
  serverPath?: string;
  server_path?: string;
  path?: string;
  stagedImportToken?: string;
  staged_import_token?: string;
  restoreMode?: "resume" | "visualization_only" | "replace_project";
  restore_mode?: "resume" | "visualization_only" | "replace_project";
}

interface FieldStateInput {
  artifactRef?: string;
  artifact_ref?: string;
  contentBase64?: string;
  content_base64?: string;
  path?: string;
  serverPath?: string;
  server_path?: string;
  relativePath?: string;
  relative_path?: string;
  targetPath?: string;
  target_path?: string;
  saveToServer?: boolean;
  fileName?: string;
  file_name?: string;
  format?: string;
  target?: FieldStateTargetRef;
}

interface HysteresisPointCommandInput {
  point: HysteresisPointSchema;
  stageId: string;
}

interface HysteresisLoopCommandInput {
  points: HysteresisPointSchema[];
  stageId: string;
}

function resolveFieldStateInput(input: unknown): FieldStateInput | null {
  if (!input || typeof input !== "object" || Array.isArray(input)) return null;
  return input as FieldStateInput;
}

function resolveFieldStateTarget(context: CommandContext): FieldStateTargetRef | null {
  const input = resolveFieldStateInput(context.input);
  if (input?.target?.kind && input.target.id) return input.target;

  const selection = context.selection?.get();
  if (selection?.ref?.type === "scene-object") {
    return { kind: "object", id: selection.ref.objectId };
  }
  if (selection?.ref?.type === "airbox") {
    return { kind: "airbox", id: "airbox" };
  }
  if (selection?.objectId) {
    return { kind: "object", id: selection.objectId };
  }
  return null;
}

function fieldStateSaveDisabledReason(context: CommandContext): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;

  const target = resolveFieldStateTarget(context);
  if (!target) return "Select an object before saving a field state.";
  if (target.kind !== "object") {
    return "Field-state save currently supports selected object magnetization.";
  }
  return null;
}

function fieldStateLoadDisabledReason(context: CommandContext): string | null {
  const apiReason = disabledWithoutApi(context);
  if (apiReason) return apiReason;

  const target = resolveFieldStateTarget(context);
  if (!target) return "Select an object or airbox before loading a field state.";
  if (target.kind !== "object" && target.kind !== "airbox") {
    return "Field-state load supports selected objects and the airbox.";
  }
  return null;
}

function fieldStateQuantityId(target: FieldStateTargetRef): string {
  return target.kind === "airbox" ? "H_eff" : "m";
}

function fieldStateImportMode(target: FieldStateTargetRef): "apply" | "attach" {
  return target.kind === "airbox" ? "attach" : "apply";
}

async function resolveObjectFieldStateTarget(
  context: CommandContext,
): Promise<FieldStateTargetRef | null> {
  const selectedTarget = resolveFieldStateTarget(context);
  if (selectedTarget?.kind === "object") return selectedTarget;

  const scene = await context.api?.model.scene();
  const objects = sceneObjects(scene);
  if (objects.length !== 1) return null;
  return { kind: "object", id: objects[0] };
}

function sceneObjects(scene: unknown): string[] {
  const objects = record(scene).objects;
  if (!Array.isArray(objects)) return [];
  return objects.flatMap((entry) => {
    const objectId = asString(record(entry).id);
    return objectId ? [objectId] : [];
  });
}

function pickFieldStateFileBase64(): Promise<{
  contentBase64: string;
  fileName: string;
} | null> {
  if (
    typeof document === "undefined" ||
    typeof FileReader === "undefined"
  ) {
    return Promise.resolve(null);
  }

  return new Promise((resolve, reject) => {
    const input = document.createElement("input");
    input.accept = ".ovf,.omf,.h5,.hdf5,.zarr.zip,.field-state.json,application/json";
    input.type = "file";
    input.onchange = () => {
      const file = input.files?.[0] ?? null;
      if (!file) {
        resolve(null);
        return;
      }

      const reader = new FileReader();
      reader.onerror = () =>
        reject(reader.error ?? new Error("Failed to read field-state file."));
      reader.onload = () => {
        const value = typeof reader.result === "string" ? reader.result : "";
        resolve({
          contentBase64: value.includes(",") ? value.split(",").pop() ?? "" : value,
          fileName: file.name,
        });
      };
      reader.readAsDataURL(file);
    };
    input.click();
  });
}

function resolveImportStateInput(input: unknown): ImportStateInput | null {
  if (!input || typeof input !== "object" || Array.isArray(input)) return null;
  const candidate = input as ImportStateInput;
  const fmsBase64 = candidate.fmsBase64 ?? candidate.fms_base64;
  const serverPath = candidate.serverPath ?? candidate.server_path ?? candidate.path;
  const stagedImportToken =
    candidate.stagedImportToken ?? candidate.staged_import_token;
  if (
    (typeof fmsBase64 !== "string" || fmsBase64.length === 0) &&
    (typeof serverPath !== "string" || serverPath.trim().length === 0) &&
    (typeof stagedImportToken !== "string" || stagedImportToken.trim().length === 0)
  ) {
    return null;
  }

  return {
    fmsBase64: typeof fmsBase64 === "string" && fmsBase64.length > 0 ? fmsBase64 : undefined,
    serverPath:
      typeof serverPath === "string" && serverPath.trim().length > 0
        ? serverPath.trim()
        : undefined,
    stagedImportToken:
      typeof stagedImportToken === "string" && stagedImportToken.trim().length > 0
        ? stagedImportToken.trim()
        : undefined,
    restoreMode: candidate.restoreMode ?? candidate.restore_mode,
  };
}

function splitServerFileTarget(fullPath: string): {
  readonly targetDir: string;
  readonly fileName: string;
} {
  const normalized = fullPath.trim().replace(/\\/g, "/");
  const lastSlash = normalized.lastIndexOf("/");
  if (lastSlash <= 0) {
    return {
      targetDir: "/",
      fileName: normalized.replace(/^\/+/, "") || "field-state.h5",
    };
  }
  return {
    targetDir: normalized.slice(0, lastSlash),
    fileName: normalized.slice(lastSlash + 1) || "field-state.h5",
  };
}

function pickLocalFmsFile(): Promise<File | null> {
  if (typeof document === "undefined") {
    return Promise.resolve(null);
  }
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.accept = ".fms,application/octet-stream";
    input.type = "file";
    input.onchange = () => {
      resolve(input.files?.[0] ?? null);
    };
    input.click();
  });
}

function resolveSessionSaveTarget(input: unknown): string | undefined {
  const candidate = asRecord(input);
  const value = asString(candidate?.target_path) ?? asString(candidate?.targetPath);
  const trimmed = value?.trim();
  return trimmed ? trimmed : undefined;
}

function pickFmsFileBase64(): Promise<string | null> {
  if (
    typeof document === "undefined" ||
    typeof FileReader === "undefined"
  ) {
    return Promise.resolve(null);
  }

  return new Promise((resolve, reject) => {
    const input = document.createElement("input");
    input.accept = ".fms,application/octet-stream";
    input.type = "file";
    input.onchange = () => {
      const file = input.files?.[0] ?? null;
      if (!file) {
        resolve(null);
        return;
      }

      const reader = new FileReader();
      reader.onerror = () => reject(reader.error ?? new Error("Failed to read .fms file."));
      reader.onload = () => {
        const value = typeof reader.result === "string" ? reader.result : "";
        resolve(value.includes(",") ? value.split(",").pop() ?? "" : value);
      };
      reader.readAsDataURL(file);
    };
    input.click();
  });
}

async function submitRuntimeCommand(
  context: CommandContext,
  command: StructuredCommandRequest,
  successMessage: string,
): Promise<CommandResult> {
  if (!context.api) {
    return { message: "Control-room API is unavailable.", status: "failed" };
  }

  assertCurrentSessionScope(context);
  const refresh = await refreshRuntimeCommandPrecondition(context, command);
  const obsoleteAfterRefresh = obsoleteSessionResult(context);
  if (obsoleteAfterRefresh) return obsoleteAfterRefresh;
  if ("result" in refresh) return refresh.result;
  const refreshedCommand = refresh.command;
  if (isStudyCompute(refreshedCommand.kind)) {
    const draftReason = studyComputeDraftBlockedReason(context);
    if (draftReason) return { message: draftReason, status: "failed" };
  }
  const requestOptions = sessionRequestOptions(context);
  const clientIntentId = nonEmptyString(refreshedCommand.client_intent_id);
  const submission = clientIntentId && requestOptions?.sessionScopeKey && isStudyCompute(refreshedCommand.kind)
    ? { clientIntentId, kind: refreshedCommand.kind, sessionScopeKey: requestOptions.sessionScopeKey }
    : null;
  if (submission) context.bus?.emit("study:compute-observation", { ...submission, state: "started" });

  let response: CommandResponse;
  try {
    response = await (requestOptions
      ? context.api.commands.submit(refreshedCommand, requestOptions)
      : context.api.commands.submit(refreshedCommand));
  } catch (error) {
    const ambiguous = isAmbiguousRuntimeCommandSubmitError(error, refreshedCommand.kind);
    const apiChanged = error instanceof ControlRoomApiError && error.code === "API_INSTANCE_MISMATCH";
    const obsoleteAfterSubmit = obsoleteSessionResult(context);
    if (submission && !ambiguous && !apiChanged && !obsoleteAfterSubmit) {
      context.bus?.emit("study:compute-observation", { ...submission, state: "rejected" });
    }
    if (obsoleteAfterSubmit) return obsoleteAfterSubmit;
    if (isScriptSceneUnpatchedConflictError(error) && context.bus) {
      context.bus.emit("script:unpatched-compute-conflict", {
        command: refreshedCommand,
        errorMessage: error.message,
        sessionScopeKey: requestOptions?.sessionScopeKey ?? null,
      });
      return {
        message:
          "Compute paused: scene has unpatched script drift. Resolve in the confirmation dialog to proceed.",
        status: "cancelled",
      };
    }
    if (!ambiguous) throw error;

    const reconciliation = await reconcileRuntimeCommandSubmission(
      context,
      refreshedCommand.kind,
      clientIntentId,
    );
    if (reconciliation.kind === "obsolete") return reconciliation.result;
    const obsoleteAfterReconciliation = obsoleteSessionResult(context);
    if (obsoleteAfterReconciliation) return obsoleteAfterReconciliation;

    const reconciledCommandId = reconciliation.kind === "matched"
      ? reconciliation.commandId
      : undefined;
    const observation = reconciledCommandId
      ? "waiting"
      : reconciliation.kind === "unavailable"
        ? "disconnected"
        : "publication-unconfirmed";
    invalidateRuntimeControlResources(
      context,
      reconciledCommandId ?? clientIntentId ?? commandRevision({}, `study:${refreshedCommand.kind}`),
    );
    return {
      commandId: reconciledCommandId,
      clientIntentId: clientIntentId ?? undefined,
      clientIntentKind: clientIntentId ? refreshedCommand.kind : undefined,
      message: reconciledCommandId
        ? "Command accepted; waiting for the backend result."
        : "Submission confirmation is pending. The command was not sent again.",
      observation,
      status: "pending",
    };
  }
  if (submission && !response.accepted) {
    context.bus?.emit("study:compute-observation", { ...submission, state: "rejected" });
  }
  const obsoleteAfterSubmit = obsoleteSessionResult(context);
  if (obsoleteAfterSubmit) return obsoleteAfterSubmit;
  if (!response.accepted) {
    return {
      message: response.error ?? `${successMessage} rejected.`,
      status: "failed",
    };
  }

  invalidateRuntimeControlResources(
    context,
    commandRevision(response, `study:${refreshedCommand.kind}`),
  );

  // The POST acknowledges admission. The session command ledger owns the
  // terminal result, including failures after native worker startup.
  return {
    commandId: response.command_id,
    clientIntentId: clientIntentId ?? undefined,
    clientIntentKind: clientIntentId ? refreshedCommand.kind : undefined,
    message: successMessage,
    observation: "waiting",
    status: "pending",
  };
}

type RuntimeCommandSubmissionReconciliation =
  | { kind: "matched"; commandId: string }
  | { kind: "not-found" }
  | { kind: "ambiguous" }
  | { kind: "unavailable" }
  | { kind: "obsolete"; result: CommandResult };

async function reconcileRuntimeCommandSubmission(
  context: CommandContext,
  expectedKind: string,
  clientIntentId: string | null,
): Promise<RuntimeCommandSubmissionReconciliation> {
  const api = context.api;
  const requestOptions = sessionRequestOptions(context);
  if (!api || !requestOptions?.sessionScopeKey || !clientIntentId) {
    return { kind: "unavailable" };
  }

  let queue: CommandQueueStatusResource;
  try {
    queue = await api.commands.list(requestOptions);
  } catch {
    return { kind: "unavailable" };
  }
  const obsoleteAfterQueue = obsoleteSessionResult(context);
  if (obsoleteAfterQueue) return { kind: "obsolete", result: obsoleteAfterQueue };

  const candidates = queue.commands.filter((entry) =>
    entry.client_intent_id === clientIntentId,
  );
  if (candidates.length === 0) return { kind: "not-found" };
  if (candidates.length !== 1 || candidates[0].kind !== expectedKind) {
    return { kind: "ambiguous" };
  }

  const candidate = candidates[0];
  if (
    !candidate.command_id ||
    queue.commands.filter((entry) => entry.command_id === candidate.command_id).length !== 1
  ) {
    return { kind: "ambiguous" };
  }

  let detail: CommandDetailResource;
  try {
    detail = await api.commands.detail(candidate.command_id, requestOptions);
  } catch {
    return { kind: "unavailable" };
  }
  const obsoleteAfterDetail = obsoleteSessionResult(context);
  if (obsoleteAfterDetail) return { kind: "obsolete", result: obsoleteAfterDetail };

  if (
    detail.command_id !== candidate.command_id ||
    detail.client_intent_id !== clientIntentId ||
    detail.kind !== expectedKind
  ) {
    return { kind: "ambiguous" };
  }
  return { commandId: detail.command_id, kind: "matched" };
}

function isAmbiguousRuntimeCommandSubmitError(error: unknown, kind: string): boolean {
  if (error instanceof Error && error.name === "AbortError") return isStudyCompute(kind);
  if (!(error instanceof ControlRoomApiError)) return false;
  if (error.code === "API_UNAVAILABLE" || error.status === 0) return true;
  // The browser's timer can expire while the server is preparing a durable Compute.
  if (error.status === 408 && error.code === "REQUEST_TIMEOUT") return isStudyCompute(kind);
  // Compute can be durable even when the API fails to publish its response.
  // Preserve explicit pre-admission errors so the user can resolve them.
  return isStudyCompute(kind) && error.status >= 500 && error.status < 600 &&
    error.code !== "accepted_preparation_pending" &&
    error.code !== "accepted_execution_store_unavailable" &&
    error.code !== "accepted_held_supersession_pending";
}

function nonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

async function refreshRuntimeCommandPrecondition(
  context: CommandContext,
  command: StructuredCommandRequest,
): Promise<{ command: StructuredCommandRequest } | { result: CommandResult }> {
  const original = (command as RuntimeCommandWithPrecondition).precondition;
  if (!original || !context.api) return { command };

  const api = context.api as RuntimePreconditionRefreshApi;
  const requestOptions = sessionRequestOptions(context);
  const pinsComputeInput = isStudyCompute(command.kind);
  const readsStatus = pinsComputeInput ||
    original.command_revision !== undefined ||
    original.region_topology_revision !== undefined ||
    original.region_membership_revision !== undefined ||
    original.region_coefficients_revision !== undefined ||
    original.region_initial_state_revision !== undefined;
  const [solverResult, stageResult, sessionStatusResult] =
    await Promise.allSettled([
      api.simulation?.solver?.status?.(requestOptions),
      api.simulation?.stages?.execution?.(requestOptions),
      readsStatus ? api.sessions?.current?.status?.(requestOptions) : undefined,
    ]);
  const status = sessionStatusResult.status === "fulfilled" ? sessionStatusResult.value : undefined;
  if (pinsComputeInput && context.sourceDetail === "build-and-study") {
    const builtDomain = resourceData<LiveStatusResource>(context, SESSION_STATUS_RESOURCE_KEY)
      ?.resources.domain_generation_id;
    if (!builtDomain || !status || status.resources.domain_generation_id !== builtDomain) {
      return { result: {
        message: "The built domain could not be confirmed immediately before Compute.",
        status: "failed",
      } };
    }
  }
  // A fresh status can reject the requested model, but only availability can be refreshed.
  if (pinsComputeInput && status) {
    const changed = changedStudyComputeInput(original, status);
    if (changed) {
      return { result: {
        message: `The ${changed} changed after you requested Compute. Review the current model and run again.`,
        status: "failed",
      } };
    }
  }

  const precondition: RuntimeCommandPrecondition = { ...original };

  if (solverResult.status === "fulfilled") {
    const state = solverResult.value?.runtime_state;
    if (typeof state === "string" && state.length > 0) {
      precondition.runtime_state = state;
    }
  }
  if (
    original.stage_execution_revision !== undefined &&
    stageResult.status === "fulfilled"
  ) {
    const revision = stageResult.value?.revision;
    if (typeof revision === "number" && Number.isFinite(revision)) {
      precondition.stage_execution_revision = revision;
    }
  }
  const commandRevision = commandAdmissionRevision(status);
  if (commandRevision !== undefined) {
    precondition.command_revision = commandRevision;
  }
  if (!pinsComputeInput && status) {
    const resources = status.resources;
    if (typeof resources.region_topology_revision === "number") {
      precondition.region_topology_revision =
        resources.region_topology_revision;
    }
    if (typeof resources.region_membership_revision === "number") {
      precondition.region_membership_revision =
        resources.region_membership_revision;
    }
    if (typeof resources.region_coefficients_revision === "number") {
      precondition.region_coefficients_revision =
        resources.region_coefficients_revision;
    }
    if (typeof resources.region_initial_state_revision === "number") {
      precondition.region_initial_state_revision =
        resources.region_initial_state_revision;
    }
  }

  return { command: { ...command, precondition } };
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function studyStages(scene: unknown): JsonObject[] {
  const stages = record(record(scene).study).stages;
  return Array.isArray(stages)
    ? stages.filter((stage): stage is JsonObject =>
        Boolean(stage && typeof stage === "object" && !Array.isArray(stage)),
      )
    : [];
}

function stageKind(stage: JsonObject): string {
  const kind = stage.kind ?? stage.entrypoint_kind ?? "stage";
  return typeof kind === "string" && kind.trim() ? kind : "stage";
}

function stageIdForKind(kind: string, index: number): string {
  return `${kind.replace(/_/g, "-")}-${index + 1}`;
}

function stageWithDefaultId(stage: JsonObject, index: number): JsonObject {
  if (typeof stage.stage_id === "string" && stage.stage_id.trim()) {
    return stage;
  }
  return {
    ...stage,
    stage_id: stageIdForKind(stageKind(stage), index),
  };
}

function stageSelectionKind(kind: string):
  | "study.stage.action"
  | "study.stage.add_field_drive"
  | "study.stage.autosave"
  | "study.stage.eigenmodes"
  | "study.stage.frequency_response"
  | "study.stage.fft_response"
  | "study.stage.hysteresis"
  | "study.stage.relax"
  | "study.stage.run"
  | "study.stage.table_autosave"
  | "study.stage.save_state" {
  if (kind === "eigenmodes") return "study.stage.eigenmodes";
  if (kind === "add_field_drive") return "study.stage.add_field_drive";
  if (kind === "table_autosave") return "study.stage.table_autosave";
  if (kind === "autosave") return "study.stage.autosave";
  if (kind === "fft_response") return "study.stage.fft_response";
  if (kind === "frequency_response") return "study.stage.frequency_response";
  if (kind === "hysteresis") return "study.stage.hysteresis";
  if (kind === "relax") return "study.stage.relax";
  if (kind === "run") return "study.stage.run";
  if (kind === "save_state") return "study.stage.save_state";
  return "study.stage.action";
}

function selectAuthoredStage(context: CommandContext, stage: JsonObject, index: number): void {
  const kind = stageKind(stage);
  const stageId = typeof stage.stage_id === "string" && stage.stage_id.trim()
    ? stage.stage_id
    : stageIdForKind(kind, index);
  const nodeId = `model:study:stages:stage:${stageId}`;
  context.layout?.setActiveTab("study");
  context.layout?.setPanelVisible("right", true);
  context.selection?.set(
    {
      kind: stageSelectionKind(kind),
      label: `${kind.replace(/_/g, " ")} stage`,
      nodeId,
      objectId: null,
      ref: {
        kind: stageSelectionKind(kind),
        nodeId,
        stageId,
        stageIndex: index,
        type: "study-stage",
      },
    },
    "ribbon",
  );
}

function selectedStageIndex(context: CommandContext): number | null {
  const selection = context.selection?.get();
  const index = selection?.ref?.type === "study-stage"
    ? selection.ref.stageIndex
    : null;
  return typeof index === "number" && Number.isInteger(index) && index >= 0
    ? index
    : null;
}

function selectedStageId(context: CommandContext): string | null {
  const selection = context.selection?.get();
  const stageId = selection?.ref?.type === "study-stage"
    ? selection.ref.stageId
    : null;
  return typeof stageId === "string" && stageId.trim() ? stageId : null;
}

function hasStageCommandInput(input: unknown): input is { stageId: unknown } {
  return Boolean(input && typeof input === "object" && "stageId" in input);
}

function commandInputStageId(input: unknown): string | null {
  if (!hasStageCommandInput(input)) {
    return null;
  }
  const stageId = input.stageId;
  return typeof stageId === "string" && stageId.trim() ? stageId : null;
}

function sceneRevision(value: unknown): string | number {
  const revision = record(value).scene_revision ?? record(record(value).committed_scene).revision;
  return typeof revision === "number" || typeof revision === "string"
    ? revision
    : Date.now();
}

function sceneBaseRevision(value: unknown): number | null {
  const payload = record(value);
  const candidate =
    payload.scene_revision ??
    payload.revision ??
    record(payload.scene).revision;
  if (typeof candidate === "number") {
    return Number.isFinite(candidate) ? candidate : null;
  }
  if (typeof candidate !== "string" || !candidate.trim()) return null;
  const parsed = Number(candidate);
  return Number.isFinite(parsed) ? parsed : null;
}

function invalidateStudyAuthoringResources(
  context: CommandContext,
  revision: string | number,
): void {
  context.resources?.invalidate(MODEL_SCENE_PATH, revision);
  context.resources?.invalidate(MODEL_READINESS_PATH, revision);
  context.resources?.invalidate(MODEL_STUDY_PATH, revision);
  context.resources?.invalidate(SESSION_STATUS_RESOURCE_KEY, revision);
  context.resources?.invalidate(SIMULATION_STAGES_EXECUTION_PATH, revision);
}

function flatStageEditingReason(scene: unknown): string | null {
  const study = scene && typeof scene === "object" ? (scene as { study?: { study_pipeline?: unknown } }).study : undefined;
  const source = readStudyStageSource(study);
  return source.kind === "flat" ? null : source.error
    ?? "This scene uses a canonical pipeline. Flat-stage insertion/removal is unavailable; no dormant stages will be written.";
}

function defaultRelaxStageForScene(
  scene: unknown,
  context: CommandContext,
): JsonObject {
  const sceneStudy =
    scene && typeof scene === "object"
      ? (
          scene as {
            study?: {
              requested_backend?: unknown;
              requested_device?: unknown;
              requested_precision?: unknown;
            };
          }
        ).study
      : undefined;
  const activeLane = resourceData<LiveStatusResource>(
    context,
    SESSION_STATUS_RESOURCE_KEY,
  )?.capabilities.active_lane;
  const backend = String(
    typeof sceneStudy?.requested_backend === "string" &&
      sceneStudy.requested_backend.trim()
      ? sceneStudy.requested_backend
      : (activeLane?.resolved?.backend ?? activeLane?.requested?.backend ?? ""),
  )
    .trim()
    .toLowerCase();
  const device = String(
    typeof sceneStudy?.requested_device === "string" &&
      sceneStudy.requested_device.trim()
      ? sceneStudy.requested_device
      : (activeLane?.resolved?.device ?? activeLane?.requested?.device ?? ""),
  )
    .trim()
    .toLowerCase();
  const precision =
    String(
      typeof sceneStudy?.requested_precision === "string" &&
        sceneStudy.requested_precision.trim()
        ? sceneStudy.requested_precision
        : (activeLane?.resolved?.precision ??
            activeLane?.requested?.precision ??
            "double"),
    )
      .trim()
      .toLowerCase() || "double";
  const hasExecutionConstraint = Boolean(
    backend || device || precision !== "double",
  );
  const canUseAdaptive =
    !hasExecutionConstraint ||
    (precision === "double" && (backend === "fem" || device === "cpu"));
  if (canUseAdaptive) {
    return {
      ...DEFAULT_RELAX_STAGE,
      adaptive_timestep: {
        atol: 1e-5,
        dt_initial: 5e-14,
        dt_max: 1e-11,
        dt_min: 1e-16,
        rtol: 0,
        tolerance_mode: "max_error",
      },
      integrator: "rk23",
    };
  }
  return {
    ...DEFAULT_RELAX_STAGE,
    fixed_timestep: "5e-14",
    integrator: "rk23",
  };
}

function addStageCommand(
  id: string,
  title: string,
  stage: JsonObject | ((scene: unknown, context: CommandContext) => JsonObject),
  successMessage: string,
  capabilityDisabledReason?: (context: CommandContext) => string | null,
): CommandContribution {
  return {
    id,
    title,
    category: "Study",
    group: "study-authoring",
    scope: "workspace",
    isEnabled: (context) =>
      isApiAvailable(context) &&
      flatStageEditingReason(resourceData<SceneResource>(context, MODEL_SCENE_PATH)) === null &&
      (capabilityDisabledReason?.(context) ?? null) === null,
    disabledReason: (context) =>
      disabledWithoutApi(context) ?? flatStageEditingReason(resourceData<SceneResource>(context, MODEL_SCENE_PATH)) ?? capabilityDisabledReason?.(context) ?? null,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const obsoleteBeforeWrite = obsoleteSessionResult(context);
      if (obsoleteBeforeWrite) return obsoleteBeforeWrite;

      return runAuthoringMutationWithHistory<CommandResult>(
        context,
        title,
        async (preparation) => {
          const scene =
            preparation.before ??
            await context.api!.model.scene(sessionRequestOptions(context));
          const obsoleteAfterScene = obsoleteSessionResult(context);
          if (obsoleteAfterScene) return obsoleteAfterScene;
          const baseRevision = preparation.baseRevision ?? sceneBaseRevision(scene);
          if (baseRevision === null) {
            return {
              message: "Scene revision is unavailable; refresh the scene and retry.",
              status: "failed",
            };
          }
          const currentStages = studyStages(scene);
          const editingReason = flatStageEditingReason(scene);
          if (editingReason) return { message: editingReason, status: "failed" };
          const resolvedStage = typeof stage === "function" ? stage(scene, context) : stage;
          const addedStage = stageWithDefaultId(resolvedStage, currentStages.length);
          const nextStages = [...currentStages, addedStage];
          const response = await context.api!.model.commitTransaction(
            {
              kind: "merge_patch",
              base_revision: baseRevision,
              merge_patch: {
                study: {
                  stages: nextStages,
                },
              },
            },
            sessionRequestOptions(context),
          );
          const obsoleteAfterWrite = obsoleteSessionResult(context);
          if (obsoleteAfterWrite) return obsoleteAfterWrite;
          const revision = sceneRevision(response);
          invalidateStudyAuthoringResources(context, revision);
          selectAuthoredStage(context, addedStage, currentStages.length);

          return { message: successMessage, status: "completed" };
        },
        undefined,
        { captureWorkspaceStateAfter: true },
      );
    },
  };
}

function stageOperationDisabledReason(
  operationId: ActiveLaneOperationId,
): (context: CommandContext) => string | null {
  return (context) => {
    const status = resourceData<LiveStatusResource>(
      context,
      SESSION_STATUS_RESOURCE_KEY,
    );
    const operation = resolveActiveLaneOperation(
      status?.capabilities.active_lane ?? null,
      operationId,
    );
    return operation.enabled ? null : operation.reason;
  };
}

function continueHysteresisToNextStageCommand(): CommandContribution {
  return {
    id: "hysteresis.continue-to-next-stage",
    title: "Continue to Next Stage",
    category: "Study",
    group: "hysteresis",
    scope: "runtime",
    isEnabled: isApiAvailable,
    disabledReason: disabledWithoutApi,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const stageId = commandInputStageId(context.input) ?? selectedStageId(context);
      if (!stageId) {
        return {
          message: "Select a hysteresis stage before continuing.",
          status: "failed",
        };
      }
      const obsoleteBeforeWrite = obsoleteSessionResult(context);
      if (obsoleteBeforeWrite) return obsoleteBeforeWrite;

      return runAuthoringMutationWithHistory<CommandResult>(
        context,
        `Continue after hysteresis stage ${stageId}`,
        async (preparation) => {
          const scene =
            preparation.before ??
            await context.api!.model.scene(sessionRequestOptions(context));
          const obsoleteAfterScene = obsoleteSessionResult(context);
          if (obsoleteAfterScene) return obsoleteAfterScene;
          const baseRevision = preparation.baseRevision ?? sceneBaseRevision(scene);
          if (baseRevision === null) {
            return {
              message: "Scene revision is unavailable; refresh the scene and retry.",
              status: "failed",
            };
          }
          const currentStages = studyStages(scene);
          const sourceIndex = currentStages.findIndex(
            (stage) => stage.stage_id === stageId,
          );
          if (sourceIndex < 0) {
            return {
              message: `Hysteresis stage ${stageId} is no longer present.`,
              status: "failed",
            };
          }
          if (stageKind(currentStages[sourceIndex]) !== "hysteresis") {
            return {
              message: "Selected stage is not a hysteresis stage.",
              status: "failed",
            };
          }

          const addedStage = stageWithDefaultId(DEFAULT_RUN_STAGE, currentStages.length);
          const nextStages = [...currentStages, addedStage];
          const response = await context.api!.model.commitTransaction(
            {
              kind: "merge_patch",
              base_revision: baseRevision,
              merge_patch: {
                study: {
                  stages: nextStages,
                },
              },
            },
            sessionRequestOptions(context),
          );
          const obsoleteAfterWrite = obsoleteSessionResult(context);
          if (obsoleteAfterWrite) return obsoleteAfterWrite;
          const revision = sceneRevision(response);
          invalidateStudyAuthoringResources(context, revision);
          selectAuthoredStage(context, addedStage, currentStages.length);

          return {
            message: `Continuation run stage added after ${stageId}.`,
            status: "completed",
          };
        },
        undefined,
        { captureWorkspaceStateAfter: true },
      );
    },
  };
}

function selectAuthoredSweepLoop(
  context: CommandContext,
  sweepId: string,
  label: string,
  index: number,
): void {
  const nodeId = `model:study:stages:sweep:${sweepId}`;
  context.layout?.setActiveTab("study");
  context.layout?.setPanelVisible("right", true);
  context.selection?.set(
    {
      kind: "study.stage.sweep_loop",
      label,
      nodeId,
      objectId: null,
      ref: {
        kind: "study.stage.sweep_loop",
        nodeId,
        stageId: sweepId,
        stageIndex: index,
        type: "study-stage",
      },
    },
    "ribbon",
  );
}

function sweepLoopAuthoringDisabledReason(scene: unknown): string | null {
  const study =
    scene && typeof scene === "object"
      ? (scene as { study?: { study_pipeline?: unknown } }).study
      : undefined;
  const source = readStudyStageSource(study);
  return source.kind === "invalid"
    ? (source.error ?? "The Study pipeline is invalid.")
    : null;
}

function addSweepLoopStageCommand(preset: "sweep" | "fmr" = "sweep"): CommandContribution {
  return {
    id: preset === "fmr" ? "study.add-fmr-field-sweep" : "study.add-sweep-loop-stage",
    title: preset === "fmr" ? "Add FEM P1 FMR field sweep" : "Add Sweep Loop",
    category: "Study",
    group: "study-authoring",
    scope: "workspace",
    isEnabled: (context) =>
      isApiAvailable(context) &&
      sweepLoopAuthoringDisabledReason(
        resourceData<SceneResource>(context, MODEL_SCENE_PATH),
      ) === null,
    disabledReason: (context) =>
      disabledWithoutApi(context) ??
      sweepLoopAuthoringDisabledReason(
        resourceData<SceneResource>(context, MODEL_SCENE_PATH),
      ),
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const obsoleteBeforeWrite = obsoleteSessionResult(context);
      if (obsoleteBeforeWrite) return obsoleteBeforeWrite;

      return runAuthoringMutationWithHistory<CommandResult>(
        context,
        "Add Sweep Loop",
        async (preparation) => {
          const scene =
            preparation.before ??
            await context.api!.model.scene(sessionRequestOptions(context));
          const obsoleteAfterScene = obsoleteSessionResult(context);
          if (obsoleteAfterScene) return obsoleteAfterScene;
          const baseRevision = preparation.baseRevision ?? sceneBaseRevision(scene);
          if (baseRevision === null) {
            return {
              message: "Scene revision is unavailable; refresh the scene and retry.",
              status: "failed",
            };
          }
          const invalidReason = sweepLoopAuthoringDisabledReason(scene);
          if (invalidReason) return { message: invalidReason, status: "failed" };

          const { request, sweepId, sweepLabel, sweepIndex } =
            buildAddStudyPipelineSweepMergePatch(baseRevision, scene, preset);
          const response = await context.api!.model.commitTransaction(
            request,
            sessionRequestOptions(context),
          );
          const obsoleteAfterWrite = obsoleteSessionResult(context);
          if (obsoleteAfterWrite) return obsoleteAfterWrite;
          const revision = sceneRevision(response);
          invalidateStudyAuthoringResources(context, revision);
          selectAuthoredSweepLoop(context, sweepId, sweepLabel, sweepIndex);
          return { message: preset === "fmr" ? "FEM P1 FMR field sweep added." : "Sweep loop added (study_pipeline.v3).", status: "completed" };
        },
        undefined,
        { captureWorkspaceStateAfter: true },
      );
    },
  };
}

function selectedPipelineSweepId(context: CommandContext, scene: unknown): string | null {
  const study =
    scene && typeof scene === "object"
      ? (scene as { study?: { study_pipeline?: unknown } }).study
      : undefined;
  const source = readStudyStageSource(study);
  if (source.kind !== "pipeline") return null;
  if (hasStageCommandInput(context.input)) {
    const clickedId = commandInputStageId(context.input);
    if (clickedId && findSweepNodeInTree(source.treeNodes, clickedId)) {
      return clickedId;
    }
    return null;
  }
  const selection = context.selection?.get();
  if (
    selection?.kind === "study.stage.sweep_loop" &&
    selection.ref?.type === "study-stage" &&
    selection.ref.stageId &&
    findSweepNodeInTree(source.treeNodes, selection.ref.stageId)
  ) {
    return selection.ref.stageId;
  }
  return null;
}

function stageRemovalDisabledReason(context: CommandContext): string | null {
  if (!context.api) return "Control Room API is not available.";
  const scene = resourceData<SceneResource>(context, MODEL_SCENE_PATH);
  if (selectedPipelineSweepId(context, scene) !== null) {
    return null;
  }
  const editingReason = flatStageEditingReason(scene);
  if (editingReason) return editingReason;
  if (!hasStageCommandInput(context.input)) {
    return selectedStageIndex(context) === null ? "Select a study stage to remove it." : null;
  }
  const stageId = commandInputStageId(context.input);
  if (!stageId) return "The clicked stage has no stable authored ID.";
  if (!scene) return "The committed Study is unavailable.";
  return studyStages(scene).filter((stage) => stage.stage_id === stageId).length === 1
    ? null
    : "The clicked stage is missing or ambiguous in the committed Study.";
}

function removeSelectedStageCommand(): CommandContribution {
  return {
    id: "study.remove-selected-stage",
    title: "Remove Selected Stage",
    category: "Study",
    group: "study-authoring",
    scope: "selection",
    isEnabled: (context) => stageRemovalDisabledReason(context) === null,
    disabledReason: stageRemovalDisabledReason,
    run: async (context) => {
      const disabled = stageRemovalDisabledReason(context);
      if (disabled) return { message: disabled, status: "failed" };
      const hasClickedTarget = hasStageCommandInput(context.input);
      const index = hasClickedTarget ? null : selectedStageIndex(context);
      const selectedId = hasClickedTarget ? commandInputStageId(context.input) : selectedStageId(context);
      const obsoleteBeforeWrite = obsoleteSessionResult(context);
      if (obsoleteBeforeWrite) return obsoleteBeforeWrite;
      let selectionClearedByMutation = false;

      return runAuthoringMutationWithHistory<CommandResult>(
        context,
        `Remove study stage ${selectedId ?? (index ?? 0) + 1}`,
        async (preparation) => {
          const scene =
            preparation.before ??
            await context.api!.model.scene(sessionRequestOptions(context));
          const obsoleteAfterScene = obsoleteSessionResult(context);
          if (obsoleteAfterScene) return obsoleteAfterScene;
          const baseRevision = preparation.baseRevision ?? sceneBaseRevision(scene);
          if (baseRevision === null) {
            return {
              message: "Scene revision is unavailable; refresh the scene and retry.",
              status: "failed",
            };
          }
          const pipelineSweepId = selectedPipelineSweepId(context, scene);
          if (pipelineSweepId && hasStudyPipelineNode(scene, pipelineSweepId)) {
            const request = buildRemoveStudyPipelineNodeMergePatch(
              pipelineSweepId,
              baseRevision,
              scene,
            );
            const response = await context.api!.model.commitTransaction(
              request,
              sessionRequestOptions(context),
            );
            const obsoleteAfterWrite = obsoleteSessionResult(context);
            if (obsoleteAfterWrite) return obsoleteAfterWrite;
            if (selectedStageId(context) === pipelineSweepId) {
              context.selection?.clear("ribbon");
              selectionClearedByMutation = true;
            }
            const revision = sceneRevision(response);
            invalidateStudyAuthoringResources(context, revision);
            return { message: "Sweep loop removed.", status: "completed" };
          }
          const stages = studyStages(scene);
          const editingReason = flatStageEditingReason(scene);
          if (editingReason) return { message: editingReason, status: "failed" };
          const matchingIndexes = selectedId
            ? stages.flatMap((stage, stageIndex) => stage.stage_id === selectedId ? [stageIndex] : [])
            : [];
          const targetIndex = selectedId
            ? matchingIndexes.length === 1 ? matchingIndexes[0] : -1
            : index ?? -1;
          const removedStage = stages[targetIndex];
          if (!removedStage) {
            return { message: "Selected study stage is no longer present.", status: "failed" };
          }
          const removedId = typeof removedStage.stage_id === "string"
            ? removedStage.stage_id
            : null;
          const nextStages = stages.filter((_, stageIndex) => stageIndex !== targetIndex);
          const response = await context.api!.model.commitTransaction(
            {
              kind: "merge_patch",
              base_revision: baseRevision,
              merge_patch: {
                study: {
                  stages: nextStages,
                },
              },
            },
            sessionRequestOptions(context),
          );
          const obsoleteAfterWrite = obsoleteSessionResult(context);
          if (obsoleteAfterWrite) return obsoleteAfterWrite;
          const currentSelectionStillTargetsRemovedStage = removedId
            ? selectedStageId(context) === removedId
            : selectedStageIndex(context) === targetIndex;
          if (currentSelectionStillTargetsRemovedStage) {
            context.selection?.clear("ribbon");
            selectionClearedByMutation = true;
          }
          const revision = sceneRevision(response);
          invalidateStudyAuthoringResources(context, revision);
          return { message: "Study stage removed.", status: "completed" };
        },
        undefined,
        {
          captureWorkspaceStateAfter: () => selectionClearedByMutation,
        },
      );
    },
  };
}

type AuthoredStageExecution =
  | { reason: string }
  | {
      kind: StudyPhysicalStageCommandKind;
      stageId: string;
      sceneRevision: number;
      meshRevision: number;
      initialState: RuntimeStageInitialStateRequest;
    };

function resolveAuthoredStageExecution(context: CommandContext): AuthoredStageExecution {
  const stageId = commandInputStageId(context.input);
  if (!stageId) return { reason: "The clicked stage has no stable authored ID." };

  const scene = resourceData<SceneResource>(context, MODEL_SCENE_PATH);
  const status = resourceData<LiveStatusResource>(context, SESSION_STATUS_RESOURCE_KEY);
  const sceneRevision = sceneBaseRevision(scene);
  const meshRevision = numericRevision(status?.resources.mesh_revision);
  if (!scene || !status || sceneRevision === null || meshRevision === null) {
    return { reason: "The committed Study and its mesh revision must be available." };
  }
  if (status.resources.scene_revision !== sceneRevision) {
    return { reason: "The committed Study changed. Wait for the Explorer to refresh." };
  }

  const source = readStudyStageSource(record(scene).study);
  if (source.error) return { reason: source.error };
  const matches = source.entries.filter((entry) =>
    (entry.queueId ?? entry.payload.stage_id) === stageId,
  );
  const entry = matches.length === 1 ? matches[0] : undefined;
  if (!entry) return { reason: "The clicked stage is missing or ambiguous in the committed Study." };
  if (!entry.enabled || entry.payload.enabled === false) {
    return { reason: "Enable the authored stage before running it." };
  }

  const kind = entry.stageKind ?? entry.payload.kind;
  if (kind !== "run" && kind !== "relax") {
    return { reason: "Only authored Run and Relax stages can be executed individually." };
  }
  const reason = runtimeCommandDisabledReason(context, kind);
  if (reason) return { reason };

  const explicitChoice = record(context.input).initialState;
  const pinned = explicitChoice === undefined && context.api
    ? getStageInitialStateChoice(context.api, context.sessionScopeKey, stageId)
    : undefined;
  if (pinned && pinned.sceneRevision !== sceneRevision) {
    return { reason: "The initial state choice belongs to an older scene. Review it in the stage Inspector." };
  }
  const initialState = stageInitialStateRequest(explicitChoice === undefined ? pinned?.choice : explicitChoice, stageId, sceneRevision);
  if (!initialState) return { reason: "The stage initial state choice is invalid." };
  if (initialState.kind === "authored_initial_state" && initialState.source.kind === "prepared") {
    const current = preparedStageInitialStateChoice(
      resourceData<ModelReadinessResource>(context, MODEL_READINESS_PATH), sceneRevision,
    );
    if (!matchesPreparedStageInitialState(initialState.source, current)) {
      return { reason: "The prepared magnetization changed. Choose the current preview in the stage Inspector." };
    }
  }
  return { kind, stageId, sceneRevision, meshRevision, initialState };
}

function executeAuthoredStageCommand(): CommandContribution {
  return {
    id: "study.execute-stage",
    title: "Run This Stage",
    category: "Study",
    group: "study-runtime",
    scope: "runtime",
    isEnabled: (context) => !("reason" in resolveAuthoredStageExecution(context)),
    disabledReason: (context) => {
      const execution = resolveAuthoredStageExecution(context);
      return "reason" in execution ? execution.reason : null;
    },
    run: async (context) => {
      const execution = resolveAuthoredStageExecution(context);
      if ("reason" in execution) return { message: execution.reason, status: "failed" };
      const command = buildAuthoredStudyStageCommand(execution.kind, execution.stageId, {
        initialState: execution.initialState,
        precondition: runtimeCommandPrecondition(context, execution.kind, {
          scene_revision: execution.sceneRevision,
          mesh_revision: execution.meshRevision,
        }),
      });
      return submitRuntimeCommand(context, command, "Stage compute command accepted.");
    },
  };
}

function runtimeCommand(
  id: string,
  title: string,
  kind: SimpleStudyRuntimeCommandKind,
  successMessage: string,
): CommandContribution {
  return {
    id,
    title,
    category: "Study",
    group: "study-runtime",
    scope: "runtime",
    isEnabled: (context) => runtimeCommandDisabledReason(context, kind) === null,
    disabledReason: (context) => runtimeCommandDisabledReason(context, kind),
    isActive: (context) => isRuntimeCommandActive(context, kind),
    activeResource: (context) => activeRuntimeCommandResource(context, kind),
    run: async (context) => {
      if (isStudyCompute(kind)) {
        const draftReason = studyComputeDraftBlockedReason(context);
        if (draftReason) return { message: draftReason, status: "failed" };
      }
      const stageId = kind === "skip" && hasStageCommandInput(context.input)
        ? commandInputStageId(context.input)
        : null;
      if (kind === "skip" && hasStageCommandInput(context.input)) {
        const reason = runtimeCommandDisabledReason(context, "skip");
        if (reason) return { message: reason, status: "failed" };
      }
      const status = resourceData<LiveStatusResource>(
        context,
        SESSION_STATUS_RESOURCE_KEY,
      );
      if (id === "study.run" && kind === "solve") {
        const scene = resourceData<SceneResource>(context, MODEL_SCENE_PATH);
        const readiness = resourceData<ModelReadinessResource>(context, MODEL_READINESS_PATH);
        if (readiness?.ready_to_run === false) {
          const reason = runtimeReadinessDisabledReason(context, kind);
          if (reason) return { status: "failed", message: reason };
        }
        const routed = await routeStudyCompute(context, {
          requireMpiMesh: readiness?.ready_to_run === false,
          sessionId: status?.session?.session_id,
          revision: sceneBaseRevision(scene) ?? numericRevision(status?.resources.scene_revision),
          scene,
          loadScene: async () => {
            const committed = await context.api!.model.scene(sessionRequestOptions(context));
            return { scene: committed, revision: sceneBaseRevision(committed) };
          },
        });
        if (routed) return routed;
      }
      const command = buildRuntimeCommandFromContext(context, kind, {
        target: stageId ? { kind: "stage_id", stage_id: stageId } : undefined,
      });
      if (
        status &&
        requiresExplicitMesh(status) &&
        (kind === "solve" ||
          kind === "compute_fields" ||
          kind === "compute_energies")
      ) {
        const preparation = await materializeCurrentLivePreparation(context, {
          expectedSceneRevision: numericRevision(status?.resources.scene_revision),
          requireCurrentSharedDomainMesh:
            kind === "solve"
              ? requiresSharedDomainMeshForLivePreparation(context)
              : true,
        });
        if (preparation.kind === "rejected") return preparation.result;
      }

      return submitRuntimeCommand(context, command, successMessage);
    },
  };
}

function checkCapability(context: CommandContext, capability: string, actionName: string): string | null {
  const status = resourceData<LiveStatusResource>(context, SESSION_STATUS_RESOURCE_KEY);
  if (!status) return "Session status is unavailable.";
  const caps = status.capabilities as Record<string, unknown>;
  if (!caps?.[capability]) {
    return `Active solver backend does not support ${capability} for ${actionName}.`;
  }
  return null;
}

function fieldCalculationDisabledReason(context: CommandContext): string | null {
  return (
    checkCapability(context, "binary_fields", "field calculation") ??
    runtimeCommandDisabledReason(context, "compute_fields")
  );
}

function studyNavigationCommand(
  id: string,
  title: string,
  kind: "study.root" | "study.stages",
  label: string,
  nodeId: string,
): CommandContribution {
  return {
    id,
    title,
    category: "Study",
    group: "study-navigation",
    scope: "workspace",
    run: (context) => {
      context.selection?.set(
        {
          kind,
          label,
          nodeId,
          objectId: null,
          ref: {
            kind,
            nodeId,
            type: "study",
          },
        },
        "ribbon",
      );
      return { status: "completed" };
    },
  };
}

export const STUDY_RUNTIME_COMMANDS: CommandContribution[] = [
  addAntennaFieldSolveStudyCommand,
  studyNavigationCommand(
    "study.open-overview",
    "Open Study Overview",
    "study.root",
    "Study",
    "model:study",
  ),
  studyNavigationCommand(
    "study.open-stages",
    "Open Study Stages",
    "study.stages",
    "Stages",
    "model:study:stages",
  ),
  addStageCommand(
    "study.add-relax-stage",
    "Add Relax Stage",
    defaultRelaxStageForScene,
    "Relax stage added.",
    stageOperationDisabledReason("study.relaxation"),
  ),
  addStageCommand(
    "study.add-field-drive-stage",
    "Add Field Drive Stage",
    DEFAULT_ADD_FIELD_DRIVE_STAGE,
    "Field-drive instruction added; no conductor/current solve was requested.",
  ),
  addStageCommand(
    "study.add-table-autosave-stage",
    "Add Table Autosave Stage",
    DEFAULT_TABLE_AUTOSAVE_STAGE,
    "Table-autosave instruction added.",
  ),
  addStageCommand(
    "study.add-autosave-stage",
    "Add Autosave Stage",
    DEFAULT_AUTOSAVE_STAGE,
    "Autosave instruction added.",
  ),
  addStageCommand(
    "study.add-fft-response-stage",
    "Add FFT Response Stage",
    DEFAULT_FFT_RESPONSE_STAGE,
    "FFT-response instruction added.",
    stageOperationDisabledReason("study.fft"),
  ),
  addStageCommand(
    "study.add-run-stage",
    "Add Run Stage",
    DEFAULT_RUN_STAGE,
    "Run stage added.",
    stageOperationDisabledReason("study.time_integration"),
  ),
  addStageCommand(
    "study.add-hysteresis-stage",
    "Add Hysteresis Stage",
    DEFAULT_HYSTERESIS_STAGE,
    "Hysteresis stage added.",
  ),
  addStageCommand(
    "study.add-eigenmodes-stage",
    "Add Eigenmodes Stage",
    DEFAULT_EIGENMODES_STAGE,
    "Eigenmodes stage added.",
    stageOperationDisabledReason("study.eigenmodes"),
  ),
  addStageCommand(
    "study.add-frequency-response-stage",
    "Add Frequency Response Stage",
    DEFAULT_FREQUENCY_RESPONSE_STAGE,
    "Frequency response stage added.",
    stageOperationDisabledReason("study.frequency_response"),
  ),
  addStageCommand(
    "study.add-save-state-stage",
    "Add Save State Stage",
    DEFAULT_SAVE_STATE_STAGE,
    "Save-state stage added.",
  ),
  addSweepLoopStageCommand(),
  addSweepLoopStageCommand("fmr"),
  continueHysteresisToNextStageCommand(),
  removeSelectedStageCommand(),
  {
    id: "study.prepare-live",
    title: "Prepare Live Study",
    category: "Study",
    group: "study-runtime",
    scope: "runtime",
    isEnabled: (context) => livePreparationDisabledReason(context) === null,
    disabledReason: livePreparationDisabledReason,
    run: async (context) => {
      const outcome = await materializeCurrentLivePreparation(context, {
        requireCurrentSharedDomainMesh: requiresSharedDomainMeshForLivePreparation(
          context,
        ),
      });
      if (outcome.kind === "rejected") return outcome.result;
      if (outcome.kind === "server-prepares") {
        return {
          message: "No live preparation is published; Compute prepares the accepted run.",
          status: "failed",
        };
      }
      if (outcome.kind === "runtime-initialized") {
        return {
          message: `Live runtime is already initialized and ready for Compute (${outcome.preparationId}).`,
          status: "completed",
        };
      }
      const planFingerprint =
        outcome.kind === "materialized"
          ? outcome.resource.plan_fingerprint
          : outcome.receipt.plan_fingerprint;
      return {
        message: `Live preparation accepted (${planFingerprint.slice(0, 12)}…).`,
        status: "completed",
      };
    },
  },
  {
    id: "diagnostics.toggle-solver-profiler",
    title: "Solver Profiler",
    category: "Tools",
    group: "diagnostics",
    scope: "runtime",
    isEnabled: (context) => solverProfileDisabledReason(context) === null,
    disabledReason: solverProfileDisabledReason,
    isActive: solverProfileEnabled,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      const command = buildSolverProfileCommand(context);
      assertCurrentSessionScope(context);
      const requestOptions = sessionRequestOptions(context);
      const response = await (requestOptions
        ? context.api.commands.submit(command, requestOptions)
        : context.api.commands.submit(command));
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const enabled = command.profile.enabled === true;
      if (!response.accepted) {
        return {
          message:
            response.error ??
            `Solver profiler ${enabled ? "enable" : "disable"} command rejected.`,
          status: "failed",
        };
      }

      invalidateSolverProfileResources(
        context,
        commandRevision(response, "diagnostics:solver-profiler"),
      );

      return {
        message: enabled
          ? "Solver profiler enabled."
          : "Solver profiler disabled.",
        status: "completed",
      };
    },
  },
  executeAuthoredStageCommand(),
  runtimeCommand(
    "study.run",
    "Compute Study",
    "solve",
    "Study compute command accepted.",
  ),
  runtimeCommand(
    "study.pause",
    "Pause Study",
    "pause",
    "Pause command accepted.",
  ),
  runtimeCommand(
    "study.resume",
    "Resume Study",
    "resume",
    "Resume command accepted.",
  ),
  runtimeCommand(
    "study.stop",
    "Stop Study",
    "stop",
    "Stop command accepted.",
  ),
  runtimeCommand(
    "study.skip",
    "Skip Stage",
    "skip",
    "Skip stage command accepted.",
  ),
  runtimeCommand(
    "study.save-vtk",
    "Export VTK",
    "save_vtk",
    "VTK export command accepted.",
  ),
  {
    id: "study.discard-paused-state",
    title: "Discard Paused State",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    isEnabled: (context) => discardPausedStateDisabledReason(context) === null,
    disabledReason: discardPausedStateDisabledReason,
    isActive: (context) =>
      isRuntimeCommandActive(context, "stop", "discard_paused_state"),
    activeResource: (context) =>
      activeRuntimeCommandResource(context, "stop", "discard_paused_state"),
    run: (context) =>
      submitRuntimeCommand(
        context,
        buildRuntimeCommandFromContext(context, "stop", {
          precondition: { runtime_state: "paused" },
          reason: "discard_paused_state",
        }),
        "Paused state discard command accepted.",
      ),
  },
  {
    id: "study.save-checkpoint",
    title: "Save Checkpoint",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    isEnabled: (context) => saveCheckpointDisabledReason(context) === null,
    disabledReason: saveCheckpointDisabledReason,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      assertCurrentSessionScope(context);
      const response = await context.api.persistence.checkpoints.create({
        profile: "resume",
        reason: "user_requested",
      }, sessionRequestOptions(context));
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const revision = response.checkpoint.checkpoint_id;
      invalidateCheckpointResources(context, revision);

      return {
        message: "Checkpoint saved.",
        status: "completed",
      };
    },
  },
  {
    id: "study.restore-checkpoint",
    title: "Restore Checkpoint",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    isEnabled: (context) => restoreCheckpointDisabledReason(context) === null,
    disabledReason: restoreCheckpointDisabledReason,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      const checkpoint = resolveCheckpointForRestore(context);
      if (!checkpoint) {
        return { message: "No checkpoint is selected.", status: "failed" };
      }

      assertCurrentSessionScope(context);
      const response = await context.api.persistence.checkpoints.restore(
        checkpoint.checkpoint_id,
        { reason: "user_requested" },
        sessionRequestOptions(context),
      );
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const revision =
        response.field_revision ?? response.checkpoint.checkpoint_id;
      invalidateRestoredStateResources(context, revision);

      return {
        message: "Checkpoint restored.",
        status: "completed",
      };
    },
  },
  {
    id: "study.discard-checkpoint",
    title: "Discard Checkpoint",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    isEnabled: (context) => discardCheckpointDisabledReason(context) === null,
    disabledReason: discardCheckpointDisabledReason,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const checkpointId = resolveCheckpointIdInput(context.input);
      if (!checkpointId) {
        return { message: "No checkpoint is selected.", status: "failed" };
      }

      assertCurrentSessionScope(context);
      await context.api.persistence.checkpoints.delete(
        checkpointId,
        sessionRequestOptions(context),
      );
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      // The runtime may also have cleared the stage link that saved it.
      const revision = `${checkpointId}:discarded`;
      invalidateCheckpointResources(context, revision);
      context.resources?.invalidate(SIMULATION_STAGES_EXECUTION_PATH, revision);

      return {
        message: "Checkpoint discarded.",
        status: "completed",
      };
    },
  },
  {
    id: "study.save-field-state",
    title: "Save Field State",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    isEnabled: (context) => fieldStateSaveDisabledReason(context) === null,
    disabledReason: fieldStateSaveDisabledReason,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const target = resolveFieldStateTarget(context);
      if (!target || target.kind !== "object") {
        return {
          message: fieldStateSaveDisabledReason(context) ?? "No field-state target selected.",
          status: "failed",
        };
      }
      const input = resolveFieldStateInput(context.input);
      const fileName =
        input?.fileName ?? input?.file_name ?? `${target.id}-m.h5`;
      assertCurrentSessionScope(context);
      const response = await context.api.persistence.fieldStates.export({
        target,
        quantity_id: "m",
        format: input?.format ?? "h5",
        file_name: fileName,
      }, sessionRequestOptions(context));
      const obsoleteAfterExport = obsoleteSessionResult(context);
      if (obsoleteAfterExport) return obsoleteAfterExport;
      const artifact = await context.api.data.artifacts.bytes(
        response.artifact_ref,
        sessionRequestOptions(context),
      );
      const obsoleteAfterArtifact = obsoleteSessionResult(context);
      if (obsoleteAfterArtifact) return obsoleteAfterArtifact;
      if (artifact.status !== "ready" || !artifact.data) {
        return {
          message: "Field state was exported but the artifact download failed.",
          status: "failed",
        };
      }
      const targetServerPath =
        input?.targetPath?.trim() || input?.target_path?.trim() || null;
      if (targetServerPath && context.api.fs?.upload) {
        const { targetDir, fileName: targetName } =
          splitServerFileTarget(targetServerPath);
        const bytesCopy = new Uint8Array(artifact.data);
        const file = new File([bytesCopy], targetName, {
          type: "application/octet-stream",
        });
        await context.api.fs.upload(file, {
          targetDir,
          conflictPolicy: "overwrite",
        }).promise;
        context.resources?.invalidate(
          PERSISTENCE_FIELD_STATE_EXPORTS_PATH,
          response.artifact_ref,
        );
        return {
          message: `Field state saved to ${targetServerPath}.`,
          status: "completed",
        };
      }
      maybeDownloadBinaryExport(
        artifactFileName(response.artifact_ref),
        artifact.data,
      );
      context.resources?.invalidate(
        PERSISTENCE_FIELD_STATE_EXPORTS_PATH,
        response.artifact_ref,
      );

      return {
        message: `Field state saved as ${response.artifact_ref}.`,
        status: "completed",
      };
    },
  },
  {
    id: "study.load-field-state",
    title: "Load Field State",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    isEnabled: (context) => fieldStateLoadDisabledReason(context) === null,
    disabledReason: fieldStateLoadDisabledReason,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const target = resolveFieldStateTarget(context);
      if (!target) {
        return {
          message: fieldStateLoadDisabledReason(context) ?? "No field-state target selected.",
          status: "failed",
        };
      }
      const quantityId = fieldStateQuantityId(target);
      const mode = fieldStateImportMode(target);
      const input = resolveFieldStateInput(context.input);
      let artifactRef = input?.artifactRef ?? input?.artifact_ref;
      if (!artifactRef) {
        let serverPath =
          input?.serverPath?.trim() ||
          input?.server_path?.trim() ||
          input?.path?.trim() ||
          null;
        const relativePath =
          input?.relativePath?.trim() || input?.relative_path?.trim() || null;
        if (!serverPath && relativePath && context.api.sessionFiles?.list) {
          const listing = await context.api.sessionFiles.list(
            undefined,
            sessionRequestOptions(context),
          );
          const base = listing.session_dir?.replace(/\/+$/, "") ?? "";
          serverPath = base
            ? `${base}/${relativePath.replace(/^\/+/, "")}`
            : relativePath;
        }
        if (
          !serverPath &&
          !input?.contentBase64 &&
          !input?.content_base64 &&
          context.hasServerFileBrowserHost?.() &&
          context.requestServerFileBrowser &&
          !(
            context.runtimeContext &&
            canUseLocalDesktopFs(context.runtimeContext.getSnapshot())
          )
        ) {
          const picked = await context.requestServerFileBrowser({
            mode: "open-file",
            title: "Select field-state file",
            confirmLabel: "Load Field State",
            extensions: [
              ".ovf",
              ".omf",
              ".h5",
              ".hdf5",
              ".zarr.zip",
              ".field-state.json",
              ".npz",
            ],
            allowUpload: true,
          });
          if (!picked?.path) {
            return {
              message: "No field-state file selected.",
              status: "cancelled",
            };
          }
          serverPath = picked.path;
        }

        let uploaded: { contentBase64: string; fileName: string } | null = null;
        if (input?.contentBase64 || input?.content_base64) {
          uploaded = {
            contentBase64: input.contentBase64 ?? input.content_base64 ?? "",
            fileName:
              input.fileName ??
              input.file_name ??
              `${target.id}-m.field-state.json`,
          };
        } else if (serverPath && context.api.fs?.fetchBlob) {
          assertCurrentSessionScope(context);
          const downloaded = await context.api.fs.fetchBlob(
            serverPath,
            sessionRequestOptions(context),
          );
          const obsoleteAfterDownload = obsoleteSessionResult(context);
          if (obsoleteAfterDownload) return obsoleteAfterDownload;
          const bytes = new Uint8Array(await downloaded.blob.arrayBuffer());
          uploaded = {
            contentBase64: bytesToBase64(bytes),
            fileName:
              downloaded.fileName ||
              serverPath.split(/[\\/]/).at(-1) ||
              `${target.id}-m.field-state.json`,
          };
        } else {
          uploaded = await pickFieldStateFileBase64();
        }
        if (!uploaded) {
          return {
            message: "No field-state file selected.",
            status: "cancelled",
          };
        }
        assertCurrentSessionScope(context);
        const asset = await context.api.persistence.assets.import({
          content_base64: uploaded.contentBase64,
          file_name: uploaded.fileName,
          target_realization: "field_state",
        }, sessionRequestOptions(context));
        const obsoleteAfterAsset = obsoleteSessionResult(context);
        if (obsoleteAfterAsset) return obsoleteAfterAsset;
        artifactRef = asset.artifact_ref;
      }
      if (!artifactRef) {
        return {
          message: "No field-state artifact selected.",
          status: "cancelled",
        };
      }

      assertCurrentSessionScope(context);
      const inspection = await context.api.persistence.fieldStates.inspectImport({
        artifact_ref: artifactRef,
        target,
        quantity_id: quantityId,
      }, sessionRequestOptions(context));
      const obsoleteAfterInspection = obsoleteSessionResult(context);
      if (obsoleteAfterInspection) return obsoleteAfterInspection;
      if (inspection.compatibility !== "compatible") {
        return {
          message:
            inspection.warnings[0] ??
            "Selected field-state artifact is not compatible with the current target.",
          status: "failed",
        };
      }
      const response = await context.api.persistence.fieldStates.import({
        artifact_ref: artifactRef,
        target,
        quantity_id: quantityId,
        mode,
      }, sessionRequestOptions(context));
      const obsoleteAfterImport = obsoleteSessionResult(context);
      if (obsoleteAfterImport) return obsoleteAfterImport;
      invalidateRestoredStateResources(context, response.field_revision);
      context.resources?.invalidate(
        PERSISTENCE_FIELD_STATE_IMPORT_INSPECTIONS_PATH,
        response.field_revision,
      );
      context.resources?.invalidate(
        PERSISTENCE_FIELD_STATE_IMPORTS_PATH,
        response.field_revision,
      );

      return {
        message: `Field state loaded from ${artifactRef}.`,
        status: "completed",
      };
    },
  },
  {
    id: "study.save-state",
    title: "Save State",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    isEnabled: (context) => exportStateDisabledReason(context) === null,
    disabledReason: exportStateDisabledReason,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      assertCurrentSessionScope(context);
      const targetPath = resolveSessionSaveTarget(context.input);
      const response = await context.api.persistence.exports.create({
        profile: "resume",
        ...(targetPath ? { target_path: targetPath } : {}),
        save_to_source: true,
        ui_state: { ...exportControlRoomUiState(context), ...exportReport(context.api.getActiveSessionId?.() ?? null, true) },
      }, sessionRequestOptions(context));
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      context.resources?.invalidate(PERSISTENCE_EXPORTS_PATH, response.session_id);

      if (!response.saved_path) {
        return {
          message: "State was not saved to the source directory.",
          status: "failed",
        };
      }

      return {
        message: response.filename
          ? `State saved as ${response.filename}.`
          : "State saved.",
        status: "completed",
      };
    },
  },
  ...(["resume", "compact"] as const).map((profile): CommandContribution => ({
    id: profile === "resume" ? "study.export-state" : "study.export-without-results",
    title: profile === "resume" ? "Save Workspace" : "Save without results",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    isEnabled: (context) => exportStateDisabledReason(context) === null,
    disabledReason: exportStateDisabledReason,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      assertCurrentSessionScope(context);
      const ui = { ...exportControlRoomUiState(context), ...exportReport(context.api.getActiveSessionId?.() ?? null, profile !== "compact") };
      if (profile === "compact") {
        // Session imports are read-only. Save an editable project without run history instead.
        const projects = context.api.persistence.projects;
        const scene = sceneDocumentPayload(await context.api.model.scene(sessionRequestOptions(context)));
        assertCurrentSessionScope(context);
        scene.editor = { ...(scene.editor as JsonObject), workspace_ui: ui };
        const name = context.projectDocument?.getSnapshot().resource?.name ?? "Fullmag";
        const fresh = await projects.create({ name });
        if (!fresh.archive_base64) throw new Error("Missing project archive.");
        const copy = await projects.authoringUpdate({
          archive_base64: fresh.archive_base64,
          display_name: name + ".fms",
          expected_project_id: fresh.project_id,
          expected_revision: fresh.revision,
          scene_document: scene,
        });
        const obsolete = obsoleteSessionResult(context);
        if (obsolete) return obsolete;
        if (!copy.archive_base64) throw new Error("Missing model archive.");
        maybeDownloadFmsExport(name + "-model.fms", copy.archive_base64);
        return { status: "completed", message: "Project exported without results." };
      }
      const targetPath = resolveSessionSaveTarget(context.input);
      if (targetPath) {
        const saved = await context.api.persistence.exports.create({
          profile,
          target_path: targetPath,
          save_to_source: true,
          ui_state: ui,
        }, sessionRequestOptions(context));
        const obsolete = obsoleteSessionResult(context);
        if (obsolete) return obsolete;
        context.resources?.invalidate(PERSISTENCE_EXPORTS_PATH, saved.session_id);
        return {
          message: saved.saved_path
            ? `State exported to ${saved.saved_path}.`
            : "State exported to server.",
          status: "completed",
        };
      }
      const response = await context.api.persistence.exports.create({
        profile,
        ui_state: ui,
      }, sessionRequestOptions(context));
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      context.resources?.invalidate(PERSISTENCE_EXPORTS_PATH, response.session_id);
      maybeDownloadFmsExport(
        `${response.session_id}-${response.profile}.fms`,
        response.fms_base64,
      );

      return {
        message: "State export created.",
        status: "completed",
      };
    },
  })),
  {
    id: "study.import-state",
    title: "Restore Runtime State",
    category: "Study",
    group: "study-recovery",
    scope: "runtime",
    shortcut: "Ctrl+Shift+O",
    isEnabled: isApiAvailable,
    disabledReason: disabledWithoutApi,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      const originLocalView = getLocalViewState();
      const originRemoteSnapshot = remoteBackends.getSnapshot();
      const originRemoteId = originRemoteSnapshot.activeRemoteId;
      const originActivationGeneration = originRemoteSnapshot.activationGeneration;
      const originRemoteSessionId =
        originRemoteId !== null
          ? (originRemoteSnapshot.connections.find(
              (connection) => connection.id === originRemoteId,
            )?.activeSessionId ?? null)
          : null;

      const input = resolveImportStateInput(context.input);
      let fmsBase64 = input?.fmsBase64 ?? null;
      let serverPath = input?.serverPath ?? null;
      let stagedImportToken = input?.stagedImportToken ?? null;

      if (!fmsBase64 && !serverPath && !stagedImportToken) {
        if (
          context.hasServerFileBrowserHost?.() &&
          context.requestServerFileBrowser
        ) {
          const picked = await context.requestServerFileBrowser({
            mode: "open-file",
            title: "Restore runtime state (.fms)",
            confirmLabel: "Restore State",
            extensions: [".fms"],
            allowUpload: true,
          });
          if (!picked?.path) {
            return { message: "No .fms file selected.", status: "cancelled" };
          }
          serverPath = picked.path;
        } else if (
          typeof context.api.persistence.imports.uploadArchive === "function" &&
          typeof context.api.persistence.imports.commitFromPath === "function"
        ) {
          const localFile = await pickLocalFmsFile();
          if (!localFile) {
            return { message: "No .fms file selected.", status: "cancelled" };
          }
          const staged = await context.api.persistence.imports.uploadArchive(
            localFile,
          ).promise;
          stagedImportToken = staged.staged_import_token;
        } else {
          fmsBase64 = await pickFmsFileBase64();
        }
      }
      if (!fmsBase64 && !serverPath && !stagedImportToken) {
        return { message: "No .fms file selected.", status: "cancelled" };
      }

      if (
        context.signal?.aborted ||
        remoteBackends.getSnapshot().activationGeneration !== originActivationGeneration ||
        hasLocalViewChanged(originLocalView)
      ) {
        return {
          message: "A different session became active before the import response could be applied.",
          status: "cancelled",
        };
      }

      assertCurrentSessionScope(context);
      const originSessionId =
        typeof context.api.getActiveSessionId === "function"
          ? context.api.getActiveSessionId()
          : null;
      const originSessionGeneration =
        typeof context.api.getActiveSessionGeneration === "function"
          ? context.api.getActiveSessionGeneration()
          : null;
      const response =
        (stagedImportToken || serverPath) &&
        typeof context.api.persistence.imports.commitFromPath === "function"
          ? await context.api.persistence.imports.commitFromPath(
              {
                ...(stagedImportToken
                  ? { staged_import_token: stagedImportToken }
                  : {}),
                ...(serverPath ? { path: serverPath } : {}),
                restore_mode: input?.restoreMode ?? "resume",
              },
              sessionRequestOptions(context),
            )
          : await context.api.persistence.imports.commit(
              {
                fms_base64: fmsBase64 ?? "",
                restore_mode: input?.restoreMode ?? "resume",
              },
              sessionRequestOptions(context),
            );
      const importedSessionId = response.session_id?.trim() || null;
      const currentApiSessionId =
        typeof context.api.getActiveSessionId === "function"
          ? context.api.getActiveSessionId()
          : null;
      const currentSessionGeneration =
        typeof context.api.getActiveSessionGeneration === "function"
          ? context.api.getActiveSessionGeneration()
          : null;
      const commitRemoteSnapshot = remoteBackends.getSnapshot();
      const remoteChangedDuringCommit =
        commitRemoteSnapshot.activeRemoteId !== originRemoteId ||
        commitRemoteSnapshot.activationGeneration !== originActivationGeneration ||
        (originRemoteId !== null &&
          originRemoteSessionId !== null &&
          (commitRemoteSnapshot.connections.find(
            (connection) => connection.id === originRemoteId,
          )?.activeSessionId ?? null) !== originRemoteSessionId);
      const localViewChangedDuringCommit = hasLocalViewChanged(originLocalView);
      const generationChangedDuringCommit =
        originSessionGeneration !== null &&
        currentSessionGeneration !== originSessionGeneration;
      const switchedAwayDuringCommit =
        Boolean(context.signal?.aborted) ||
        remoteChangedDuringCommit ||
        localViewChangedDuringCommit ||
        generationChangedDuringCommit ||
        (originSessionId !== null
          ? currentApiSessionId !== originSessionId &&
            currentApiSessionId !== importedSessionId
          : currentApiSessionId !== null &&
            currentApiSessionId !== importedSessionId);
      if (switchedAwayDuringCommit) {
        context.resources?.invalidate(SESSIONS_PATH, response.session_id);
        return {
          message: "A different session became active before the import response could be applied.",
          status: "cancelled",
        };
      }
      if (
        importedSessionId &&
        typeof context.api.setActiveSessionId === "function"
      ) {
        if (
          importedSessionId !== originSessionId &&
          remoteBackends.getSnapshot().activeRemoteId === null
        ) {
          markPendingTabSessionReplacement(originSessionId, importedSessionId);
        }
        context.api.setActiveSessionId(importedSessionId);
      }
      const expectedSessionGeneration =
        typeof context.api.getActiveSessionGeneration === "function"
          ? context.api.getActiveSessionGeneration()
          : null;
      const expectedRemoteSessionId =
        originRemoteId !== null
          ? (remoteBackends
              .getSnapshot()
              .connections.find((connection) => connection.id === originRemoteId)
              ?.activeSessionId ?? null)
          : null;
      let activeStatus: LiveStatusResource;
      try {
        activeStatus = context.signal
          ? await context.api.sessions.current.status({ signal: context.signal })
          : await context.api.sessions.current.status();
      } catch {
        if (
          context.signal?.aborted ||
          remoteBackends.getSnapshot().activationGeneration !== originActivationGeneration ||
          hasLocalViewChanged(originLocalView)
        ) {
          context.resources?.invalidate(SESSIONS_PATH, response.session_id);
          return {
            message: "A different session became active before the import response could be applied.",
            status: "cancelled",
          };
        }
        context.resources?.invalidate(SESSIONS_PATH, response.session_id);
        context.resources?.invalidate(SESSION_STATUS_RESOURCE_KEY, response.session_id);
        return {
          message: "Import committed, but the active session could not be verified. Refresh the workspace before continuing.",
          status: "pending",
        };
      }
      const postStatusRemoteSnapshot = remoteBackends.getSnapshot();
      const postStatusRemoteChanged =
        postStatusRemoteSnapshot.activeRemoteId !== originRemoteId ||
        postStatusRemoteSnapshot.activationGeneration !== originActivationGeneration ||
        (originRemoteId !== null &&
          expectedRemoteSessionId !== null &&
          (postStatusRemoteSnapshot.connections.find(
            (connection) => connection.id === originRemoteId,
          )?.activeSessionId ?? null) !== expectedRemoteSessionId);
      const postStatusLocalViewChanged = hasLocalViewChanged(originLocalView);
      const postStatusApiSessionId =
        typeof context.api.getActiveSessionId === "function"
          ? context.api.getActiveSessionId()
          : null;
      const postStatusSessionGeneration =
        typeof context.api.getActiveSessionGeneration === "function"
          ? context.api.getActiveSessionGeneration()
          : null;
      const postStatusSessionMismatch =
        Boolean(importedSessionId) &&
        typeof context.api.getActiveSessionId === "function" &&
        (typeof context.api.setActiveSessionId === "function"
          ? postStatusApiSessionId !== importedSessionId
          : postStatusApiSessionId !== originSessionId &&
            postStatusApiSessionId !== importedSessionId);
      const postStatusGenerationChanged =
        expectedSessionGeneration !== null &&
        postStatusSessionGeneration !== expectedSessionGeneration;
      if (
        context.signal?.aborted ||
        postStatusRemoteChanged ||
        postStatusLocalViewChanged ||
        postStatusSessionMismatch ||
        postStatusGenerationChanged
      ) {
        context.resources?.invalidate(SESSIONS_PATH, response.session_id);
        return {
          message: "A different session became active before the import response could be applied.",
          status: "cancelled",
        };
      }
      const activeIdentity = sessionResourceIdentityFromStatus(activeStatus);
      if (activeIdentity?.sessionId !== response.session_id) {
        context.resources?.invalidate(SESSIONS_PATH, response.session_id);
        context.resources?.invalidate(SESSION_STATUS_RESOURCE_KEY, response.session_id);
        return {
          message: "A different session became active before the import response could be applied.",
          status: "cancelled",
        };
      }
      const activeScopeKey = sessionRequestScopeKey(activeIdentity);
      if (context.sessionScopeKey && activeScopeKey === context.sessionScopeKey) {
        context.resources?.invalidate(SESSIONS_PATH, response.session_id);
        context.resources?.invalidate(SESSION_STATUS_RESOURCE_KEY, response.session_id);
        return {
          message: "Import committed, but the active session transition is not visible yet. Refresh the workspace before continuing.",
          status: "pending",
        };
      }
      restoreReport(response.session_id, response.ui_state);
      applyControlRoomUiState(context, response.ui_state, response.session_id);
      invalidateImportedSessionResources(context, response.session_id);

      return {
        message: `State imported from ${response.session_id}.`,
        status: "completed",
      };
    },
  },
  {
    id: "study.compute-fields",
    title: "Compute Fields",
    category: "Study",
    group: "study-runtime",
    scope: "runtime",
    isEnabled: (context) =>
      runtimeCommandDisabledReason(context, "compute_fields") === null,
    disabledReason: (context) =>
      runtimeCommandDisabledReason(context, "compute_fields"),
    isActive: (context) => isRuntimeCommandActive(context, "compute_fields"),
    activeResource: (context) =>
      activeRuntimeCommandResource(context, "compute_fields"),
    run: (context) =>
      submitRuntimeCommand(
        context,
        buildRuntimeCommandFromContext(context, "compute_fields"),
        "Compute fields command accepted.",
      ),
  },
  {
    id: "study.compute-energies",
    title: "Compute Energies",
    category: "Study",
    group: "study-runtime",
    scope: "runtime",
    isEnabled: (context) =>
      runtimeCommandDisabledReason(context, "compute_energies") === null,
    disabledReason: (context) =>
      runtimeCommandDisabledReason(context, "compute_energies"),
    isActive: (context) => isRuntimeCommandActive(context, "compute_energies"),
    activeResource: (context) =>
      activeRuntimeCommandResource(context, "compute_energies"),
    run: (context) =>
      submitRuntimeCommand(
        context,
        buildRuntimeCommandFromContext(context, "compute_energies"),
        "Compute energies command accepted.",
      ),
  },
  {
    id: "hysteresis.load-point-in-3d",
    title: "Load in 3D",
    category: "Study",
    group: "hysteresis",
    scope: "runtime",
    isEnabled: () => true,
    run: async (context) => {
      const input = context.input as {
        stageId: string;
        pointId: number;
        fieldVal: number;
        mVal: number;
        snapshotId: string | null;
        snapshotResourceRef?: string | null;
        snapshotStorageStatus?: string | null;
        snapshotStorageReason?: string | null;
        meshIdentity?: string | null;
        fieldOrientation?: string | null;
        measurementAxis?: string | null;
        fieldRevision?: string | number | null;
      };
      if (!input) {
        return { status: "failed", message: "Missing command input." };
      }
      if (!input.snapshotId) {
        return {
          status: "failed",
          message: "This hysteresis point has no saved magnetization snapshot.",
        };
      }
      if (input.snapshotStorageStatus === "missing") {
        return {
          status: "failed",
          message: input.snapshotStorageReason
            ? `Snapshot payload is missing for this hysteresis point: ${input.snapshotStorageReason}`
            : "Snapshot payload is missing for this hysteresis point.",
        };
      }
      if (!context.selection) {
        return { status: "failed", message: "Selection context not available." };
      }
      context.selection.set(
        {
          kind: "analysis.chart-point",
          label: `Point ${input.pointId} (${input.fieldVal} mT)`,
          nodeId: `analysis:hysteresis:${input.stageId}:point:${input.pointId}`,
          objectId: null,
          ref: {
            type: "analysis-chart-point",
            kind: "analysis.chart-point",
            nodeId: `analysis:hysteresis:${input.stageId}:point:${input.pointId}`,
            chartId: `hysteresis:${input.stageId}`,
            tableId: `hysteresis:${input.stageId}`,
            seriesId: `hysteresis:${input.stageId}:m`,
            quantity: "m",
            rowIndex: input.pointId,
            stageId: input.stageId,
            pointId: input.pointId,
            x: input.fieldVal,
            y: input.mVal,
            snapshotId: input.snapshotId,
            resourceRef: input.snapshotResourceRef ?? null,
            targetId: `hysteresis-step:${input.stageId}:${input.pointId}`,
            targetKind: "hysteresis-step",
            quantityId: "m",
            meshIdentity: input.meshIdentity ?? null,
            fieldOrientation: input.fieldOrientation ?? null,
            measurementAxis: input.measurementAxis ?? null,
            fieldRevision: input.fieldRevision ?? null,
          },
        },
        "analysis-plots",
      );
      context.layout?.setActiveViewportMainModule("viewport-3d");
      context.layout?.setFocusedSlot("viewport-main");
      return { status: "completed", message: "Loaded point in 3D." };
    },
  },
  {
    id: "hysteresis.return-to-live",
    title: "Return to Live Field",
    category: "Study",
    group: "hysteresis",
    scope: "runtime",
    isEnabled: () => true,
    run: (context) => {
      if (!context.selection) {
        return { status: "failed", message: "Selection context not available." };
      }
      const input = context.input as { stageId?: string | null } | null;
      let returnedToLive = false;
      if (input?.stageId) {
        const ref = context.selection.get().ref;
        const replayRef =
          ref?.type === "analysis-chart-point" || ref?.type === "hysteresis-snapshot";
        if (
          replayRef &&
          ref.stageId === input.stageId
        ) {
          context.selection.clear("analysis-plots");
          returnedToLive = true;
        } else if (ref === null) {
          returnedToLive = true;
        }
      } else {
        context.selection.clear("analysis-plots");
        returnedToLive = true;
      }
      if (returnedToLive) {
        invalidateHysteresisReturnToLiveResources(context);
      }
      return {
        status: "completed",
        message: "Returned 3D viewport to the live magnetization field.",
      };
    },
  },
  {
    id: "hysteresis.compare-point",
    title: "Compare Point",
    category: "Study",
    group: "hysteresis",
    scope: "runtime",
    isEnabled: () => true,
    run: (context) => {
      const input = resolveHysteresisPointCommandInput(context.input);
      if (!input) {
        return { status: "failed", message: "Missing hysteresis point input." };
      }
      if (!context.selection) {
        return { status: "failed", message: "Selection context not available." };
      }
      context.selection.set(
        hysteresisPointSelectionPayload(input),
        "analysis-plots",
      );
      context.layout?.setActiveViewportMainModule("analysis-plots");
      context.layout?.setFocusedSlot("viewport-main");
      return {
        status: "completed",
        message: `Selected hysteresis point ${input.point.point_id} for comparison.`,
      };
    },
  },
  {
    id: "hysteresis.bookmark-point",
    title: "Bookmark Point",
    category: "Study",
    group: "hysteresis",
    scope: "runtime",
    isEnabled: () => true,
    run: async (context) => {
      const input = resolveHysteresisPointCommandInput(context.input);
      if (!input) {
        return { status: "failed", message: "Missing hysteresis point input." };
      }
      if (!context.api) {
        return {
          status: "failed",
          message: "Control-room API is unavailable.",
        };
      }
      assertCurrentSessionScope(context);
      const response = await context.api.analysis.hysteresis.bookmarkPoint(
        input.stageId,
        hysteresisBookmarkPointRequest(input),
        sessionRequestOptions(context),
      );
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      invalidateHysteresisBookmarkResources(context, input.stageId, response.revision);
      return {
        status: "completed",
        message: `Bookmarked hysteresis point ${input.point.point_id}.`,
      };
    },
  },
  {
    id: "hysteresis.export-point-csv",
    title: "Export Point CSV",
    category: "Study",
    group: "hysteresis",
    scope: "runtime",
    isEnabled: () => true,
    run: (context) => {
      const input = resolveHysteresisPointCommandInput(context.input);
      if (!input) {
        return { status: "failed", message: "Missing hysteresis point input." };
      }
      const csv = hysteresisPointCsv(input);
      maybeDownloadBinaryExport(
        `${input.stageId}-point-${input.point.point_id}.csv`,
        new TextEncoder().encode(csv),
        "text/csv;charset=utf-8",
      );
      return {
        status: "completed",
        message: `Exported hysteresis point ${input.point.point_id} as CSV.`,
      };
    },
  },
  {
    id: "hysteresis.export-loop-csv",
    title: "Export Loop CSV",
    category: "Study",
    group: "hysteresis",
    scope: "runtime",
    isEnabled: () => true,
    run: async (context) => {
      let input = resolveHysteresisLoopCommandInput(context.input);
      if (!input) {
        const stageId =
          commandInputStageId(context.input) ?? selectedStageId(context);
        if (stageId && context.api) {
          assertCurrentSessionScope(context);
          const pointsResource = await context.api.analysis.hysteresis.points(
            stageId,
            sessionRequestOptions(context),
          );
          const obsolete = obsoleteSessionResult(context);
          if (obsolete) return obsolete;
          input = {
            points: Array.isArray(pointsResource.points) ? pointsResource.points : [],
            stageId,
          };
        }
      }
      if (!input) {
        return { status: "failed", message: "Missing hysteresis loop input." };
      }
      if (input.points.length === 0) {
        return {
          status: "failed",
          message: "No hysteresis points are available to export.",
        };
      }
      assertCurrentSessionScope(context);
      const csv = hysteresisLoopCsv(input);
      maybeDownloadBinaryExport(
        `${input.stageId}-hysteresis-loop.csv`,
        new TextEncoder().encode(csv),
        "text/csv;charset=utf-8",
      );
      return {
        status: "completed",
        message: `Exported hysteresis loop with ${input.points.length} points as CSV.`,
      };
    },
  },
  {
    id: "hysteresis.use-point-as-initial-state",
    title: "Use as Initial State",
    category: "Study",
    group: "hysteresis",
    scope: "runtime",
    isEnabled: () => true,
    run: async (context) => {
      const input = context.input as {
        stageId: string;
        snapshotId: string | null;
        snapshotArtifactRef?: string | null;
        snapshotResourceRef?: string | null;
      };
      if (!input?.snapshotId) {
        return { status: "failed", message: "No snapshot ID specified." };
      }
      if (!context.api) {
        return { status: "failed", message: "Control-room API is unavailable." };
      }
      const target = await resolveObjectFieldStateTarget(context);
      const obsoleteAfterTarget = obsoleteSessionResult(context);
      if (obsoleteAfterTarget) return obsoleteAfterTarget;
      if (!target) {
        return {
          status: "failed",
          message:
            "Select a single object before using a hysteresis point as the initial state.",
        };
      }
      const artifactRef =
        input.snapshotArtifactRef?.trim() ||
        hysteresisSnapshotArtifactRefFromLegacyResource(input.snapshotResourceRef) ||
        `hysteresis_snapshots/${input.snapshotId}/m.json`;
      assertCurrentSessionScope(context);
      const response = await context.api.persistence.fieldStates.import({
        artifact_ref: artifactRef,
        mode: "apply",
        quantity_id: "m",
        target,
      }, sessionRequestOptions(context));
      const obsoleteAfterImport = obsoleteSessionResult(context);
      if (obsoleteAfterImport) return obsoleteAfterImport;
      invalidateRestoredStateResources(context, response.field_revision);
      context.resources?.invalidate(
        PERSISTENCE_FIELD_STATE_IMPORTS_PATH,
        response.field_revision,
      );
      return {
        status: "completed",
        message: `Hysteresis point ${input.snapshotId} applied as initial state.`,
      };
    },
  },
  // Re-enabled Study → Analyze Studio commands (Hybrid A+B, Spec §4.2)
  {
    id: "study.open-dynamics-workbench",
    title: "Open Dynamics Workbench",
    category: "Study",
    group: "study-runtime",
    scope: "workspace",
    isEnabled: (context) => openDynamicsWorkbenchDisabledReason(context) === null,
    disabledReason: openDynamicsWorkbenchDisabledReason,
    run: async (context) => {
      const reason = openDynamicsWorkbenchDisabledReason(context);
      if (reason) {
        return { status: "failed", message: reason };
      }
      const analysisContext = getStudyAnalysisContext(context);
      const fallbackSessionId = context.api?.getActiveSessionId?.() ?? "current";
      const source =
        resolveStudyAnalyzeSource(context) ?? {
          kind: "active-study" as const,
          id: buildActiveStudySourceId({
            apiBaseUrl: context.api?.getBaseUrl?.(),
            sessionId: fallbackSessionId,
            sessionScopeKey: context.api?.getSessionScopeKey?.() ?? context.sessionScopeKey ?? null,
            runId: "current",
          }),
          sessionId: fallbackSessionId,
          runId: "current",
          status: "completed" as const,
          label: "Active Study",
        };
      const moduleId = resolveModuleForDynamicsWorkbench(context);
      const focus = resolveStudyFocusFromContext(context);
      const outcome = await openAnalyzeForSource(
        {
          source,
          ...(moduleId ? { moduleId } : {}),
          ...(focus ? { focus } : {}),
        },
        {
          analysisContext,
          ...(context.derivedDatasets ? { derivedRegistry: context.derivedDatasets } : {}),
          ...(context.api ? { api: context.api } : {}),
          layout: context.layout,
        },
      );
      return {
        status: "completed",
        commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        message: `Opened ${outcome.source.label} in ${outcome.moduleId}.`,
      };
    },
  },
  {
    id: "study.plot-selected-mode",
    title: "Plot Selected Mode",
    category: "Study",
    group: "study-runtime",
    scope: "selection",
    isEnabled: (context) => plotSelectedModeDisabledReason(context) === null,
    disabledReason: plotSelectedModeDisabledReason,
    run: async (context) => {
      const reason = plotSelectedModeDisabledReason(context);
      const target = selectedModalTargetInfo(context);
      if (reason || !target) {
        return { status: "failed", message: reason ?? "No eigenmode selected." };
      }
      const analysisContext = getStudyAnalysisContext(context);
      const fallbackSessionId = context.api?.getActiveSessionId?.() ?? "current";
      const source =
        resolveStudyAnalyzeSource(context) ?? {
          kind: "active-study" as const,
          id: buildActiveStudySourceId({
            apiBaseUrl: context.api?.getBaseUrl?.(),
            sessionId: fallbackSessionId,
            sessionScopeKey: context.api?.getSessionScopeKey?.() ?? context.sessionScopeKey ?? null,
            runId: "current",
          }),
          sessionId: fallbackSessionId,
          runId: "current",
          ...(target.stageId ? { stageId: target.stageId } : {}),
          status: "completed" as const,
          label: target.label,
        };
      const outcome = await openAnalyzeForSource(
        {
          source,
          moduleId: target.isDispersion ? "analysis.dispersion" : "analysis.eigensolve",
          viewSurface: "analyze-2d",
          splitMode: "split-2d",
          focus: {
            ...(target.stageId ? { stageId: target.stageId } : {}),
            ...(target.modeId ? { modeId: target.modeId } : {}),
            ...(target.frequencyHz !== undefined ? { frequencyHz: target.frequencyHz } : {}),
          },
        },
        {
          analysisContext,
          ...(context.derivedDatasets ? { derivedRegistry: context.derivedDatasets } : {}),
          ...(context.api ? { api: context.api } : {}),
          layout: context.layout,
        },
      );
      const fieldRef = buildSpatialFieldRefFromTarget(source, {
        ...target,
        sourceKind: "eigen-mode",
      });
      if (fieldRef) {
        analysisContext.setActiveResultFieldRef(fieldRef);
      }
      return {
        status: "completed",
        commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        message: `Plotted ${target.label} in ${outcome.moduleId}.`,
      };
    },
  },
  {
    id: "study.plot-selected-response-field",
    title: "Plot Selected Response Field",
    category: "Study",
    group: "study-runtime",
    scope: "selection",
    isEnabled: (context) => plotSelectedResponseFieldDisabledReason(context) === null,
    disabledReason: plotSelectedResponseFieldDisabledReason,
    run: async (context) => {
      const reason = plotSelectedResponseFieldDisabledReason(context);
      const target = selectedResponseFieldTargetInfo(context);
      if (reason || !target) {
        return { status: "failed", message: reason ?? "No response field selected." };
      }
      const analysisContext = getStudyAnalysisContext(context);
      const fallbackSessionId = context.api?.getActiveSessionId?.() ?? "current";
      const source =
        resolveStudyAnalyzeSource(context) ?? {
          kind: "active-study" as const,
          id: buildActiveStudySourceId({
            apiBaseUrl: context.api?.getBaseUrl?.(),
            sessionId: fallbackSessionId,
            sessionScopeKey: context.api?.getSessionScopeKey?.() ?? context.sessionScopeKey ?? null,
            runId: "current",
          }),
          sessionId: fallbackSessionId,
          runId: "current",
          ...(target.stageId ? { stageId: target.stageId } : {}),
          status: "completed" as const,
          label: target.label,
        };
      const outcome = await openAnalyzeForSource(
        {
          source,
          moduleId: target.isDispersionMap ? "analysis.dispersion" : "analysis.resonance",
          viewSurface: "analyze-2d",
          splitMode: "split-2d",
          focus: {
            ...(target.stageId ? { stageId: target.stageId } : {}),
            ...(target.frequencyHz !== undefined ? { frequencyHz: target.frequencyHz } : {}),
          },
        },
        {
          analysisContext,
          ...(context.derivedDatasets ? { derivedRegistry: context.derivedDatasets } : {}),
          ...(context.api ? { api: context.api } : {}),
          layout: context.layout,
        },
      );
      const fieldRef = buildSpatialFieldRefFromTarget(source, {
        ...target,
        sourceKind: "frequency-response",
      });
      if (fieldRef) {
        analysisContext.setActiveResultFieldRef(fieldRef);
      }
      return {
        status: "completed",
        commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        message: `Plotted ${target.label} in ${outcome.moduleId}.`,
      };
    },
  },
  {
    id: "study.animate-phase",
    title: "Animate Phase",
    category: "Study",
    group: "study-runtime",
    scope: "viewport",
    isEnabled: (context) => animatePhaseDisabledReason(context) === null,
    disabledReason: animatePhaseDisabledReason,
    run: async (context) => {
      const reason = animatePhaseDisabledReason(context);
      if (reason) {
        return { status: "failed", message: reason };
      }
      const overlay = context.analysisFieldOverlay?.getSnapshot?.() ?? null;
      const nextAnimating = !(overlay?.animation?.animatePhase ?? false);
      if (overlay && context.analysisFieldOverlay) {
        context.analysisFieldOverlay.update({
          animation: {
            animatePhase: nextAnimating,
            animationRateHz: overlay.animation?.animationRateHz ?? 0.5,
            direction: overlay.animation?.direction ?? 1,
            loop: overlay.animation?.loop ?? true,
          },
        });
      }
      const analysisContext = getStudyAnalysisContext(context);
      const fallbackSessionId = context.api?.getActiveSessionId?.() ?? "current";
      const source =
        resolveStudyAnalyzeSource(context) ?? {
          kind: "active-study" as const,
          id: buildActiveStudySourceId({
            apiBaseUrl: context.api?.getBaseUrl?.(),
            sessionId: fallbackSessionId,
            sessionScopeKey: context.api?.getSessionScopeKey?.() ?? context.sessionScopeKey ?? null,
            runId: "current",
          }),
          sessionId: fallbackSessionId,
          runId: "current",
          status: "completed" as const,
          label: "Active Study",
        };
      const currentState = analysisContext.get();
      await openAnalyzeForSource(
        {
          source,
          moduleId:
            currentState.activeModuleId === "analysis.runs"
              ? "analysis.eigensolve"
              : currentState.activeModuleId,
          viewSurface:
            currentState.viewSurface === "analyze-3d" ? "analyze-3d" : "analyze-2d",
          splitMode:
            currentState.splitMode === "solo" ? "split-2d" : currentState.splitMode,
        },
        {
          analysisContext,
          ...(context.derivedDatasets ? { derivedRegistry: context.derivedDatasets } : {}),
          ...(context.api ? { api: context.api } : {}),
          layout: context.layout,
        },
      );
      return {
        status: "completed",
        commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        message: nextAnimating
          ? "Started harmonic phase animation in Analyze Studio."
          : "Paused harmonic phase animation in Analyze Studio.",
      };
    },
  },
  {
    id: "study.compare-selected-peak",
    title: "Compare Selected Peak",
    category: "Study",
    group: "study-runtime",
    scope: "selection",
    isEnabled: (context) => compareSelectedPeakDisabledReason(context) === null,
    disabledReason: compareSelectedPeakDisabledReason,
    run: async (context) => {
      const reason = compareSelectedPeakDisabledReason(context);
      if (reason) {
        return { status: "failed", message: reason };
      }
      const analysisContext = getStudyAnalysisContext(context);
      const fallbackSessionId = context.api?.getActiveSessionId?.() ?? "current";
      const source =
        resolveStudyAnalyzeSource(context) ?? {
          kind: "active-study" as const,
          id: buildActiveStudySourceId({
            apiBaseUrl: context.api?.getBaseUrl?.(),
            sessionId: fallbackSessionId,
            sessionScopeKey: context.api?.getSessionScopeKey?.() ?? context.sessionScopeKey ?? null,
            runId: "current",
          }),
          sessionId: fallbackSessionId,
          runId: "current",
          status: "completed" as const,
          label: "Active Study",
        };
      analysisContext.pinCompareSource(source);
      const modalTarget = selectedModalTargetInfo(context);
      const moduleId: AnalyzeModuleId = modalTarget
        ? modalTarget.isDispersion
          ? "analysis.dispersion"
          : "analysis.eigensolve"
        : "analysis.resonance";
      const focus = resolveStudyFocusFromContext(context);
      const outcome = await openAnalyzeForSource(
        {
          source,
          moduleId,
          splitMode: "compare-ab",
          rightToolId: modalTarget ? "overlap" : "compare",
          ...(focus ? { focus } : {}),
        },
        {
          analysisContext,
          ...(context.derivedDatasets ? { derivedRegistry: context.derivedDatasets } : {}),
          ...(context.api ? { api: context.api } : {}),
          layout: context.layout,
        },
      );
      return {
        status: "completed",
        commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        message: `Opened ${outcome.source.label} in ${outcome.moduleId} comparison view.`,
      };
    },
  },
  {
    id: "study.export-selected-metadata",
    title: "Export Selected Metadata",
    category: "Study",
    group: "study-runtime",
    scope: "selection",
    isEnabled: (context) => exportSelectedMetadataDisabledReason(context) === null,
    disabledReason: exportSelectedMetadataDisabledReason,
    run: async (context) => {
      const reason = exportSelectedMetadataDisabledReason(context);
      if (reason) {
        return { status: "failed", message: reason };
      }
      const state = getStudyAnalysisContext(context).get();
      const selection = context.selection?.get() ?? null;
      const source = resolveStudyAnalyzeSource(context);
      const focus = resolveStudyFocusFromContext(context) ?? state.focus;
      const payload = {
        schema_version: "fullmag_analysis_metadata.v1",
        exported_at_iso: new Date().toISOString(),
        source,
        active_module_id: state.activeModuleId,
        focus,
        active_result_field: state.activeResultFieldRef,
        selection: selection
          ? {
              kind: selection.kind,
              label: selection.label,
              node_id: selection.nodeId,
              ref: selection.ref,
            }
          : null,
      };
      const fileStem =
        (focus?.stageId || selection?.label || source?.label || "analysis-metadata")
          .toLowerCase()
          .replace(/[^a-z0-9._-]+/g, "-")
          .replace(/^-+|-+$/g, "") || "analysis-metadata";
      maybeDownloadBinaryExport(
        `${fileStem}-metadata.json`,
        new TextEncoder().encode(JSON.stringify(payload, null, 2)),
        "application/json;charset=utf-8",
      );
      if (source && context.layout) {
        await openAnalyzeForSource(
          {
            source,
            moduleId: state.activeModuleId,
            rightToolId: "export",
            ...(focus ? { focus } : {}),
          },
          {
            analysisContext: getStudyAnalysisContext(context),
            ...(context.derivedDatasets ? { derivedRegistry: context.derivedDatasets } : {}),
            ...(context.api ? { api: context.api } : {}),
            layout: context.layout,
          },
        );
      }
      return {
        status: "completed",
        commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        message: `Exported ${fileStem}-metadata.json.`,
      };
    },
  },
  {
    id: "study.trigger-field-calculation",
    title: "Trigger Field Calculation",
    category: "Study",
    group: "study-runtime",
    scope: "runtime",
    isEnabled: (context) =>
      fieldCalculationDisabledReason(context) === null,
    disabledReason: (context) => fieldCalculationDisabledReason(context),
    isActive: (context) => isRuntimeCommandActive(context, "compute_fields"),
    activeResource: (context) =>
      activeRuntimeCommandResource(context, "compute_fields"),
    run: (context) =>
      submitRuntimeCommand(
        context,
        buildRuntimeCommandFromContext(context, "compute_fields"),
        "Field calculation command accepted.",
      ),
  },
];

function isAnalysisSourceLike(value: unknown): value is AnalysisSource {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.id === "string" &&
    candidate.id.trim().length > 0 &&
    (candidate.kind === "active-study" ||
      candidate.kind === "saved-run" ||
      candidate.kind === "folder-batch" ||
      candidate.kind === "standalone-file")
  );
}

function studyCommandInputRecord(input: unknown): Record<string, unknown> | null {
  return input && typeof input === "object" && !Array.isArray(input)
    ? (input as Record<string, unknown>)
    : null;
}

function sessionStatusFromStudyContext(
  context: CommandContext,
): Partial<LiveStatusResource> | null {
  const raw = context.resourceData?.[SESSION_STATUS_RESOURCE_KEY];
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const rec = raw as Record<string, unknown>;
  const data = rec.data && typeof rec.data === "object" ? rec.data : raw;
  return data as Partial<LiveStatusResource>;
}

function studyCapabilityBlockedReason(
  context: CommandContext,
  capability: "eigen_modes" | "frequency_response" | "binary_fields",
  actionLabel: string,
): string | null {
  const status = sessionStatusFromStudyContext(context);
  const capabilities = status?.capabilities as Record<string, unknown> | undefined;
  if (capabilities && capabilities[capability] === false) {
    return `Active session does not support ${capability} for ${actionLabel}.`;
  }
  return null;
}

function getStudyAnalysisContext(context: CommandContext): AnalysisContextStore {
  return context.analysisContext ?? analysisContextStore;
}

function resolveStudyAnalyzeSource(context: CommandContext): AnalysisSource | null {
  const input = studyCommandInputRecord(context.input);
  if (isAnalysisSourceLike(input?.source)) {
    return input.source;
  }
  const activeSource = getStudyAnalysisContext(context).get().activeSource;
  if (activeSource) return activeSource;

  const currentRun = context.resourceData?.[SIMULATION_RUN_CURRENT_PATH] as
    | Partial<CurrentRunResource>
    | null
    | undefined;
  const status = sessionStatusFromStudyContext(context);
  const selection = context.selection?.get();
  const ref = selection?.ref;
  const refRunId =
    ref?.type === "frequency-domain" || ref?.type === "mode-visualization"
      ? ref.analysisRunId
      : ref?.type === "analysis-result" || ref?.type === "observation-frame"
        ? ref.runId
        : undefined;
  const refStageId =
    ref?.type === "frequency-domain" || ref?.type === "mode-visualization"
      ? ref.analysisStageId
      : ref?.type === "study-stage" || ref?.type === "analysis-result"
        ? ref.stageId
        : undefined;

  const inputRunId = typeof input?.runId === "string" && input.runId.trim() ? input.runId.trim() : null;
  const inputStageId = typeof input?.stageId === "string" && input.stageId.trim() ? input.stageId.trim() : null;
  const runId = inputRunId ?? refRunId ?? currentRun?.run_id ?? status?.run?.run_id ?? null;
  const sessionId =
    currentRun?.session_id ?? status?.session?.session_id ?? context.api?.getActiveSessionId?.() ?? null;
  const stageId = inputStageId ?? refStageId;
  const discretizationRaw = status?.domain?.discretization?.toLowerCase();
  const discretization =
    discretizationRaw === "fdm" || discretizationRaw === "fem"
      ? discretizationRaw
      : undefined;

  if (!runId && !sessionId && !stageId && !ref) {
    return null;
  }
  const resolvedRunId = runId || "current";
  const resolvedSessionId = sessionId || "current";
  return {
    kind: "active-study",
    id: buildActiveStudySourceId({
      apiBaseUrl: context.api?.getBaseUrl?.(),
      sessionId: resolvedSessionId,
      sessionScopeKey: context.api?.getSessionScopeKey?.() ?? context.sessionScopeKey ?? null,
      runId: resolvedRunId,
    }),
    sessionId: resolvedSessionId,
    runId: resolvedRunId,
    ...(stageId ? { stageId } : {}),
    status: currentRun?.status === "running" ? "partial" : "completed",
    label: runId ? `Run ${runId}` : "Active Study",
    ...(discretization ? { discretization } : {}),
  };
}

function resolveStudyFocusFromContext(context: CommandContext): AnalysisFocus | undefined {
  const input = studyCommandInputRecord(context.input);
  const selection = context.selection?.get();
  const ref = selection?.ref;
  const stageId =
    (typeof input?.stageId === "string" ? input.stageId : undefined) ??
    (ref?.type === "frequency-domain" || ref?.type === "mode-visualization"
      ? ref.analysisStageId
      : ref?.type === "study-stage" || ref?.type === "analysis-result"
        ? ref.stageId
        : undefined);
  const datasetId =
    (typeof input?.datasetId === "string" ? input.datasetId : undefined) ??
    (ref?.type === "frequency-domain" || ref?.type === "analysis-result"
      ? ref.datasetId
      : undefined);
  const modeId =
    (typeof input?.modeId === "string" ? input.modeId : undefined) ??
    (ref?.type === "frequency-domain" ? ref.modeId : undefined);
  const frequencyHz =
    (typeof input?.frequencyHz === "number" && Number.isFinite(input.frequencyHz)
      ? input.frequencyHz
      : undefined) ??
    (ref?.type === "frequency-domain" || ref?.type === "mode-visualization"
      ? ref.frequencyHz
      : undefined);
  const branchId =
    (typeof input?.branchId === "string" ? input.branchId : undefined) ??
    (ref?.type === "frequency-domain" ? ref.branchId : undefined);

  if (
    stageId === undefined &&
    datasetId === undefined &&
    modeId === undefined &&
    frequencyHz === undefined &&
    branchId === undefined
  ) {
    return undefined;
  }
  return {
    ...(stageId !== undefined ? { stageId } : {}),
    ...(datasetId !== undefined ? { datasetId } : {}),
    ...(modeId !== undefined ? { modeId } : {}),
    ...(frequencyHz !== undefined ? { frequencyHz } : {}),
    ...(branchId !== undefined ? { branchId } : {}),
  };
}

function resolveModuleForDynamicsWorkbench(context: CommandContext): AnalyzeModuleId | undefined {
  const input = studyCommandInputRecord(context.input);
  if (typeof input?.moduleId === "string" && input.moduleId.startsWith("analysis.")) {
    return input.moduleId as AnalyzeModuleId;
  }
  const selection = context.selection?.get();
  const kind = selection?.kind ?? "";
  if (kind.startsWith("study.stage.")) {
    const stageKind = kind.slice("study.stage.".length).split(".")[0] ?? "";
    return resolveStageAnalyzeTarget(stageKind, input).moduleId;
  }
  if (kind.startsWith("results.dispersion.")) return "analysis.dispersion";
  if (kind.startsWith("results.hysteresis.")) return "analysis.hysteresis";
  if (kind.startsWith("results.eigen.")) return "analysis.eigensolve";
  if (kind.startsWith("results.resonance.")) return "analysis.resonance";
  return undefined;
}

function selectedModalTargetInfo(context: CommandContext): {
  readonly fieldId?: string;
  readonly frequencyHz?: number;
  readonly isDispersion: boolean;
  readonly label: string;
  readonly modeId?: string;
  readonly modeIndex?: number;
  readonly stageId?: string;
} | null {
  const input = studyCommandInputRecord(context.input);
  const selection = context.selection?.get();
  const ref = selection?.ref;
  const activeField = getStudyAnalysisContext(context).get().activeResultFieldRef;

  if (
    typeof input?.fieldId === "string" ||
    typeof input?.modeIndex === "number" ||
    typeof input?.modeId === "string"
  ) {
    const kKind = typeof input.kContextKind === "string" ? input.kContextKind : "";
    return {
      ...(typeof input.fieldId === "string" ? { fieldId: input.fieldId } : {}),
      ...(typeof input.frequencyHz === "number" ? { frequencyHz: input.frequencyHz } : {}),
      isDispersion: kKind === "k_path" || kKind === "k_grid",
      label: typeof input.label === "string" ? input.label : "Selected Mode",
      ...(typeof input.modeId === "string" ? { modeId: input.modeId } : {}),
      ...(typeof input.modeIndex === "number" ? { modeIndex: input.modeIndex } : {}),
      ...(typeof input.stageId === "string" ? { stageId: input.stageId } : {}),
    };
  }

  if (
    ref?.type === "frequency-domain" &&
    (ref.studyProduct === "modal_eigen" ||
      ref.modeIndex !== undefined ||
      Boolean(ref.modeId) ||
      Boolean(ref.fieldId?.startsWith("analysis:eigen:")))
  ) {
    return {
      ...(ref.fieldId ? { fieldId: ref.fieldId } : {}),
      ...(ref.frequencyHz !== undefined ? { frequencyHz: ref.frequencyHz } : {}),
      isDispersion: ref.kContextKind === "k_path" || ref.kContextKind === "k_grid",
      label: selection?.label || "Selected Mode",
      ...(ref.modeId ? { modeId: ref.modeId } : {}),
      ...(ref.modeIndex !== undefined ? { modeIndex: ref.modeIndex } : {}),
      ...(ref.analysisStageId ? { stageId: ref.analysisStageId } : {}),
    };
  }

  if (ref?.type === "mode-visualization" && ref.source === "eigen-mode") {
    return {
      fieldId: ref.fieldId,
      ...(ref.frequencyHz !== undefined ? { frequencyHz: ref.frequencyHz } : {}),
      isDispersion: ref.kContextKind === "k_path" || ref.kContextKind === "k_grid",
      label: selection?.label || "Selected Mode",
      ...(ref.modeIndex !== undefined ? { modeIndex: ref.modeIndex } : {}),
      ...(ref.analysisStageId ? { stageId: ref.analysisStageId } : {}),
    };
  }

  if (ref?.type === "study-stage" && ref.kind.startsWith("study.stage.eigenmodes")) {
    return {
      isDispersion: false,
      label: selection?.label || "Eigenmodes",
      stageId: ref.stageId,
    };
  }

  if (activeField?.sourceKind === "eigen-mode") {
    return {
      ...(activeField.fieldId ? { fieldId: activeField.fieldId } : {}),
      ...(activeField.frequencyHz !== undefined ? { frequencyHz: activeField.frequencyHz } : {}),
      isDispersion: false,
      label: activeField.label,
      ...(activeField.modeId ? { modeId: activeField.modeId } : {}),
      ...(activeField.modeIndex !== undefined ? { modeIndex: activeField.modeIndex } : {}),
      ...(activeField.stageId ? { stageId: activeField.stageId } : {}),
    };
  }

  return null;
}

function selectedResponseFieldTargetInfo(context: CommandContext): {
  readonly fieldId?: string;
  readonly frequencyHz?: number;
  readonly frequencyIndex?: number;
  readonly isDispersionMap: boolean;
  readonly label: string;
  readonly stageId?: string;
} | null {
  const input = studyCommandInputRecord(context.input);
  const selection = context.selection?.get();
  const ref = selection?.ref;
  const activeField = getStudyAnalysisContext(context).get().activeResultFieldRef;

  if (
    typeof input?.fieldId === "string" ||
    typeof input?.frequencyIndex === "number"
  ) {
    const kKind = typeof input.kContextKind === "string" ? input.kContextKind : "";
    return {
      ...(typeof input.fieldId === "string" ? { fieldId: input.fieldId } : {}),
      ...(typeof input.frequencyHz === "number" ? { frequencyHz: input.frequencyHz } : {}),
      ...(typeof input.frequencyIndex === "number" ? { frequencyIndex: input.frequencyIndex } : {}),
      isDispersionMap: kKind === "k_path" || kKind === "k_grid",
      label: typeof input.label === "string" ? input.label : "Response Field",
      ...(typeof input.stageId === "string" ? { stageId: input.stageId } : {}),
    };
  }

  if (
    ref?.type === "frequency-domain" &&
    (ref.studyProduct === "driven_response" ||
      ref.frequencyIndex !== undefined ||
      Boolean(ref.fieldId?.startsWith("analysis:frequency-response:")))
  ) {
    return {
      ...(ref.fieldId ? { fieldId: ref.fieldId } : {}),
      ...(ref.frequencyHz !== undefined ? { frequencyHz: ref.frequencyHz } : {}),
      ...(ref.frequencyIndex !== undefined ? { frequencyIndex: ref.frequencyIndex } : {}),
      isDispersionMap: ref.kContextKind === "k_path" || ref.kContextKind === "k_grid",
      label: selection?.label || "Response Field",
      ...(ref.analysisStageId ? { stageId: ref.analysisStageId } : {}),
    };
  }

  if (ref?.type === "mode-visualization" && ref.source === "frequency-response") {
    return {
      fieldId: ref.fieldId,
      ...(ref.frequencyHz !== undefined ? { frequencyHz: ref.frequencyHz } : {}),
      ...(ref.frequencyIndex !== undefined ? { frequencyIndex: ref.frequencyIndex } : {}),
      isDispersionMap: ref.kContextKind === "k_path" || ref.kContextKind === "k_grid",
      label: selection?.label || "Response Field",
      ...(ref.analysisStageId ? { stageId: ref.analysisStageId } : {}),
    };
  }

  if (ref?.type === "study-stage" && ref.kind.startsWith("study.stage.frequency_response")) {
    return {
      isDispersionMap: false,
      label: selection?.label || "Frequency Response",
      stageId: ref.stageId,
    };
  }

  if (activeField?.sourceKind === "frequency-response") {
    return {
      ...(activeField.fieldId ? { fieldId: activeField.fieldId } : {}),
      ...(activeField.frequencyHz !== undefined ? { frequencyHz: activeField.frequencyHz } : {}),
      ...(activeField.frequencyIndex !== undefined ? { frequencyIndex: activeField.frequencyIndex } : {}),
      isDispersionMap: false,
      label: activeField.label,
      ...(activeField.stageId ? { stageId: activeField.stageId } : {}),
    };
  }

  return null;
}

function openDynamicsWorkbenchDisabledReason(context: CommandContext): string | null {
  const source = resolveStudyAnalyzeSource(context);
  if (!source && !context.layout) {
    return "Open a study, saved run, or folder to launch Analyze Studio.";
  }
  const status = sessionStatusFromStudyContext(context);
  const capabilities = status?.capabilities as Record<string, unknown> | undefined;
  if (
    capabilities &&
    capabilities.eigen_modes === false &&
    capabilities.frequency_response === false &&
    capabilities.binary_fields === false &&
    !getStudyAnalysisContext(context).get().activeSource
  ) {
    return "Active backend does not publish dynamics or analysis field capabilities.";
  }
  return null;
}

function plotSelectedModeDisabledReason(context: CommandContext): string | null {
  const capReason = studyCapabilityBlockedReason(context, "eigen_modes", "plotting eigenmodes");
  if (capReason) return capReason;
  if (!selectedModalTargetInfo(context)) {
    return "Select an eigenmode or eigenmodes stage to plot its spatial mode.";
  }
  return null;
}

function plotSelectedResponseFieldDisabledReason(context: CommandContext): string | null {
  const capReason = studyCapabilityBlockedReason(
    context,
    "frequency_response",
    "plotting response fields",
  );
  if (capReason) return capReason;
  if (!selectedResponseFieldTargetInfo(context)) {
    return "Select a frequency-response point or stage to plot its spatial response field.";
  }
  return null;
}

function animatePhaseDisabledReason(context: CommandContext): string | null {
  const activeField = getStudyAnalysisContext(context).get().activeResultFieldRef;
  const activeOverlay = context.analysisFieldOverlay?.getSnapshot?.() ?? null;
  const input = studyCommandInputRecord(context.input);
  const ref = context.selection?.get()?.ref;
  const hasSelectedField =
    (ref?.type === "frequency-domain" && Boolean(ref.fieldId)) ||
    (ref?.type === "mode-visualization" && Boolean(ref.fieldId)) ||
    typeof input?.fieldId === "string";
  if (!activeField && !activeOverlay && !hasSelectedField) {
    return "Select or open a spatial mode or response field before animating harmonic phase.";
  }
  return null;
}

function compareSelectedPeakDisabledReason(context: CommandContext): string | null {
  const input = studyCommandInputRecord(context.input);
  const ref = context.selection?.get()?.ref;
  const activeSource = getStudyAnalysisContext(context).get().activeSource;
  const hasPeakOrMode =
    activeSource !== null ||
    typeof input?.frequencyHz === "number" ||
    typeof input?.modeId === "string" ||
    typeof input?.datasetId === "string" ||
    isAnalysisSourceLike(input?.source) ||
    ref?.type === "frequency-domain" ||
    ref?.type === "analysis-result" ||
    ref?.type === "mode-visualization";
  if (!hasPeakOrMode) {
    return "Select a resonance peak, mode, or analysis dataset to compare.";
  }
  return null;
}

function exportSelectedMetadataDisabledReason(context: CommandContext): string | null {
  const input = studyCommandInputRecord(context.input);
  const ref = context.selection?.get()?.ref;
  const activeSource = getStudyAnalysisContext(context).get().activeSource;
  if (!ref && !activeSource && !input) {
    return "Select a study stage, mode, peak, or active analysis source to export metadata.";
  }
  return null;
}

function buildSpatialFieldRefFromTarget(
  source: AnalysisSource,
  target: {
    readonly fieldId?: string;
    readonly frequencyHz?: number;
    readonly frequencyIndex?: number;
    readonly label: string;
    readonly modeId?: string;
    readonly modeIndex?: number;
    readonly sourceKind: "eigen-mode" | "frequency-response";
    readonly stageId?: string;
  },
): ActiveResultFieldRef | null {
  if (!target.fieldId) return null;
  const discretization =
    source.kind === "active-study" || source.kind === "saved-run"
      ? (source.discretization ?? "fdm")
      : "trajectory";
  return {
    id: `${target.sourceKind}:${target.fieldId}`,
    sourceId: source.id,
    sourceKind: target.sourceKind,
    discretization,
    label: target.label,
    ...(source.kind === "active-study" || source.kind === "saved-run"
      ? { runId: source.runId }
      : {}),
    ...(target.stageId ? { stageId: target.stageId } : {}),
    fieldId: target.fieldId,
    ...(target.modeId ? { modeId: target.modeId } : {}),
    ...(target.modeIndex !== undefined ? { modeIndex: target.modeIndex } : {}),
    ...(target.frequencyIndex !== undefined ? { frequencyIndex: target.frequencyIndex } : {}),
    ...(target.frequencyHz !== undefined ? { frequencyHz: target.frequencyHz } : {}),
    representation: "amplitude",
    showNodes: false,
    showArrows: false,
    plane: "xy",
    sliceFraction: 0.5,
  };
}

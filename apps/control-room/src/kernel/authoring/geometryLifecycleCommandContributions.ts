import { DEFAULT_WOODPILE } from "@/shared/domain/geometry/woodpile";

import { ControlRoomApiError } from "../api/ControlRoomApi";
import {
  DATA_DOMAIN_META_PATH,
  DATA_DOMAIN_TOPOLOGY_PATH,
  DATA_FIELDS_PATH,
  DATA_MESH_REGION_MEMBERSHIP_PATH,
  DATA_MESH_REGION_MEMBERSHIPS_PATH,
  DATA_QUANTITIES_PATH,
  MESHING_BUILDS_PATH,
  MESHING_BUILDS_CURRENT_PATH,
  MESHING_BUILDS_LATEST_SUCCESSFUL_PATH,
  MESHING_CAPABILITIES_PATH,
  MESHING_OBJECT_QUALITY_PATH,
  MESHING_OBJECT_REPORT_PATH,
  MESHING_OBJECT_TOPOLOGY_PATH,
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  MESHING_SHARED_DOMAIN_QUALITY_DATA_PATH,
  MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH,
  MESHING_SHARED_DOMAIN_QUALITY_PATH,
  MESHING_SHARED_DOMAIN_REALIZED_SIZE_FIELDS_PATH,
  MESHING_SHARED_DOMAIN_REPORT_PATH,
  MESHING_SEMANTICS_PATH,
  MESHING_SUMMARY_PATH,
  MESHING_UNIVERSE_POLICY_PATH,
  MESHING_UNIVERSE_QUALITY_PATH,
  MESHING_UNIVERSE_REPORT_PATH,
  MODEL_GEOMETRY_CAPABILITIES_PATH,
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_REALIZATION_CURRENT_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
  MODEL_REALIZED_REGIONS_PATH,
  MODEL_REGION_DIAGNOSTICS_PATH,
  MODEL_SCENE_PATH,
  MODEL_UNIVERSE_PATH,
  SIMULATION_COMMANDS_PATH,
  SIMULATION_PREPARATION_PATH,
  VISUALIZATION_STATE_PATH,
} from "../api/apiPaths";
import type {
  AuthoringTransactionRequest,
  CommandQueueStatusResource,
  JsonObject,
  JsonValue,
  LiveStatusResource,
  MeshCapabilitiesResource,
  RequestOptions,
  RuntimeCommandPrecondition,
  SceneResource,
} from "../api/apiTypes";
import type { CommandDetailResource, StructuredCommandRequest } from "../api/apiTypes";
import type { CommandContext, CommandContribution, CommandResult } from "../commands/commandTypes";
import { assertCurrentSessionScope, obsoleteSessionResult } from "../commands/commandSessionScope";
import {
  orderedSelectedObjectIds,
  type Selection,
} from "../selection/selectionTypes";
import { geometryGhostVisibilityStore } from "../visualization/geometryGhostVisibilityStore";
import {
  meshEditorCapabilityBlocks,
  resolveMeshEditorCapabilities,
} from "@/shared/domain/mesh/meshEditorCapabilityModel";
import {
  renderModePatch,
  type VisualizationTargetRef,
} from "../visualization/ObjectVisualizationController";

import {
  applyArray3DTransaction,
  awaitMeshCommandTerminal,
  booleanCombineObjectsTransaction,
  createObjectTransaction,
  deleteObjectTransaction,
  duplicateObjectsTransaction,
  separateObjectTransaction,
  updateBooleanOperandsTransaction,
  type BooleanCombineOp,
  type BooleanRegionMergePolicy,
} from "./geometryLifecycleCommands";
import {
  defaultArray3DAxes,
  normalizeArrayAxisSpec,
  type Array3DAxes,
  type ArrayRealizationMode,
} from "./array3dModel";
import {
  primitiveDraftBaseName,
  resolveDraftObjectName,
  uniqueObjectName,
} from "./uniqueObjectName";
import { invalidateAuthoringMutationDependents } from "./authoringMutationInvalidation";
import {
  captureAuthoringHistoryWorkspaceState,
  prepareAuthoringMutation,
  recordAuthoringMutationHistory,
} from "./authoringHistoryMutation";
import {
  importStlFromSessionAsset,
  importStlSourceGeometry,
  resolveStlSessionRelativePath,
  STL_LENGTH_UNITS,
  type StlLengthUnit,
} from "./importedStlImport";
import {
  importStlDialogPrompt,
  type ImportStlDialogSubmission,
} from "./importStlDialogStore";
import { stlImportLimitPrompt } from "./stlImportLimitPrompt";
import { deleteObjectDialogStore } from "./deleteObjectDialogStore";
import { awaitMeshBuildConfirmation, type MeshBuildConfirmCommandId } from "./meshBuildConfirmation";
import { studyComputeDraftBlockedReason } from "./studyComputeDraftGuard";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import { matchesQualityRefinementGeneration } from "@/shared/domain/mesh/meshQualityRefinement";
import {
  resolveFdmGridBuildOperation,
  resolveFemMeshBuildOperation,
} from "../resources/useActiveLaneCapabilities";
import { resolveSessionAuthoringDiscretization } from "../resources/sessionDiscretization";

function deleteObjectBlockedReason(context: CommandContext, ignoreReservation = false): string | null {
  const controller = context.objectEditSession;
  const scope = context.sessionScopeKey ?? null;
  if (controller) {
    if (!scope) return "Wait for the current project session before deleting.";
    if (!ignoreReservation && controller.hasPendingWrite(scope)) {
      return "Wait for the pending scene change before deleting.";
    }
    if (controller.hasActiveGesture(scope)) return "Finish the active move before deleting.";
    const draft = controller.getSnapshot();
    if (draft.identity?.sessionScopeKey === scope && draft.dirty) {
      return "Apply or revert geometry changes before deleting.";
    }
  }
  const forms = context.pendingForms?.getTransitionSnapshot();
  if (forms && (forms.applyingOwnerCount > 0 || forms.dirtyOwnerCount > 0 || forms.guarded || forms.preparing)) {
    return "Apply or revert Inspector changes before deleting.";
  }
  return null;
}

type JsonRecord = Record<string, unknown>;

function asRecord(value: unknown): JsonRecord | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function resourceData(context: CommandContext, resourceKey: string): unknown {
  return context.resourceData?.[resourceKey] ?? null;
}

function sessionRequestOptions(
  context: CommandContext,
): RequestOptions | undefined {
  return context.sessionScopeKey
    ? { sessionScopeKey: context.sessionScopeKey }
    : undefined;
}

function sceneBaseRevision(context: CommandContext): number | null {
  const scene = asRecord(resourceData(context, MODEL_SCENE_PATH));
  const revision = scene?.revision ?? scene?.scene_revision;
  return typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0
    ? revision
    : null;
}

function sceneDocumentRevision(scene: unknown): number | null {
  const revision = asRecord(scene)?.revision;
  return typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0
    ? revision
    : null;
}

function geometryRealizationDisabledReason(
  context: CommandContext,
): string | null {
  if (!context.api) return "Control-room API is unavailable.";
  return sceneBaseRevision(context) === null
    ? "The canonical scene revision is unavailable. Refetch the scene before building geometry."
    : null;
}

function geometryValidationDisabledReason(
  context: CommandContext,
): string | null {
  if (!context.api) return "Control-room API is unavailable.";
  return sceneBaseRevision(context) === null
    ? "The canonical scene revision is unavailable. Refetch the scene before validating geometry."
    : null;
}

function invalidateGeometryRealizationResources(
  context: CommandContext,
  revision: number,
): void {
  for (const resourceKey of [
    MODEL_GEOMETRY_REALIZATION_CURRENT_PATH,
    MODEL_REALIZED_REGIONS_PATH,
    MODEL_REGION_DIAGNOSTICS_PATH,
    MODEL_UNIVERSE_PATH,
    MODEL_READINESS_PATH,
  ]) {
    context.resources?.invalidate(resourceKey, revision);
  }
}

async function runGeometryRealization(
  context: CommandContext,
): Promise<CommandResult> {
  const obsolete = obsoleteSessionResult(context);
  if (obsolete) return obsolete;
  const disabledReason = geometryRealizationDisabledReason(context);
  if (disabledReason) return { message: disabledReason, status: "failed" };

  const sceneRevision = sceneBaseRevision(context);
  if (sceneRevision === null || !context.api) {
    return {
      message:
        disabledReason ??
        "The canonical scene revision is unavailable. Refetch the scene before building geometry.",
      status: "failed",
    };
  }

  const requestOptions = sessionRequestOptions(context);
  const realization = requestOptions
    ? await context.api.model.geometry.realize({}, requestOptions)
    : await context.api.model.geometry.realize({});
  const obsoleteAfterRealization = obsoleteSessionResult(context);
  if (obsoleteAfterRealization) return obsoleteAfterRealization;
  if (realization.source_scene_revision !== sceneRevision) {
    return {
      message: `Geometry realization is stale: source scene revision ${realization.source_scene_revision} does not match current scene revision ${sceneRevision}. Refetch the scene before using it.`,
      status: "failed",
    };
  }
  if (
    typeof realization.realization_revision !== "number" ||
    !Number.isFinite(realization.realization_revision)
  ) {
    return {
      message: "Geometry realization did not publish a finite realization revision.",
      status: "failed",
    };
  }

  invalidateGeometryRealizationResources(
    context,
    realization.realization_revision,
  );
  return { message: "Geometry realization completed.", status: "completed" };
}

async function runGeometryValidation(
  context: CommandContext,
): Promise<CommandResult> {
  const obsolete = obsoleteSessionResult(context);
  if (obsolete) return obsolete;
  const disabledReason = geometryValidationDisabledReason(context);
  if (disabledReason) return { message: disabledReason, status: "failed" };

  const sceneRevision = sceneBaseRevision(context);
  if (sceneRevision === null || !context.api) {
    return {
      message:
        disabledReason ??
        "The canonical scene revision is unavailable. Refetch the scene before validating geometry.",
      status: "failed",
    };
  }

  const requestOptions = sessionRequestOptions(context);
  const validation = requestOptions
    ? await context.api.model.geometry.validation(requestOptions)
    : await context.api.model.geometry.validation();
  const obsoleteAfterValidation = obsoleteSessionResult(context);
  if (obsoleteAfterValidation) return obsoleteAfterValidation;
  if (validation.scene_revision !== sceneRevision) {
    return {
      message: `Geometry validation is stale: source scene revision ${validation.scene_revision} does not match current scene revision ${sceneRevision}. Refetch the scene before using it.`,
      status: "failed",
    };
  }

  for (const resourceKey of [
    MODEL_GEOMETRY_VALIDATION_PATH,
    MODEL_GEOMETRY_DIAGNOSTICS_PATH,
    MODEL_READINESS_PATH,
  ]) {
    context.resources?.invalidate(resourceKey, validation.scene_revision);
  }
  return { message: "Geometry validation completed.", status: "completed" };
}

export type MeshCommandLane = "fdm" | "fem" | "unknown";

export const FDM_MESH_COMMAND_NOT_APPLICABLE_REASON =
  "FEM mesh commands are not applicable to an FDM structured-grid session.";

export const UNKNOWN_MESH_COMMAND_LANE_REASON =
  "Choose FEM or FDM in Study settings. If a method is already selected, review session diagnostics before building a mesh.";

/**
 * Resolve the current command lane from the session-status resource only.
 * Missing, auto, or malformed status must never fall through to FEM.
 */
export function resolveMeshCommandLane(
  discretization: unknown,
): MeshCommandLane {
  if (typeof discretization !== "string") return "unknown";
  const normalized = discretization.trim().toLowerCase();
  if (normalized === "fdm") return "fdm";
  if (normalized === "fem") return "fem";
  return "unknown";
}

function meshCommandLane(context: CommandContext): MeshCommandLane {
  const status = asRecord(resourceData(context, SESSION_STATUS_RESOURCE_KEY));
  const payload = asRecord(status?.data ?? status);
  return resolveMeshCommandLane(resolveSessionAuthoringDiscretization(payload));
}

function femMeshLaneDisabledReason(context: CommandContext): string | null {
  const lane = meshCommandLane(context);
  if (lane === "fdm") return FDM_MESH_COMMAND_NOT_APPLICABLE_REASON;
  if (lane === "unknown") return UNKNOWN_MESH_COMMAND_LANE_REASON;
  return null;
}

function femMeshCommandDisabledReason(context: CommandContext): string | null {
  const laneReason = femMeshLaneDisabledReason(context);
  if (laneReason) return laneReason;
  const status = resourceData(context, SESSION_STATUS_RESOURCE_KEY) as LiveStatusResource | null;
  const queue = resourceData(context, SIMULATION_COMMANDS_PATH) as CommandQueueStatusResource | null;
  const operation = resolveFemMeshBuildOperation(status?.capabilities?.active_lane ?? null, queue);
  return operation.enabled ? null : operation.reason;
}

export const FEM_GRID_COMMAND_NOT_APPLICABLE_REASON =
  "Build Grid is only applicable to an FDM structured-grid session.";

export const UNKNOWN_GRID_COMMAND_LANE_REASON =
  "Choose FDM in Study settings to build a structured grid. If FDM is already selected, review session diagnostics.";

function fdmGridBuildDisabledReason(context: CommandContext): string | null {
  if (!context.api) return "Control-room API is unavailable.";
  const lane = meshCommandLane(context);
  if (lane === "fem") return FEM_GRID_COMMAND_NOT_APPLICABLE_REASON;
  if (lane === "unknown") return UNKNOWN_GRID_COMMAND_LANE_REASON;
  const status = resourceData(context, SESSION_STATUS_RESOURCE_KEY) as LiveStatusResource | null;
  const queue = resourceData(context, SIMULATION_COMMANDS_PATH) as CommandQueueStatusResource | null;
  const operation = resolveFdmGridBuildOperation(status?.capabilities?.active_lane ?? null, queue);
  if (!operation.enabled) return operation.reason;
  return sceneBaseRevision(context) === null
    ? "The canonical scene revision is unavailable. Refetch the scene before building the grid."
    : null;
}

function selectedObjectId(context: Pick<CommandContext, "selection">): string | null {
  const selection = context.selection?.get();
  return selection?.ref?.type === "scene-object"
    ? selection.ref.objectId
    : selection?.objectId ?? null;
}

function selectedObjectDisabledReason(
  context: Pick<CommandContext, "selection">,
): string | null {
  return selectedObjectId(context)
    ? null
    : "Select a scene object to use this command.";
}

function isApiAvailable(context: CommandContext): boolean {
  return Boolean(context.api);
}

function disabledWithoutApi(context: CommandContext): string | null {
  return context.api ? null : "Control Room API is not available.";
}

function isCapabilityEntryDisabled(
  record: JsonRecord,
  lane: MeshCommandLane,
): boolean {
  const status = asString(record.status)?.toLowerCase();
  if (status === "unsupported") return true;

  const supported =
    record.supported ?? record.enabled ?? record.available ?? record.capable;
  if (typeof supported === "boolean" && !supported) return true;

  const fem = typeof record.fem === "boolean" ? record.fem : null;
  const fdm = typeof record.fdm === "boolean" ? record.fdm : null;
  if (lane === "fem" && fem === false) return true;
  if (lane === "fdm" && fdm === false) return true;
  if (fem === false && fdm === false) return true;

  return false;
}

export type PrimitiveDraftAuthoringKind =
  | "box"
  | "cylinder"
  | "sphere"
  | "ellipsoid"
  | "woodpile"
  | "cone"
  | "torus"
  | "polygon_prism";

export type PrimitiveDraftIdentity =
  | PrimitiveDraftAuthoringKind
  | "thin-film"
  | "polygon-prism";

export function primitiveCapabilityDisabled(
  context: CommandContext,
  primitiveKind: PrimitiveDraftAuthoringKind,
): boolean {
  const capabilities = resourceData(context, MODEL_GEOMETRY_CAPABILITIES_PATH);
  const primitiveKey = primitiveKind.toLowerCase();
  const lane = meshCommandLane(context);
  if (primitiveKind === "woodpile" && lane === "fdm") return true;
  let disabled = false;

  const visit = (value: unknown, keyHint = ""): void => {
    if (disabled || value === null || value === undefined) return;
    if (Array.isArray(value)) {
      for (const item of value) {
        visit(item, keyHint);
      }
      return;
    }

    const key = keyHint.toLowerCase();
    if (typeof value === "boolean" && key === primitiveKey) {
      disabled = !value;
      return;
    }

    const record = asRecord(value);
    if (!record) return;

    const entryId = (
      asString(record.id) ??
      asString(record.primitive) ??
      asString(record.kind) ??
      asString(record.name)
    )?.toLowerCase();
    if (entryId === primitiveKey || key === primitiveKey) {
      if (isCapabilityEntryDisabled(record, lane)) {
        disabled = true;
        return;
      }
    }

    for (const [childKey, child] of Object.entries(record)) {
      if (childKey.toLowerCase() === "csg_capabilities") continue;
      visit(child, childKey);
    }
  };

  visit(capabilities);
  return disabled;
}

export function csgCapabilityDisabled(
  context: CommandContext,
  op: "union" | "difference" | "intersection" | string,
): boolean {
  const capabilities = resourceData(context, MODEL_GEOMETRY_CAPABILITIES_PATH);
  const opKey = op.toLowerCase();
  const lane = meshCommandLane(context);
  let disabled = false;

  const visit = (value: unknown, keyHint = ""): void => {
    if (disabled || value === null || value === undefined) return;
    if (Array.isArray(value)) {
      for (const item of value) {
        visit(item, keyHint);
      }
      return;
    }

    const key = keyHint.toLowerCase();
    if (typeof value === "boolean" && key === opKey) {
      disabled = !value;
      return;
    }

    const record = asRecord(value);
    if (!record) return;

    const entryOp = (
      asString(record.op) ??
      asString(record.id) ??
      asString(record.kind)
    )?.toLowerCase();
    if (entryOp === opKey || key === opKey) {
      if (isCapabilityEntryDisabled(record, lane)) {
        disabled = true;
        return;
      }
    }

    for (const [childKey, child] of Object.entries(record)) {
      if (childKey.toLowerCase() === "primitive_capabilities") continue;
      visit(child, childKey);
    }
  };

  visit(capabilities);
  return disabled;
}

function primitiveCapabilityDisabledReason(
  primitiveKind: PrimitiveDraftAuthoringKind,
): string {
  if (primitiveKind === "woodpile") return "Woodpile requires an FEM study with OCC support.";
  return `Backend does not expose ${primitiveKind} geometry authoring.`;
}

function recordTargetsObject(record: JsonRecord, objectId: string): boolean {
  const target =
    asString(record.object_id) ??
    asString(record.objectId) ??
    asString(record.target_id) ??
    asString(record.targetId);
  return !target || target === objectId || target === `object:${objectId}`;
}

function recordHasMessage(record: JsonRecord): boolean {
  return Boolean(
    asString(record.message) ??
      asString(record.error) ??
      asString(record.reason) ??
      asString(record.detail),
  );
}

function hasObjectValidationBlocker(
  context: CommandContext,
  objectId: string,
): boolean {
  const validation = resourceData(context, MODEL_GEOMETRY_VALIDATION_PATH);

  const visit = (value: unknown, keyHint = ""): boolean => {
    if (Array.isArray(value)) return value.some((entry) => visit(entry, keyHint));
    const record = asRecord(value);
    if (!record) return false;

    const severity = asString(record.severity)?.toLowerCase();
    const status = asString(record.status)?.toLowerCase();
    const key = keyHint.toLowerCase();
    const blocking =
      record.blocking === true ||
      key.includes("block") ||
      key.includes("error") ||
      severity === "error" ||
      severity === "fatal" ||
      status === "blocked" ||
      status === "invalid";
    if (
      blocking &&
      recordTargetsObject(record, objectId) &&
      recordHasMessage(record)
    ) {
      return true;
    }

    return Object.entries(record).some(([childKey, child]) =>
      visit(child, childKey),
    );
  };

  return visit(validation);
}

function isObjectMeshBuildRunning(
  context: CommandContext,
  objectId: string,
): boolean {
  if (context.api && currentMeshOperation(context)) return false;
  const activeBuild = resourceData(context, MESHING_BUILDS_CURRENT_PATH);
  const runningStatuses = new Set(["building", "pending", "queued", "running"]);

  const visit = (value: unknown): boolean => {
    if (Array.isArray(value)) return value.some(visit);
    const record = asRecord(value);
    if (!record) return false;

    const status = asString(record.status)?.toLowerCase();
    const targetKind =
      asString(asRecord(record.mesh_target)?.kind) ??
      asString(asRecord(record.target)?.kind) ??
      asString(record.kind);
    const targetObject =
      asString(record.object_id) ??
      asString(record.objectId) ??
      asString(asRecord(record.mesh_target)?.object_id) ??
      asString(asRecord(record.target)?.object_id);
    if (
      runningStatuses.has(status ?? "") &&
      targetKind === "object_mesh" &&
      targetObject === objectId
    ) {
      return true;
    }

    return Object.values(record).some(visit);
  };

  return visit(activeBuild);
}

function isSharedDomainMeshBuildRunning(context: CommandContext): boolean {
  if (context.api && currentMeshOperation(context)) return false;
  const activeBuild = resourceData(context, MESHING_BUILDS_CURRENT_PATH);
  const runningStatuses = new Set(["building", "pending", "queued", "running"]);

  const visit = (value: unknown): boolean => {
    if (Array.isArray(value)) return value.some(visit);
    const record = asRecord(value);
    if (!record) return false;

    const status = asString(record.status)?.toLowerCase();
    const targetKind =
      asString(asRecord(record.mesh_target)?.kind) ??
      asString(asRecord(record.target)?.kind) ??
      asString(record.kind);
    if (
      runningStatuses.has(status ?? "") &&
      (targetKind === "study_domain" || targetKind === "shared_domain")
    ) {
      return true;
    }

    return Object.values(record).some(visit);
  };

  return visit(activeBuild);
}

function selectedObjectMeshDisabledReason(context: CommandContext): string | null {
  const laneReason = femMeshCommandDisabledReason(context);
  if (laneReason) return laneReason;
  const capabilityReason = meshCapabilityDisabledReason(context, "fem");
  if (capabilityReason) return capabilityReason;
  const objectId = selectedObjectId(context);
  if (!objectId) return "Select a scene object to use this command.";
  if (hasObjectValidationBlocker(context, objectId)) {
    return "Resolve geometry validation blockers before building this mesh.";
  }
  if (isObjectMeshBuildRunning(context, objectId)) {
    return "A mesh build is already running for this object.";
  }
  return null;
}

function meshCapabilityDisabledReason(
  context: CommandContext,
  capability: "fem",
): string | null {
  const laneReason = femMeshCommandDisabledReason(context);
  if (laneReason) return laneReason;
  if (!context.resourceData || !(MESHING_CAPABILITIES_PATH in context.resourceData)) {
    return null;
  }
  const option = resolveMeshEditorCapabilities(
    context.resourceData[MESHING_CAPABILITIES_PATH] as MeshCapabilitiesResource | null,
  ).option(capability);
  return meshEditorCapabilityBlocks(option) ? option.reason : null;
}

function selectedObjectTarget(
  selection: Selection | null | undefined,
): VisualizationTargetRef | null {
  const objectId =
    selection?.ref?.type === "scene-object"
      ? selection.ref.objectId
      : selection?.objectId;
  if (!objectId) return null;

  return {
    id: objectId,
    kind: "object",
    label: selection?.label,
  };
}

function invalidateSceneAuthoringResources(
  context: CommandContext,
  sceneRevision: number,
): void {
  if (context.resources) {
    invalidateAuthoringMutationDependents(
      context.resources,
      "geometry",
      sceneRevision,
    );
  }
}

function objectResourceKey(path: string, objectId: string): string {
  return path.replace("{object_id}", encodeURIComponent(objectId));
}

function invalidateAllMeshRebuildResources(
  context: CommandContext,
  revision: string | number,
  completionToken: string,
): void {
  // MO-6b: pass opaque `completionToken` (not bare numeric `mesh_revision`) to
  // all mesh-derived resources so command-completion invalidation is never
  // dropped by `isOlderNumericRevision` when `mesh_build_revision > mesh_revision`
  // and never collides with a cached `snapshot.revision`.
  context.resources?.invalidate(SIMULATION_COMMANDS_PATH, completionToken);
  context.resources?.invalidate(SESSION_STATUS_RESOURCE_KEY, completionToken);
  context.resources?.invalidate(MESHING_BUILDS_PATH, completionToken);
  context.resources?.invalidate(MESHING_BUILDS_CURRENT_PATH, completionToken);
  context.resources?.invalidate(MESHING_BUILDS_LATEST_SUCCESSFUL_PATH, completionToken);
  context.resources?.invalidate(MESHING_SUMMARY_PATH, completionToken);
  context.resources?.invalidate(MESHING_SEMANTICS_PATH, completionToken);
  context.resources?.invalidate(MESHING_SHARED_DOMAIN_MANIFEST_PATH, completionToken);
  context.resources?.invalidate(MESHING_SHARED_DOMAIN_REPORT_PATH, completionToken);
  context.resources?.invalidate(MESHING_SHARED_DOMAIN_QUALITY_PATH, completionToken);
  context.resources?.invalidate(MESHING_SHARED_DOMAIN_QUALITY_DATA_PATH, completionToken);
  context.resources?.invalidate(MESHING_SHARED_DOMAIN_QUALITY_GATES_PATH, completionToken);
  context.resources?.invalidate(
    MESHING_SHARED_DOMAIN_REALIZED_SIZE_FIELDS_PATH,
    completionToken,
  );
  context.resources?.invalidate(MESHING_UNIVERSE_POLICY_PATH, completionToken);
  context.resources?.invalidate(MESHING_UNIVERSE_QUALITY_PATH, completionToken);
  context.resources?.invalidate(MESHING_UNIVERSE_REPORT_PATH, completionToken);
  context.resources?.invalidate(MODEL_READINESS_PATH, completionToken);
  context.resources?.invalidate(MODEL_GEOMETRY_VALIDATION_PATH, completionToken);
  context.resources?.invalidate(MODEL_GEOMETRY_DIAGNOSTICS_PATH, completionToken);
  context.resources?.invalidate(SIMULATION_PREPARATION_PATH, `mesh:${revision}`);
  context.resources?.invalidate(DATA_DOMAIN_META_PATH, completionToken);
  context.resources?.invalidate(DATA_DOMAIN_TOPOLOGY_PATH, completionToken);
  context.resources?.invalidate(DATA_MESH_REGION_MEMBERSHIPS_PATH, completionToken);
  context.resources?.invalidatePrefix?.(
    `${DATA_MESH_REGION_MEMBERSHIP_PATH}:`,
    completionToken,
  );
  context.resources?.invalidate(DATA_FIELDS_PATH, completionToken);
  context.resources?.invalidate(DATA_QUANTITIES_PATH, completionToken);
  context.resources?.invalidate(VISUALIZATION_STATE_PATH, completionToken);
  // Use an opaque token so MODEL_SCENE_PATH always refetches cleared mesh:dirty tags
  // even when scene_revision is numerically larger than mesh_revision.
  context.resources?.invalidate(MODEL_SCENE_PATH, completionToken);
}

function invalidateObjectMeshResources(
  context: CommandContext,
  objectId: string,
  revision: string | number,
  commandId: string,
): void {
  const completionToken = `object-mesh-completion:${commandId}:${objectId}:${revision}`;
  invalidateAllMeshRebuildResources(context, revision, completionToken);
  context.resources?.invalidate(
    objectResourceKey(MESHING_OBJECT_TOPOLOGY_PATH, objectId),
    completionToken,
  );
  context.resources?.invalidate(
    objectResourceKey(MESHING_OBJECT_REPORT_PATH, objectId),
    completionToken,
  );
  context.resources?.invalidate(
    objectResourceKey(MESHING_OBJECT_QUALITY_PATH, objectId),
    completionToken,
  );
}

function invalidateSharedDomainMeshResources(
  context: CommandContext,
  revision: string | number,
  commandId: string,
): void {
  const completionToken = `mesh-completion:${commandId}:${revision}`;
  invalidateAllMeshRebuildResources(context, revision, completionToken);
}

function currentMeshRevision(context: CommandContext): number | null {
  const status = asRecord(resourceData(context, SESSION_STATUS_RESOURCE_KEY));
  const resources = asRecord(status?.resources);
  return typeof resources?.mesh_revision === "number"
    ? resources.mesh_revision
    : null;
}

function authoritativeMeshCommandRevision(detail: CommandDetailResource): number {
  const matching = detail.resource_invalidations?.find((entry) => {
    const key = entry.resource_key;
    return key === "meshing/shared-domain/manifest" || key === "data/domain/topology" ||
      (key.startsWith("meshing/objects/") && key.endsWith("/topology"));
  });
  return matching?.revision ?? 0;
}

let meshCancelInvalidationSeq = 0;

function invalidateMeshBuildStatus(context: CommandContext, revision: string | number): void {
  const statusToken = `mesh-status:${revision}`;
  context.resources?.invalidate(SIMULATION_COMMANDS_PATH, statusToken);
  context.resources?.invalidate(MESHING_BUILDS_PATH, revision);
  context.resources?.invalidate(MESHING_BUILDS_CURRENT_PATH, revision);
  context.resources?.invalidate(MODEL_READINESS_PATH, revision);
}

function focusOperations(context: CommandContext): void {
  context.layout?.setPanelVisible("bottom", true);
  context.layout?.setFocusedSlot("panel-bottom");
  context.bus?.emit("footer:tab-requested", {
    reason: "mesh-build",
    tab: "operations",
  });
}

function emitMeshBuildSubmitted(
  context: CommandContext,
  payload: {
    commandId: string;
    requestId?: string;
    objectId?: string;
    reason: string;
    targetKind: "object_mesh" | "study_domain";
  },
): void {
  context.bus?.emit("mesh:build-submitted", payload);
  focusOperations(context);
}

type MeshBuildRequest = Extract<StructuredCommandRequest, { kind: "mesh_build" }>;
type FdmGridRefreshRequest = Extract<StructuredCommandRequest, { kind: "fdm_grid_refresh" }>;
type ObservableMeshCommandKind = "mesh_build" | "fdm_grid_refresh";
type MeshCommandApi = NonNullable<CommandContext["api"]>["commands"];
interface MeshBuildOperation {
  announced: boolean;
  baseMeshRevision: number | null;
  commandId?: string;
  commandKind: ObservableMeshCommandKind;
  key: string;
  objectId?: string;
  observationPaused: boolean;
  promise?: Promise<CommandResult>;
  reason: string;
  requestId?: string;
  scopeKey: string | null;
  submitted: boolean;
}

// Retain accepted intents by session so a switched session cannot inherit their lock or observer.
const meshBuildOperations = new WeakMap<MeshCommandApi, Map<string | null, MeshBuildOperation>>();

function currentMeshOperation(context: CommandContext): MeshBuildOperation | undefined {
  return context.api && meshBuildOperations.get(context.api.commands)?.get(context.sessionScopeKey ?? null);
}

function retainMeshOperation(api: MeshCommandApi, operation: MeshBuildOperation): void {
  let byScope = meshBuildOperations.get(api);
  if (!byScope) {
    byScope = new Map();
    meshBuildOperations.set(api, byScope);
  }
  byScope.set(operation.scopeKey, operation);
}

function releaseMeshOperation(api: MeshCommandApi, operation: MeshBuildOperation): void {
  const byScope = meshBuildOperations.get(api);
  if (byScope?.get(operation.scopeKey) !== operation) return;
  byScope.delete(operation.scopeKey);
  if (byScope.size === 0) meshBuildOperations.delete(api);
}

function meshCommandKindMatches(actual: string, expected: ObservableMeshCommandKind): boolean {
  return actual === expected || (expected === "mesh_build" && actual === "remesh");
}

async function reconcileMeshSubmission(
  api: MeshCommandApi,
  operation: MeshBuildOperation,
): Promise<string | undefined> {
  const requestOptions = operation.scopeKey ? { sessionScopeKey: operation.scopeKey } : undefined;
  const queue = requestOptions ? await api.list(requestOptions) : await api.list();
  const candidates = queue.commands.filter((entry) =>
    meshCommandKindMatches(entry.kind, operation.commandKind),
  )
    .sort((left, right) => right.seq - left.seq);
  for (const entry of candidates) {
    const detail = requestOptions
      ? await api.detail(entry.command_id, requestOptions)
      : await api.detail(entry.command_id);
    if (detail.command_id === entry.command_id && detail.client_intent_id === operation.requestId) {
      return detail.command_id;
    }
  }
  return undefined;
}

async function observeMeshBuildOperation(
  context: CommandContext,
  operation: MeshBuildOperation,
): Promise<CommandResult> {
  const api = context.api!.commands;
  const obsolete = obsoleteSessionResult(context);
  if (obsolete) return obsolete;
  if (!operation.commandId) {
    try {
      operation.commandId = await reconcileMeshSubmission(api, operation);
    } catch {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const result: CommandResult = {
        message: "Mesh submission acknowledgement was lost. Reconnect to check the existing intent; no duplicate build was submitted.",
        observation: "disconnected", status: "pending",
      };
      context.bus?.emit("mesh:build-observed", { ...result, requestId: operation.requestId });
      return result;
    }
    const obsolete = obsoleteSessionResult(context);
    if (obsolete) return obsolete;
    if (!operation.commandId) {
      const result: CommandResult = {
        message: "Mesh submission is unconfirmed. Check the command history before retrying; no duplicate build was submitted.",
        observation: "publication-unconfirmed", status: "pending",
      };
      context.bus?.emit("mesh:build-observed", { ...result, requestId: operation.requestId });
      return result;
    }
  }

  const commandId = operation.commandId;
  const objectId = operation.objectId;
  if (!operation.announced) {
    invalidateMeshBuildStatus(context, commandId);
    emitMeshBuildSubmitted(context, {
      commandId, objectId, requestId: operation.requestId,
      reason: operation.reason,
      targetKind: objectId ? "object_mesh" : "study_domain",
    });
    operation.announced = true;
  }
  const requestOptions: RequestOptions | undefined = operation.scopeKey || context.signal
    ? {
        ...(operation.scopeKey ? { sessionScopeKey: operation.scopeKey } : {}),
        ...(context.signal ? { signal: context.signal } : {}),
      }
    : undefined;
  const terminal = await awaitMeshCommandTerminal(api, commandId, {
    baseMeshRevision: operation.baseMeshRevision,
    isCurrentSessionScope: context.isCurrentSessionScope,
    // FDM sizing assigns the mesh revision before materialization. The terminal
    // command still has to attest publication at that revision or a later one.
    // The compound command separately checks which build owns the published domain.
    allowSameMeshRevision: operation.commandKind === "fdm_grid_refresh" || Boolean(context.meshBuildPin),
    requestOptions,
    // A repeat build of the same mesh can advance only the build history.
    // Require a matching owner and original scene before accepting that case.
    confirmSameMeshRevision: async (detail, revision) => {
      const pin = detail.precondition;
      if (!operation.scopeKey || operation.objectId || detail.mesh_target?.kind !== "study_domain" ||
          pin?.mesh_revision !== revision || pin.scene_revision == null ||
          detail.completion_status !== "completed") return false;
      const { provenance } = await context.api!.meshing.builds.current(requestOptions);
      return !!provenance?.build_id && provenance.command_id === commandId &&
        provenance.mesh_revision === revision && provenance.source_scene_revision === pin.scene_revision;
    },
  });
  const obsoleteAfterPoll = obsoleteSessionResult(context);
  if (obsoleteAfterPoll) return obsoleteAfterPoll;
  let meshRevision: number | undefined;
  if (terminal.status === "completed") {
    meshRevision = authoritativeMeshCommandRevision(terminal.detail);
    if (objectId) invalidateObjectMeshResources(context, objectId, meshRevision, commandId);
    else invalidateSharedDomainMeshResources(context, meshRevision, commandId);
  } else if (terminal.detail) {
    invalidateMeshBuildStatus(context, terminal.detail.seq);
    if (terminal.status === "failed" || terminal.status === "cancelled") {
      context.resources?.invalidate(
        SESSION_STATUS_RESOURCE_KEY,
        `mesh-terminal:${commandId}:${terminal.detail.seq}`,
      );
    }
  }
  const result: CommandResult = {
    commandId,
    ...(terminal.message ? { message: terminal.message } : {}),
    ...(terminal.status === "pending" ? { observation: terminal.observation } : {}),
    status: terminal.status,
  };
  context.bus?.emit("mesh:build-observed", { ...result, meshRevision, requestId: operation.requestId });

  return result;
}

function trackMeshBuildOperation(
  context: CommandContext,
  operation: MeshBuildOperation,
  work: () => Promise<CommandResult>,
): Promise<CommandResult> {
  const api = context.api!.commands;
  operation.promise = work().catch((error: unknown): CommandResult => {
    if (!operation.submitted) {
      releaseMeshOperation(api, operation);
      throw error;
    }
    const obsolete = obsoleteSessionResult(context);
    if (obsolete) return obsolete;
    const result: CommandResult = {
      commandId: operation.commandId,
      message: error instanceof Error ? error.message : "Mesh observation was interrupted.",
      observation: "disconnected", status: "pending",
    };
    context.bus?.emit("mesh:build-observed", { ...result, requestId: operation.requestId });
    return result;
  }).then((result) => {
    const obsolete = obsoleteSessionResult(context);
    operation.observationPaused = result.status === "pending" || (operation.submitted && Boolean(obsolete));
    if (result.status !== "pending" && (!obsolete || !operation.submitted)) releaseMeshOperation(api, operation);
    return context.meshBuildPin && operation.submitted
      ? { ...result, clientIntentId: operation.requestId, clientIntentKind: operation.commandKind }
      : result;
  }).finally(() => { operation.promise = undefined; });
  return operation.promise;
}

/** Resume only the retained command identity or client intent; never confirm or submit another build. */
export function resumeMeshBuildObservation(context: CommandContext, expectedIntent?: string): Promise<CommandResult> {
  const operation = currentMeshOperation(context);
  if (expectedIntent && operation?.requestId !== expectedIntent) {
    return Promise.resolve({ message: "The requested mesh intent is no longer observed here.", status: "cancelled" });
  }
  if (!operation) return Promise.resolve({ message: "No mesh command observation is available to resume.", status: "cancelled" });
  return operation.promise ?? trackMeshBuildOperation(context, operation, () => observeMeshBuildOperation(context, operation));
}

function requestMeshObservation(context: CommandContext, operation: MeshBuildOperation): void {
  context.bus?.emit("mesh:build-observation-requested", {
    commandId: operation.commandId!,
    requestId: operation.requestId!,
    objectId: operation.objectId,
    targetKind: operation.objectId ? "object_mesh" : "study_domain",
  });
}

/** Rehydrate a mesh observation from its authoritative command resource after reload. */
export async function restoreMeshBuildObservation(
  context: CommandContext,
  commandId: string,
): Promise<CommandResult> {
  const api = context.api?.commands;
  if (!api) return { message: "Control-room API is unavailable.", status: "cancelled" };
  const obsolete = obsoleteSessionResult(context);
  if (obsolete) return obsolete;
  const resumeExisting = (operation: MeshBuildOperation): Promise<CommandResult> => {
    if (operation.commandId !== commandId) return Promise.resolve({
      message: "Another mesh command observation is active. Resolve it before opening this command.",
      status: "failed",
    });
    requestMeshObservation(context, operation);
    return resumeMeshBuildObservation(context);
  };
  const existing = currentMeshOperation(context);
  if (existing) return resumeExisting(existing);
  let detail: CommandDetailResource;
  try {
    const requestOptions = sessionRequestOptions(context);
    detail = requestOptions ? await api.detail(commandId, requestOptions) : await api.detail(commandId);
  } catch {
    const obsolete = obsoleteSessionResult(context);
    if (obsolete) return obsolete;
    return { commandId, message: "Mesh command details are unavailable. Reconnect and observe this command again.",
      observation: "disconnected", status: "pending" };
  }
  const obsoleteAfterDetail = obsoleteSessionResult(context);
  if (obsoleteAfterDetail) return obsoleteAfterDetail;
  const commandKind = detail.kind === "fdm_grid_refresh" ? "fdm_grid_refresh" : "mesh_build";
  const validTarget = commandKind === "fdm_grid_refresh" || Boolean(detail.mesh_target);
  if (
    detail.command_id !== commandId ||
    !meshCommandKindMatches(detail.kind, commandKind) ||
    !validTarget
  ) {
    return { commandId, message: "The requested resource does not identify a mesh build with a target.", status: "failed" };
  }
  const concurrent = currentMeshOperation(context);
  if (concurrent) return resumeExisting(concurrent);
  const operation: MeshBuildOperation = {
    announced: true,
    baseMeshRevision: null,
    commandId,
    commandKind,
    key: "restored:" + commandId,
    objectId: detail.mesh_target?.kind === "object_mesh" ? detail.mesh_target.object_id : undefined,
    observationPaused: true,
    reason: detail.mesh_reason ?? detail.reason ?? "mesh-observation",
    requestId: detail.client_intent_id ?? "mesh-observe:" + commandId,
    scopeKey: context.sessionScopeKey ?? null,
    submitted: true,
  };
  retainMeshOperation(api, operation);
  requestMeshObservation(context, operation);
  return resumeMeshBuildObservation(context);
}

function meshSubmissionRejection(
  context: CommandContext,
  operation: MeshBuildOperation,
  error: unknown,
): CommandResult | null {
  if (!(error instanceof ControlRoomApiError) || error.status < 400 || error.status >= 500 || error.status === 408) {
    return null;
  }
  const result: CommandResult = { message: error.message, status: "failed" };
  context.bus?.emit("mesh:build-observed", { ...result, requestId: operation.requestId });
  return result;
}
function meshBuildPinChanged(context: CommandContext, requestId: string, quality = false): CommandResult {
  const result = {
    status: "failed" as const,
    message: quality
      ? "The mesh changed before confirmation. Reopen Quality Gates to refresh the ranking."
      : "The scene or mesh changed before confirming Build + Study. Review the current model and try again.",
  };
  context.bus?.emit("mesh:build-observed", { ...result, requestId });
  return result;
}

function rejectCompoundMeshBuildDraft(context: CommandContext, requestId: string): CommandResult | null {
  if (!context.meshBuildPin) return null;
  const message = studyComputeDraftBlockedReason(context);
  if (!message) return null;
  const result = { message, status: "failed" as const };
  context.bus?.emit("mesh:build-observed", { ...result, requestId });
  return result;
}

function meshPreconditionAfterConfirmation(
  context: CommandContext,
  confirmed: RuntimeCommandPrecondition | undefined,
): RuntimeCommandPrecondition | undefined | false {
  const pin = context.meshBuildPin;
  if (!pin) return confirmed;
  if (confirmed && (confirmed.scene_revision !== pin.scene_revision ||
      confirmed.mesh_revision !== pin.mesh_revision)) return false;
  return { ...confirmed, ...pin };
}

function runMeshBuildOperation(
  context: CommandContext,
  registryCommandId: MeshBuildConfirmCommandId,
  request: MeshBuildRequest,
): Promise<CommandResult> {
  const api = context.api!.commands;
  const status = asRecord(resourceData(context, SESSION_STATUS_RESOURCE_KEY));
  const sceneRevision = asRecord(status?.resources)?.scene_revision ?? sceneBaseRevision(context);
  const key = JSON.stringify({ scene_revision: sceneRevision, mesh_options: request.mesh_options ?? null, mesh_target: request.mesh_target, compound: context.meshBuildPin });
  const previous = currentMeshOperation(context);
  if (previous) {
    if (previous.key === key && !previous.observationPaused && previous.promise) return previous.promise;
    return Promise.resolve({
      commandId: previous.commandId,
      message: "An existing mesh build remains active. Observe it before starting another build or configuration.",
      observation: "waiting", status: "pending",
    });
  }
  const operation: MeshBuildOperation = {
    announced: false, baseMeshRevision: currentMeshRevision(context), key,
    commandKind: "mesh_build",
    objectId: request.mesh_target?.kind === "object_mesh" ? request.mesh_target.object_id : undefined,
    observationPaused: false, reason: request.mesh_reason ?? "mesh-build",
    scopeKey: context.sessionScopeKey ?? null, submitted: false,
  };
  retainMeshOperation(api, operation);
  return trackMeshBuildOperation(context, operation, async () => {
    const confirmation = await awaitMeshBuildConfirmation(context, registryCommandId, {
      ...asRecord(context.input), ...request,
    });
    operation.requestId = confirmation.requestId;
    const obsoleteAfterConfirmation = obsoleteSessionResult(context);
    if (obsoleteAfterConfirmation) return obsoleteAfterConfirmation;
    if (!confirmation.confirmed) return { status: "cancelled" };
    if (registryCommandId === "mesh.refine-worst-quality-element" &&
        (!qualityRefinementMeshOptions(context) ||
         (operation.baseMeshRevision != null && confirmation.precondition?.mesh_revision != null &&
          operation.baseMeshRevision !== confirmation.precondition.mesh_revision))) {
      return meshBuildPinChanged(context, confirmation.requestId, true);
    }
    const draftBlocked = rejectCompoundMeshBuildDraft(context, confirmation.requestId);
    if (draftBlocked) return draftBlocked;
    const precondition = meshPreconditionAfterConfirmation(context, confirmation.precondition);
    if (precondition === false) return meshBuildPinChanged(context, confirmation.requestId);
    operation.baseMeshRevision = precondition?.mesh_revision ?? operation.baseMeshRevision;
    operation.submitted = true;
    try {
      const meshRequest = {
        ...request,
        client_intent_id: operation.requestId,
        ...(precondition ? { precondition } : {}),
      };
      const requestOptions = sessionRequestOptions(context);
      const response = requestOptions
        ? await api.submit(meshRequest, requestOptions)
        : await api.submit(meshRequest);
      const obsoleteAfterSubmission = obsoleteSessionResult(context);
      if (obsoleteAfterSubmission) {
        operation.commandId = response.accepted ? response.command_id : undefined;
        return obsoleteAfterSubmission;
      }
      context.resources?.invalidate(
        SIMULATION_COMMANDS_PATH,
        response.command_id,
      );
      if (!response.accepted) {
        const result: CommandResult = {
          commandId: response.command_id,
          message: response.error ?? "Mesh build rejected.", status: "failed",
        };
        context.bus?.emit("mesh:build-observed", { ...result, requestId: operation.requestId });
        return result;
      }
      operation.commandId = response.command_id;
    } catch (error) {
      const obsoleteAfterSubmission = obsoleteSessionResult(context);
      if (obsoleteAfterSubmission) return obsoleteAfterSubmission;
      const rejection = meshSubmissionRejection(context, operation, error);
      if (rejection) return rejection;
      // A lost POST response cannot prove rejection. Reconcile by intent before any further action.
    }
    return observeMeshBuildOperation(context, operation);
  });
}

let fdmGridRefreshSequence = 0;

/** Submit and observe one atomic FDM grid refresh through its terminal command resource. */
export function runFdmGridRefreshOperation(
  context: CommandContext,
  request: FdmGridRefreshRequest,
  confirmationRequestId?: string,
): Promise<CommandResult> {
  const api = context.api?.commands;
  if (!api) {
    return Promise.resolve({
      message: "Control-room API is unavailable.",
      status: "cancelled",
    });
  }
  const key = JSON.stringify({
    kind: request.kind,
    precondition: request.precondition ?? null,
    reason: request.reason ?? null,
    compound: context.meshBuildPin,
  });
  const previous = currentMeshOperation(context);
  if (previous) {
    if (previous.key === key && !previous.observationPaused && previous.promise) {
      return previous.promise;
    }
    return Promise.resolve({
      commandId: previous.commandId,
      message: "An existing mesh operation remains active. Observe it before starting another grid refresh.",
      observation: "waiting",
      status: "pending",
    });
  }

  const requestId = confirmationRequestId ??
    `fdm-grid-refresh-${Date.now()}-${++fdmGridRefreshSequence}`;
  const operation: MeshBuildOperation = {
    announced: false,
    baseMeshRevision: request.precondition?.mesh_revision ?? currentMeshRevision(context),
    commandKind: "fdm_grid_refresh",
    key,
    observationPaused: false,
    reason: request.reason ?? "fdm-grid-refresh",
    requestId,
    scopeKey: context.sessionScopeKey ?? null,
    submitted: true,
  };
  retainMeshOperation(api, operation);
  return trackMeshBuildOperation(context, operation, async () => {
    const obsoleteBeforeSubmission = obsoleteSessionResult(context);
    if (obsoleteBeforeSubmission) {
      operation.submitted = false;
      return obsoleteBeforeSubmission;
    }
    try {
      const gridRequest = { ...request, client_intent_id: requestId };
      const requestOptions = sessionRequestOptions(context);
      const response = requestOptions
        ? await api.submit(gridRequest, requestOptions)
        : await api.submit(gridRequest);
      const obsoleteAfterSubmission = obsoleteSessionResult(context);
      if (obsoleteAfterSubmission) {
        operation.commandId = response.accepted ? response.command_id : undefined;
        return obsoleteAfterSubmission;
      }
      context.resources?.invalidate(
        SIMULATION_COMMANDS_PATH,
        response.command_id,
      );
      if (!response.accepted) {
        const result: CommandResult = {
          commandId: response.command_id,
          message: response.error ?? "FDM grid refresh was rejected.",
          status: "failed",
        };
        context.bus?.emit("mesh:build-observed", { ...result, requestId });
        return result;
      }
      operation.commandId = response.command_id;
    } catch (error) {
      const obsoleteAfterSubmission = obsoleteSessionResult(context);
      if (obsoleteAfterSubmission) return obsoleteAfterSubmission;
      const rejection = meshSubmissionRejection(context, operation, error);
      if (rejection) return rejection;
      // Reconcile a possibly accepted command by client intent before allowing a retry.
    }
    return observeMeshBuildOperation(context, operation);
  });
}

function jsonValue(value: unknown): JsonValue | undefined {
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
      const converted = jsonValue(item);
      if (converted !== undefined) items.push(converted);
    }
    return items;
  }
  const record = asRecord(value);
  if (!record) return undefined;
  const object: JsonObject = {};
  for (const [key, entry] of Object.entries(record)) {
    const converted = jsonValue(entry);
    if (converted !== undefined) object[key] = converted;
  }
  return object;
}

function jsonObject(value: unknown): JsonObject | null {
  const converted = jsonValue(value);
  return asRecord(converted) ? (converted as JsonObject) : null;
}

function qualityRefinementMeshOptions(context: CommandContext): JsonObject | null {
  const options = jsonObject(asRecord(context.input)?.meshOptions);
  return matchesQualityRefinementGeneration(
    options,
    resourceData(context, SESSION_STATUS_RESOURCE_KEY),
    resourceData(context, MESHING_SHARED_DOMAIN_MANIFEST_PATH),
  ) ? options : null;
}

function openPrimitiveDraft(
  context: CommandContext,
  primitiveKind: PrimitiveDraftAuthoringKind,
  draftIdentity: PrimitiveDraftIdentity = primitiveKind,
): void {
  context.layout?.setActiveViewportMainModule("viewport-3d");
  context.layout?.setActiveTab("geometry");
  context.layout?.setPanelVisible("left", true);
  context.layout?.setPanelVisible("right", true);
  context.bus?.emit("explorer:tab-requested", {
    source: "explorer",
    tab: "model",
  });
  context.selection?.set(
    {
      kind: "builder.primitive",
      label: uniqueObjectName(
        primitiveDraftBaseName(`geometry:draft:${draftIdentity}`),
        resourceData(context, MODEL_SCENE_PATH),
      ),
      nodeId: `geometry:draft:${draftIdentity}`,
      objectId: null,
      ref: null,
    },
    "geometry-authoring",
  );
}

function primitiveKindFromDraftSelection(
  selection: Selection | null | undefined,
): PrimitiveDraftAuthoringKind {
  const suffix = selection?.nodeId?.split(":").at(-1);
  if (
    suffix === "cylinder" ||
    suffix === "sphere" ||
    suffix === "ellipsoid" ||
    suffix === "woodpile" ||
    suffix === "cone" ||
    suffix === "torus"
  ) {
    return suffix;
  }
  if (suffix === "polygon-prism" || suffix === "polygon_prism") {
    return "polygon_prism";
  }
  return "box";
}

function sceneObjects(scene: unknown): JsonObject[] {
  const objects = asRecord(scene)?.objects;
  return Array.isArray(objects)
    ? objects.filter((object): object is JsonObject =>
        Boolean(object && typeof object === "object" && !Array.isArray(object)),
      )
    : [];
}

function defaultPrimitiveGeometry(
  primitiveKind: PrimitiveDraftAuthoringKind,
): JsonObject {
  if (primitiveKind === "cylinder") {
    const geometryParams: JsonObject = { height: 1e-8, radius: 5e-8 };
    return {
      geometry_kind: "Cylinder",
      geometry_params: geometryParams,
    };
  }
  if (primitiveKind === "sphere") {
    const geometryParams: JsonObject = { radius: 5e-8 };
    return {
      geometry_kind: "Sphere",
      geometry_params: geometryParams,
    };
  }
  if (primitiveKind === "woodpile") {
    return { geometry_kind: "Woodpile", geometry_params: { ...DEFAULT_WOODPILE } };
  }
  if (primitiveKind === "ellipsoid") {
    const geometryParams: JsonObject = { radii: [6e-8, 4e-8, 2e-8] };
    return {
      geometry_kind: "Ellipsoid",
      geometry_params: geometryParams,
    };
  }
  if (primitiveKind === "cone") {
    const geometryParams: JsonObject = {
      axis: [0, 0, 1],
      height: 4e-8,
      radius_bottom: 4e-8,
      radius_top: 1.5e-8,
    };
    return {
      geometry_kind: "Cone",
      geometry_params: geometryParams,
    };
  }
  if (primitiveKind === "torus") {
    const geometryParams: JsonObject = {
      axis: [0, 0, 1],
      major_radius: 5e-8,
      minor_radius: 1.5e-8,
    };
    return {
      geometry_kind: "Torus",
      geometry_params: geometryParams,
    };
  }
  if (primitiveKind === "polygon_prism") {
    const geometryParams: JsonObject = {
      thickness: 1e-8,
      vertices_xy: [
        [-5e-8, -3e-8],
        [5e-8, -3e-8],
        [6e-8, 2e-8],
        [0, 5e-8],
        [-6e-8, 2e-8],
      ],
    };
    return {
      geometry_kind: "PolygonPrism",
      geometry_params: geometryParams,
    };
  }
  const geometryParams: JsonObject = { size: [1e-7, 1e-7, 1e-8] };
  return {
    geometry_kind: "Box",
    geometry_params: geometryParams,
  };
}

function draftObjectId(primitiveKind: string): string {
  return `${primitiveKind}-${Date.now().toString(36)}`;
}

function defaultMicrostripAntennaObject(objectId: string): JsonObject {
  return {
    geometry: {
      geometry_kind: "MicrostripAntennaLayout",
      geometry_params: {
        length_m: 1e-6,
        thickness_m: 10e-9,
        conductivity_s_per_m: 5.8e7,
        stations: [
          { s: 0, signal_width_m: 50e-9 },
          { s: 1, signal_width_m: 50e-9 },
        ],
        transform: {
          rotation_matrix: [[0, -1, 0], [1, 0, 0], [0, 0, 1]],
          translation_m: [0, -0.5e-6, 0],
        },
        return_width_m: 500e-9,
        return_offset_m: 30e-9,
        conductors: [
          { id: "signal", kind: "signal" },
          { id: "return", kind: "return" },
        ],
        terminal_faces: {
          signal: { inlet: "local_u_min", outlet: "local_u_max" },
          return: { inlet: "local_u_min", outlet: "local_u_max" },
        },
      },
      bounds_min: [-250e-9, -0.5e-6, -45e-9],
      bounds_max: [250e-9, 0.5e-6, 5e-9],
    },
    id: objectId,
    locked: false,
    magnetization_ref: null,
    material_ref: "",
    name: "Microstrip antenna",
    physics_stack: [],
    role: "antenna",
    tags: ["role:antenna"],
    transform: {
      rotation: [0, 0, 0],
      scale: [1, 1, 1],
      translation: [0, 0, 0],
    },
    visible: true,
  };
}

function sceneArray(scene: unknown, key: string): JsonValue[] {
  const record = asRecord(scene);
  if (!Array.isArray(record?.[key])) return [];
  return record[key].flatMap((item) => {
    const converted = jsonValue(item);
    return converted === undefined ? [] : [converted];
  });
}

function defaultCpwAntennaObject(objectId: string): JsonObject {
  return {
    ...defaultMicrostripAntennaObject(objectId),
    name: "CPW antenna",
    geometry: {
      geometry_kind: "CPWAntennaLayout",
      geometry_params: {
        length_m: 1e-6,
        thickness_m: 10e-9,
        conductivity_s_per_m: 5.8e7,
        stations: [0, 1].map((s) => ({
          s, signal_width_m: 50e-9,
          left_gap_m: 50e-9, right_gap_m: 50e-9,
          left_ground_width_m: 200e-9, right_ground_width_m: 200e-9,
        })),
        transform: {
          rotation_matrix: [[0, -1, 0], [1, 0, 0], [0, 0, 1]],
          translation_m: [0, -0.5e-6, 0],
        },
        conductors: [
          { id: "signal", kind: "signal" },
          { id: "ground_left", kind: "ground_left" },
          { id: "ground_right", kind: "ground_right" },
        ],
        terminal_faces: {
          signal: { inlet: "local_u_min", outlet: "local_u_max" },
          ground_left: { inlet: "local_u_min", outlet: "local_u_max" },
          ground_right: { inlet: "local_u_min", outlet: "local_u_max" },
        },
      },
      bounds_min: [-275e-9, -0.5e-6, -5e-9],
      bounds_max: [275e-9, 0.5e-6, 5e-9],
    },
  };
}

function defaultMicrostripCurrentTransport(
  objectId: string,
  conductorIds = ["signal", "return"],
): JsonObject {
  const currentId = `${objectId}:current`;
  return {
    boundaries: [
      ...conductorIds.flatMap((id) => [
        {
          id: `${id}_in`,
          kind: "equipotential_current_terminal",
          surfaces: [{ object_id: objectId, orientation: [0, -1, 0], surface_id: `antenna_terminal:${id}:local_u_min` }],
        },
        {
          id: `${id}_out`,
          kind: "equipotential_current_terminal",
          surfaces: [{ object_id: objectId, orientation: [0, 1, 0], surface_id: `antenna_terminal:${id}:local_u_max` }],
        },
      ]),
      {
        id: "insulating_outer",
        kind: "insulating",
        surfaces: [{ object_id: objectId, orientation: [0, 0, 1], surface_id: "antenna_nonterminal" }],
      },
    ],
    coupling: "one_way",
    domain: [{ object_id: objectId }],
    gauge: "terminal_reference",
    kind: "current_transport",
    materials: [{ material: { sigma_Spm: 5.8e7 }, region: { object_id: objectId } }],
    model: "ohmic_poisson",
    name: currentId,
    solver: {
      engine: "cg",
      linear: { absolute_tolerance: 0, max_iterations: 500, relative_tolerance: 1e-10 },
      operator_version: "fem_charge_conforming_h1_p1.transparent.v1",
      physical_residual_version: "charge_balance_integrated_l2.v1",
    },
  };
}

function defaultMicrostripPortMode(
  objectId: string,
  conductorIds = ["signal", "return"],
): JsonObject {
  return {
    schema_version: "antenna_port_mode.v2",
    branches: conductorIds.map((id, index) => ({
      id,
      inlet_terminal_ref: `${id}_in`,
      outlet_terminal_ref: `${id}_out`,
      signed_weight: index === 0 ? 1 : -1 / (conductorIds.length - 1),
    })),
    current_transport_id: `${objectId}:current`,
    id: `${objectId}:port:common`,
    normalization_current_a: 1,
    source_object_id: objectId,
  };
}

function defaultMicrostripFieldSolveStage(objectId: string): JsonObject {
  return {
    conductor_mesh_policy: "shared_domain_conforming",
    conservative_current_view_ref: `${objectId}:current:rt0`,
    current_transport_id: `${objectId}:current`,
    field_sampling_domain: { kind: "global" },
    id: `${objectId}:solve-field`,
    model: "quasistatic_conduction_biot_savart3d",
    oersted_realization: "direct_tetra_quadrature",
    outputs: [{ id: `${objectId}:field-solution`, quantity: "H_ant_basis" }],
    port_mode_ids: [`${objectId}:port:common`],
    solver_policy: "fem_cpu_double_reference",
    source_object_id: objectId,
    target_refs: [{ kind: "global" }],
  };
}

function selectCommittedObject(
  context: CommandContext,
  objectId: string,
  label: string,
): void {
  context.selection?.set(
    {
      kind: "object.root",
      label,
      nodeId: `model:object:${objectId}`,
      objectId,
      ref: {
        kind: "object.root",
        nodeId: `model:object:${objectId}`,
        objectId,
        type: "scene-object",
        visualizationTargetId: `object:${objectId}`,
      },
    },
    "geometry-authoring",
  );
}

function selectMeshNode(
  context: CommandContext,
  kind:
    | "mesh.root"
    | "mesh.shared-domain"
    | "mesh.builds"
    | "mesh.quality"
    | "mesh.size-fields"
    | "mesh.regions",
  nodeId: string,
  label: string,
): void {
  context.selection?.set(
    {
      kind,
      label,
      nodeId,
      objectId: null,
      ref: null,
    },
    "mesh",
  );
  context.layout?.setActiveTab("mesh");
}

function meshNavigationCommand(
  id: string,
  title: string,
  kind:
    | "mesh.root"
    | "mesh.shared-domain"
    | "mesh.builds"
    | "mesh.quality"
    | "mesh.size-fields"
    | "mesh.regions",
  nodeId: string,
  label: string,
): CommandContribution {
  return {
    id,
    title,
    category: "Mesh",
    group: "mesh",
    scope: "workspace",
    isEnabled: (context) => femMeshCommandDisabledReason(context) === null,
    disabledReason: femMeshCommandDisabledReason,
    run: (context) => {
      const laneReason = femMeshCommandDisabledReason(context);
      if (laneReason) {
        return { message: laneReason, status: "failed" };
      }
      selectMeshNode(context, kind, nodeId, label);
      return { status: "completed" };
    },
  };
}

function primitiveDraftCommand(
  id: string,
  title: string,
  primitiveKind: PrimitiveDraftAuthoringKind,
  draftIdentity: PrimitiveDraftIdentity = primitiveKind,
): CommandContribution {
  return {
    id,
    title,
    category: "Geometry",
    group: "geometry",
    scope: "workspace",
    isEnabled: (context) =>
      !primitiveCapabilityDisabled(context, primitiveKind),
    disabledReason: (context) =>
      primitiveCapabilityDisabled(context, primitiveKind)
        ? primitiveCapabilityDisabledReason(primitiveKind)
        : null,
    run: (context) => {
      openPrimitiveDraft(context, primitiveKind, draftIdentity);
      return { status: "completed" };
    },
  };
}

function selectedObjectIdsFromContext(
  context: Pick<CommandContext, "input" | "selection">,
): readonly string[] {
  const input = asRecord(context.input);
  if (Array.isArray(input?.objectIds)) {
    const explicit = input.objectIds.filter(
      (id): id is string => typeof id === "string" && id.trim().length > 0,
    );
    if (explicit.length > 0) return explicit;
  }
  const selection = context.selection?.get();
  return selection ? orderedSelectedObjectIds(selection) : [];
}

function csgCapabilityOpKey(op: BooleanCombineOp): string {
  if (op === "subtract") return "difference";
  if (op === "intersect") return "intersection";
  return op;
}

function booleanCombineDisabledReason(
  context: CommandContext,
  op: BooleanCombineOp,
): string | null {
  if (!context.api) return "Control Room API is not available.";
  if (csgCapabilityDisabled(context, csgCapabilityOpKey(op))) {
    return `Backend does not expose ${op} boolean authoring.`;
  }
  const ids = selectedObjectIdsFromContext(context);
  if (ids.length < 2) {
    return "Ctrl+Click at least two objects in the Model tree (Base A, then Tool B) to run a boolean operation.";
  }
  if (sceneBaseRevision(context) === null) {
    return "The canonical scene revision is unavailable. Refetch the scene before applying boolean operations.";
  }
  return null;
}

function booleanCombineCommand(
  id: string,
  title: string,
  op: BooleanCombineOp,
): CommandContribution {
  return {
    id,
    title,
    category: "Geometry",
    group: "geometry",
    scope: "selection",
    isEnabled: (context) => booleanCombineDisabledReason(context, op) === null,
    disabledReason: (context) => booleanCombineDisabledReason(context, op),
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const reason = booleanCombineDisabledReason(context, op);
      if (reason) return { message: reason, status: "failed" };
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      const input = asRecord(context.input);
      const selectedIds = selectedObjectIdsFromContext(context);
      const targetObjectId =
        asString(input?.targetObjectId) ??
        asString(input?.target_object_id) ??
        selectedIds[0];
      const toolObjectIds = Array.isArray(input?.toolObjectIds)
        ? input.toolObjectIds.filter((item): item is string => typeof item === "string" && item.length > 0)
        : Array.isArray(input?.tool_object_ids)
          ? input.tool_object_ids.filter((item): item is string => typeof item === "string" && item.length > 0)
          : selectedIds.slice(1);
      if (!targetObjectId || toolObjectIds.length === 0) {
        return {
          message: "Select at least two scene objects (Base A and Tool B).",
          status: "failed",
        };
      }

      const preparation = await prepareAuthoringMutation(context);
      assertCurrentSessionScope(context);
      const baseRevision =
        typeof preparation.before?.revision === "number" &&
        Number.isFinite(preparation.before.revision)
          ? preparation.before.revision
          : sceneBaseRevision(context);
      if (baseRevision === null) {
        return {
          message: "The canonical scene revision is unavailable. Refetch the scene before committing.",
          status: "failed",
        };
      }

      const keepTools =
        typeof input?.keepTools === "boolean"
          ? input.keepTools
          : typeof input?.keep_tools === "boolean"
            ? input.keep_tools
            : false;
      const rawPolicy =
        asString(input?.regionMergePolicy) ?? asString(input?.region_merge_policy);
      const regionMergePolicy: BooleanRegionMergePolicy =
        rawPolicy === "promote_tools_to_regions"
          ? "promote_tools_to_regions"
          : op === "imprint_regions"
            ? "promote_tools_to_regions"
            : "keep_target_only";

      const response = await booleanCombineObjectsTransaction(
        context.api,
        {
          base_revision: baseRevision,
          keep_tools: keepTools,
          op,
          region_merge_policy: regionMergePolicy,
          target_object_id: targetObjectId,
          tool_object_ids: toolObjectIds,
        },
        sessionRequestOptions(context),
      );
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;

      selectCommittedObject(context, targetObjectId, targetObjectId);
      await recordAuthoringMutationHistory(
        context,
        `${title}: ${targetObjectId}`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { status: "completed" };
    },
  };
}

function resolveOperandContextInput(
  context: Pick<CommandContext, "input" | "selection">,
): { objectId: string | null; operandId: string | null } {
  const input = asRecord(context.input);
  const selection = context.selection?.get();
  const ref = selection?.ref;
  const objectId =
    asString(input?.objectId) ??
    asString(input?.object_id) ??
    selectedObjectId(context);
  const operandId =
    asString(input?.operandId) ??
    asString(input?.operand_id) ??
    (ref?.type === "scene-object" ? ref.operandId ?? null : null);
  return { objectId, operandId };
}

const LEGACY_CSG_OPERAND_PAIRS: readonly (readonly [string, string])[] = [
  ["base", "tool"],
  ["a", "b"],
  ["left", "right"],
];

function readSceneObjectOperandIds(
  scene: unknown,
  objectId: string,
): string[] {
  const obj = sceneObjects(scene).find((item) => {
    const id = asString(item.object_id) ?? asString(item.id);
    return id === objectId;
  });
  const geom = asRecord(obj?.geometry);
  const params = asRecord(geom?.geometry_params);
  if (Array.isArray(params?.operands)) {
    return params.operands
      .map((entry, index) => {
        const record = asRecord(entry);
        return asString(record?.operand_id) ?? `operand-${index}`;
      });
  }
  if (params) {
    for (const [firstKey, secondKey] of LEGACY_CSG_OPERAND_PAIRS) {
      if (asRecord(params[firstKey]) && asRecord(params[secondKey])) {
        return [firstKey, secondKey];
      }
    }
  }
  return [];
}

function readSceneObjectOperandEnabled(
  scene: unknown,
  objectId: string,
  operandId: string,
): boolean | null {
  const obj = sceneObjects(scene).find((item) => {
    const id = asString(item.object_id) ?? asString(item.id);
    return id === objectId;
  });
  const geom = asRecord(obj?.geometry);
  const params = asRecord(geom?.geometry_params);
  if (Array.isArray(params?.operands)) {
    for (let index = 0; index < params.operands.length; index += 1) {
      const record = asRecord(params.operands[index]);
      const id = asString(record?.operand_id) ?? `operand-${index}`;
      if (id === operandId) {
        return typeof record?.enabled === "boolean" ? record.enabled : true;
      }
    }
    return null;
  }
  if (params) {
    for (const [firstKey, secondKey] of LEGACY_CSG_OPERAND_PAIRS) {
      if (asRecord(params[firstKey]) && asRecord(params[secondKey])) {
        if (operandId === firstKey || operandId === secondKey) return true;
      }
    }
  }
  return null;
}

function vector3FromUnknown(
  raw: unknown,
  fallback: readonly [number, number, number],
): readonly [number, number, number] {
  if (
    Array.isArray(raw) &&
    raw.length === 3 &&
    raw.every((value) => typeof value === "number" && Number.isFinite(value))
  ) {
    return [raw[0] as number, raw[1] as number, raw[2] as number];
  }
  return fallback;
}

export const GEOMETRY_LIFECYCLE_COMMANDS: CommandContribution[] = [
  primitiveDraftCommand("geometry.add-box", "Add Box", "box"),
  primitiveDraftCommand("geometry.add-thin-film", "Add Thin Film", "box", "thin-film"),
  primitiveDraftCommand("geometry.add-cylinder", "Add Cylinder", "cylinder"),
  primitiveDraftCommand("geometry.add-sphere", "Add Sphere", "sphere"),
  primitiveDraftCommand("geometry.add-woodpile", "Add Woodpile", "woodpile"),
  primitiveDraftCommand("geometry.add-ellipsoid", "Add Ellipsoid", "ellipsoid"),
  primitiveDraftCommand("geometry.add-cone", "Add Cone", "cone"),
  primitiveDraftCommand("geometry.add-torus", "Add Torus", "torus"),
  primitiveDraftCommand("geometry.add-polygon-prism", "Add Polygon Prism", "polygon_prism", "polygon-prism"),
  booleanCombineCommand("geometry.boolean-union", "Boolean Union", "union"),
  booleanCombineCommand("geometry.boolean-subtract", "Boolean Subtract", "subtract"),
  booleanCombineCommand("geometry.boolean-intersect", "Boolean Intersect", "intersect"),
  booleanCombineCommand("geometry.boolean-imprint-regions", "Imprint Regions", "imprint_regions"),
  {
    id: "geometry.duplicate-objects",
    title: "Duplicate Selected",
    category: "Geometry",
    group: "geometry",
    shortcut: "Ctrl+D",
    scope: "selection",
    isEnabled: (context) =>
      Boolean(context.api) &&
      selectedObjectIdsFromContext(context).length >= 1 &&
      sceneBaseRevision(context) !== null,
    disabledReason: (context) => {
      if (!context.api) return "Control Room API is not available.";
      if (selectedObjectIdsFromContext(context).length < 1) {
        return "Select at least one scene object to duplicate.";
      }
      if (sceneBaseRevision(context) === null) {
        return "The canonical scene revision is unavailable. Refetch the scene before duplicating.";
      }
      return null;
    },
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const objectIds = selectedObjectIdsFromContext(context);
      if (objectIds.length === 0) {
        return { message: "No scene object selected.", status: "failed" };
      }
      const preparation = await prepareAuthoringMutation(context);
      assertCurrentSessionScope(context);
      const baseRevision =
        typeof preparation.before?.revision === "number" &&
        Number.isFinite(preparation.before.revision)
          ? preparation.before.revision
          : sceneBaseRevision(context);
      if (baseRevision === null) {
        return {
          message: "The canonical scene revision is unavailable. Refetch the scene before duplicating.",
          status: "failed",
        };
      }
      const input = asRecord(context.input);
      const offsetM = vector3FromUnknown(
        input?.offset_m ?? input?.offsetM,
        [2e-8, 0, 0],
      );
      const copyRegions =
        typeof input?.copy_regions === "boolean"
          ? input.copy_regions
          : typeof input?.copyRegions === "boolean"
            ? input.copyRegions
            : true;
      const response = await duplicateObjectsTransaction(
        context.api,
        {
          base_revision: baseRevision,
          copy_regions: copyRegions,
          object_ids: objectIds,
          offset_m: offsetM,
        },
        sessionRequestOptions(context),
      );
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;
      await recordAuthoringMutationHistory(
        context,
        `Duplicate ${objectIds.join(", ")}`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { status: "completed" };
    },
  },
  {
    id: "geometry.split-by-plane",
    title: "Split by Plane",
    category: "Geometry",
    group: "geometry",
    scope: "selection",
    isEnabled: (context) =>
      Boolean(context.api) &&
      Boolean(selectedObjectId(context)) &&
      sceneBaseRevision(context) !== null,
    disabledReason: (context) => {
      if (!context.api) return "Control Room API is not available.";
      if (!selectedObjectId(context)) return "Select a scene object to split by plane.";
      if (sceneBaseRevision(context) === null) {
        return "The canonical scene revision is unavailable. Refetch the scene before splitting.";
      }
      return null;
    },
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const objectId = selectedObjectId(context);
      if (!objectId) return { message: "No scene object selected.", status: "failed" };
      const preparation = await prepareAuthoringMutation(context);
      assertCurrentSessionScope(context);
      const baseRevision =
        typeof preparation.before?.revision === "number" &&
        Number.isFinite(preparation.before.revision)
          ? preparation.before.revision
          : sceneBaseRevision(context);
      if (baseRevision === null) {
        return {
          message: "The canonical scene revision is unavailable. Refetch the scene before splitting.",
          status: "failed",
        };
      }
      const input = asRecord(context.input);
      const planeOrigin = vector3FromUnknown(
        input?.plane_origin_m ?? input?.planeOriginM,
        [0, 0, 0],
      );
      const planeNormal = vector3FromUnknown(
        input?.plane_normal ?? input?.planeNormal,
        [1, 0, 0],
      );
      const response = await separateObjectTransaction(
        context.api,
        {
          base_revision: baseRevision,
          mode: "split_by_plane",
          object_id: objectId,
          plane_normal: planeNormal,
          plane_origin_m: planeOrigin,
        },
        sessionRequestOptions(context),
      );
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;
      await recordAuthoringMutationHistory(
        context,
        `Split ${objectId} by plane`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { status: "completed" };
    },
  },
  {
    id: "geometry.extract-operand",
    title: "Extract Operand",
    category: "Geometry",
    group: "geometry",
    scope: "selection",
    isEnabled: (context) => {
      const { objectId, operandId } = resolveOperandContextInput(context);
      return Boolean(context.api && objectId && operandId && sceneBaseRevision(context) !== null);
    },
    disabledReason: (context) => {
      if (!context.api) return "Control Room API is not available.";
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!objectId || !operandId) {
        return "Select a CSG operand in the Geometry Tree to extract it as an object.";
      }
      if (sceneBaseRevision(context) === null) {
        return "The canonical scene revision is unavailable. Refetch the scene before extracting.";
      }
      return null;
    },
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!objectId || !operandId) {
        return { message: "Select a CSG operand to extract.", status: "failed" };
      }
      const preparation = await prepareAuthoringMutation(context);
      assertCurrentSessionScope(context);
      const baseRevision =
        typeof preparation.before?.revision === "number" &&
        Number.isFinite(preparation.before.revision)
          ? preparation.before.revision
          : sceneBaseRevision(context);
      if (baseRevision === null) {
        return {
          message: "The canonical scene revision is unavailable. Refetch the scene before extracting.",
          status: "failed",
        };
      }
      const input = asRecord(context.input);
      const keepInBoolean =
        typeof input?.keep_in_boolean === "boolean"
          ? input.keep_in_boolean
          : typeof input?.keepInBoolean === "boolean"
            ? input.keepInBoolean
            : false;
      const response = await separateObjectTransaction(
        context.api,
        {
          base_revision: baseRevision,
          keep_in_boolean: keepInBoolean,
          mode: "extract_operand",
          object_id: objectId,
          operand_id: operandId,
        },
        sessionRequestOptions(context),
      );
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;
      await recordAuthoringMutationHistory(
        context,
        `Extract operand ${operandId} from ${objectId}`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { status: "completed" };
    },
  },
  {
    id: "geometry.operand-toggle",
    title: "Toggle Operand Active",
    category: "Geometry",
    group: "geometry",
    scope: "selection",
    isEnabled: (context) => {
      const { objectId, operandId } = resolveOperandContextInput(context);
      return Boolean(context.api && objectId && operandId && sceneBaseRevision(context) !== null);
    },
    disabledReason: (context) => {
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!context.api) return "Control Room API is not available.";
      if (!objectId || !operandId) return "Select a CSG operand in the Geometry Tree.";
      if (sceneBaseRevision(context) === null) return "The canonical scene revision is unavailable.";
      return null;
    },
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!objectId || !operandId) {
        return { message: "Select a CSG operand first.", status: "failed" };
      }
      const preparation = await prepareAuthoringMutation(context);
      assertCurrentSessionScope(context);
      const scene = preparation.before ?? resourceData(context, MODEL_SCENE_PATH);
      const baseRevision =
        typeof preparation.before?.revision === "number" &&
        Number.isFinite(preparation.before.revision)
          ? preparation.before.revision
          : sceneBaseRevision(context);
      if (baseRevision === null) {
        return { message: "The canonical scene revision is unavailable.", status: "failed" };
      }
      const input = asRecord(context.input);
      const currentEnabled = readSceneObjectOperandEnabled(scene, objectId, operandId);
      const nextEnabled =
        typeof input?.enabled === "boolean"
          ? input.enabled
          : currentEnabled === null
            ? false
            : !currentEnabled;
      const response = await updateBooleanOperandsTransaction(
        context.api,
        {
          base_revision: baseRevision,
          object_id: objectId,
          toggle_operand: { enabled: nextEnabled, operand_id: operandId },
        },
        sessionRequestOptions(context),
      );
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;
      await recordAuthoringMutationHistory(
        context,
        `${nextEnabled ? "Enable" : "Disable"} operand ${operandId}`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { status: "completed" };
    },
  },
  ...(["up", "down"] as const).map((direction): CommandContribution => ({
    id: direction === "up" ? "geometry.operand-move-up" : "geometry.operand-move-down",
    title: direction === "up" ? "Move Operand Up" : "Move Operand Down",
    category: "Geometry",
    group: "geometry",
    shortcut: direction === "up" ? "Alt+ArrowUp" : "Alt+ArrowDown",
    scope: "selection",
    isEnabled: (context) => {
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!context.api || !objectId || !operandId || sceneBaseRevision(context) === null) {
        return false;
      }
      const ids = readSceneObjectOperandIds(
        resourceData(context, MODEL_SCENE_PATH),
        objectId,
      );
      const index = ids.indexOf(operandId);
      if (index < 0) return false;
      return direction === "up" ? index > 0 : index < ids.length - 1;
    },
    disabledReason: (context) => {
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!context.api) return "Control Room API is not available.";
      if (!objectId || !operandId) return "Select a CSG operand in the Geometry Tree.";
      if (sceneBaseRevision(context) === null) return "The canonical scene revision is unavailable.";
      return direction === "up"
        ? "Operand is already first in the stack."
        : "Operand is already last in the stack.";
    },
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!objectId || !operandId) {
        return { message: "Select a CSG operand first.", status: "failed" };
      }
      const preparation = await prepareAuthoringMutation(context);
      assertCurrentSessionScope(context);
      const scene = preparation.before ?? resourceData(context, MODEL_SCENE_PATH);
      const ids = readSceneObjectOperandIds(scene, objectId);
      const index = ids.indexOf(operandId);
      const swapIndex = direction === "up" ? index - 1 : index + 1;
      if (index < 0 || swapIndex < 0 || swapIndex >= ids.length) {
        return { message: "Operand cannot move further in that direction.", status: "failed" };
      }
      const reordered = [...ids];
      const [moved] = reordered.splice(index, 1);
      reordered.splice(swapIndex, 0, moved);
      const baseRevision =
        typeof preparation.before?.revision === "number" &&
        Number.isFinite(preparation.before.revision)
          ? preparation.before.revision
          : sceneBaseRevision(context);
      if (baseRevision === null) {
        return { message: "The canonical scene revision is unavailable.", status: "failed" };
      }
      const response = await updateBooleanOperandsTransaction(
        context.api,
        {
          base_revision: baseRevision,
          object_id: objectId,
          reorder_operand_ids: reordered,
        },
        sessionRequestOptions(context),
      );
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;
      await recordAuthoringMutationHistory(
        context,
        `Reorder operand ${operandId} ${direction}`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { status: "completed" };
    },
  })),
  {
    id: "geometry.operand-toggle-ghost",
    title: "Toggle Ghost Wireframe",
    category: "Geometry",
    group: "geometry",
    scope: "selection",
    isEnabled: (context) => {
      const { objectId, operandId } = resolveOperandContextInput(context);
      return Boolean(objectId && operandId);
    },
    disabledReason: (context) => {
      const { objectId, operandId } = resolveOperandContextInput(context);
      return objectId && operandId
        ? null
        : "Select a CSG operand in the Geometry Tree.";
    },
    run: (context) => {
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!objectId || !operandId) {
        return { message: "Select a CSG operand first.", status: "failed" };
      }
      const visible = geometryGhostVisibilityStore.toggle(objectId, operandId);
      return {
        message: visible
          ? `Ghost wireframe shown for ${operandId}.`
          : `Ghost wireframe hidden for ${operandId}.`,
        status: "completed",
      };
    },
  },
  {
    id: "geometry.apply-array-3d",
    title: "Array 3D",
    category: "Geometry",
    group: "geometry",
    scope: "selection",
    isEnabled: (context) =>
      Boolean(context.api) &&
      Boolean(selectedObjectId(context)) &&
      sceneBaseRevision(context) !== null,
    disabledReason: (context) => {
      if (!context.api) return "Control Room API is not available.";
      if (!selectedObjectId(context)) {
        return "Select a scene object or CSG operand to apply Array 3D.";
      }
      if (sceneBaseRevision(context) === null) {
        return "The canonical scene revision is unavailable. Refetch the scene before applying Array 3D.";
      }
      return null;
    },
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const { objectId, operandId } = resolveOperandContextInput(context);
      if (!objectId) {
        return { message: "Select a scene object to apply Array 3D.", status: "failed" };
      }
      const preparation = await prepareAuthoringMutation(context);
      assertCurrentSessionScope(context);
      const baseRevision =
        typeof preparation.before?.revision === "number" &&
        Number.isFinite(preparation.before.revision)
          ? preparation.before.revision
          : sceneBaseRevision(context);
      if (baseRevision === null) {
        return {
          message: "The canonical scene revision is unavailable. Refetch the scene before applying Array 3D.",
          status: "failed",
        };
      }
      const input = asRecord(context.input);
      const rawAxes = Array.isArray(input?.axes) ? input.axes : null;
      const axes: Array3DAxes = rawAxes
        ? [
            normalizeArrayAxisSpec(rawAxes[0], "x"),
            normalizeArrayAxisSpec(rawAxes[1], "y"),
            normalizeArrayAxisSpec(rawAxes[2], "z"),
          ]
        : defaultArray3DAxes();
      const targetOperandId =
        asString(input?.target_operand_id) ??
        asString(input?.targetOperandId) ??
        operandId ??
        undefined;
      const realization: ArrayRealizationMode =
        input?.realization === "expand_to_objects"
          ? "expand_to_objects"
          : "modifier_in_object";
      const mergeOverlapping =
        typeof input?.merge_overlapping === "boolean"
          ? input.merge_overlapping
          : typeof input?.mergeOverlapping === "boolean"
            ? input.mergeOverlapping
            : false;

      const response = await applyArray3DTransaction(
        context.api,
        {
          axes,
          base_revision: baseRevision,
          merge_overlapping: mergeOverlapping,
          object_id: objectId,
          realization,
          ...(targetOperandId ? { target_operand_id: targetOperandId } : {}),
        },
        sessionRequestOptions(context),
      );
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;
      await recordAuthoringMutationHistory(
        context,
        `Apply Array 3D to ${targetOperandId ?? objectId}`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { status: "completed" };
    },
  },
  {
    id: "geometry.import-stl",
    title: "Import STL Surface",
    category: "Geometry",
    group: "geometry",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.api && context.sessionScopeKey),
    disabledReason: (context) => !context.api
      ? "Control-room API is unavailable."
      : !context.sessionScopeKey
        ? "Open a project workspace before importing an STL surface."
        : null,
    run: async (context) => {
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      if (!context.sessionScopeKey) {
        return { message: "Open a project workspace before importing an STL surface.", status: "failed" };
      }
      const input = asRecord(context.input);
      const file = input?.file;
      const sessionRelativePath =
        asString(input?.sessionRelativePath) ?? asString(input?.relativePath);
      const serverPath =
        asString(input?.serverPath) ?? asString(input?.path);
      const units = input?.units;
      const scale = input?.scale;
      const hasValidUnitsAndScale =
        STL_LENGTH_UNITS.includes(units as StlLengthUnit) &&
        typeof scale === "number" &&
        Number.isFinite(scale) &&
        scale > 0;

      let submission: ImportStlDialogSubmission | null = null;
      if (
        file &&
        typeof file === "object" &&
        typeof (file as { arrayBuffer?: unknown }).arrayBuffer === "function" &&
        typeof (file as { name?: unknown }).name === "string" &&
        typeof (file as { size?: unknown }).size === "number"
      ) {
        if (!hasValidUnitsAndScale) {
          return {
            message: "Choose an STL file, its coordinate length unit, and a positive scale.",
            status: "failed",
          };
        }
        submission = {
          kind: "file",
          file: file as Parameters<typeof importStlSourceGeometry>[1],
          units: units as StlLengthUnit,
          scale,
        };
      } else if (sessionRelativePath && hasValidUnitsAndScale) {
        submission = {
          kind: "session-path",
          relativePath: sessionRelativePath,
          units: units as StlLengthUnit,
          scale,
        };
      } else if (serverPath && hasValidUnitsAndScale) {
        submission = {
          kind: "server-path",
          serverPath,
          units: units as StlLengthUnit,
          scale,
        };
      } else if (importStlDialogPrompt(context.api).hasHost()) {
        const initialPath = serverPath ?? sessionRelativePath ?? null;
        submission = await importStlDialogPrompt(context.api).request(
          context.sessionScopeKey,
          initialPath,
        );
        if (!submission) {
          return { status: "cancelled" };
        }
      } else {
        return {
          message: "Choose an STL file, its coordinate length unit, and a positive scale.",
          status: "failed",
        };
      }

      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const preparation = await prepareAuthoringMutation(context);
      const scene = preparation.before ?? await context.api.model.scene(sessionRequestOptions(context));
      assertCurrentSessionScope(context);
      const baseRevision = sceneDocumentRevision(scene);
      if (baseRevision === null) {
        return {
          message: "The canonical scene revision is unavailable. Refetch the scene before importing an STL surface.",
          status: "failed",
        };
      }
      preparation.before ??= scene;
      preparation.baseRevision = baseRevision;

      const api = context.api;
      const scopeKey = context.sessionScopeKey;
      const requestOptions = sessionRequestOptions(context);
      let importCancelled = false;
      const review = {
        confirm: async (
          challenge: Parameters<ReturnType<typeof stlImportLimitPrompt>["request"]>[0],
        ) => {
          const decision = await stlImportLimitPrompt(api).request(challenge, scopeKey);
          importCancelled = decision === "cancel";
          return decision;
        },
        updateLimits: (patch: Parameters<typeof api.workspace.updateLimits>[0]) =>
          api.workspace.updateLimits(patch),
        assertCurrent: () => assertCurrentSessionScope(context),
      };
      let imported: Awaited<ReturnType<typeof importStlSourceGeometry>>;
      try {
        if (submission.kind === "file") {
          imported = await importStlSourceGeometry(
            api,
            submission.file,
            submission.units,
            submission.scale,
            requestOptions,
            review,
          );
        } else if (submission.kind === "session-path") {
          imported = await importStlFromSessionAsset(
            api,
            submission.relativePath,
            submission.units,
            submission.scale,
            requestOptions,
            review,
          );
        } else {
          let sessionDir: string | null = null;
          if (api.sessionFiles?.list) {
            try {
              const listing = await api.sessionFiles.list(undefined, requestOptions);
              sessionDir = listing.session_dir ?? null;
            } catch {
              sessionDir = null;
            }
          }
          const relative = resolveStlSessionRelativePath(
            submission.serverPath,
            sessionDir,
          );
          if (relative !== null) {
            imported = await importStlFromSessionAsset(
              api,
              relative,
              submission.units,
              submission.scale,
              requestOptions,
              review,
            );
          } else {
            const downloaded = await api.fs.fetchBlob(
              submission.serverPath,
              requestOptions,
            );
            const fallbackName =
              submission.serverPath.split(/[\\/]/).at(-1) || "surface.stl";
            const fileName = downloaded.fileName || fallbackName;
            const stagedFile = new File([downloaded.blob], fileName, {
              type: downloaded.contentType || "application/octet-stream",
            });
            const uploaded = await api.sessionFiles.upload(stagedFile, {
              targetDir: "assets",
              conflictPolicy: "rename",
            }).promise;
            const entry = uploaded.uploaded?.[0];
            if (!entry?.relative_path) {
              throw new Error(
                "Could not stage the selected server STL file into the active session directory.",
              );
            }
            imported = await importStlFromSessionAsset(
              api,
              entry.relative_path,
              submission.units,
              submission.scale,
              requestOptions,
              review,
            );
          }
        }
      } catch (error) {
        const obsoleteAfterUpload = obsoleteSessionResult(context);
        if (obsoleteAfterUpload) return obsoleteAfterUpload;
        if (importCancelled) return { status: "cancelled" };
        return {
          message: error instanceof Error ? error.message : "Could not import the STL source asset.",
          status: "failed",
        };
      }
      const obsoleteAfterUpload = obsoleteSessionResult(context);
      if (obsoleteAfterUpload) return obsoleteAfterUpload;

      const objectName = uniqueObjectName(imported.name, scene);
      let objectId = draftObjectId("stl");
      let suffix = 2;
      const usedIds = new Set(sceneObjects(scene).flatMap((object) => {
        const id = object.object_id ?? object.id;
        return typeof id === "string" ? [id] : [];
      }));
      while (usedIds.has(objectId)) {
        objectId = draftObjectId("stl") + "-" + suffix;
        suffix += 1;
      }

      let response: Awaited<ReturnType<typeof createObjectTransaction>>;
      try {
        response = await createObjectTransaction(context.api, {
          base_revision: baseRevision,
          geometry: imported.geometry,
          material_ref: "",
          magnetization_ref: "",
          name: objectName,
          object_id: objectId,
          transform: {
            rotation_quat: [0, 0, 0, 1],
            scale: [1, 1, 1],
            translation: [0, 0, 0],
          },
        }, sessionRequestOptions(context));
      } catch (error) {
        const obsoleteAfterWrite = obsoleteSessionResult(context);
        if (obsoleteAfterWrite) return obsoleteAfterWrite;
        const reason = error instanceof Error ? error.message : "scene transaction failed";
        return {
          message: "The STL asset was uploaded, but the scene object could not be created: " + reason,
          status: "failed",
        };
      }
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;

      selectCommittedObject(context, objectId, objectName);
      await recordAuthoringMutationHistory(
        context,
        "Import STL surface: " + objectName,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { message: objectName + " was added as an STL surface.", status: "completed" };
    },
  },
  {
    id: "builder-build-geometry",
    title: "Build Geometry",
    category: "Geometry",
    group: "geometry",
    scope: "workspace",
    isEnabled: (context) => geometryRealizationDisabledReason(context) === null,
    disabledReason: geometryRealizationDisabledReason,
    run: runGeometryRealization,
  },
  {
    id: "builder-validate",
    title: "Validate Geometry",
    category: "Geometry",
    group: "geometry",
    scope: "workspace",
    isEnabled: (context) => geometryValidationDisabledReason(context) === null,
    disabledReason: geometryValidationDisabledReason,
    run: runGeometryValidation,
  },
  {
    id: "grid.build-fdm",
    title: "Build Grid",
    category: "Mesh",
    group: "mesh",
    scope: "workspace",
    isEnabled: (context) => fdmGridBuildDisabledReason(context) === null,
    disabledReason: fdmGridBuildDisabledReason,
    run: async (context) => {
      const disabledReason = fdmGridBuildDisabledReason(context);
      if (disabledReason) {
        return { message: disabledReason, status: "failed" };
      }
      const sceneRevision = sceneBaseRevision(context);
      if (sceneRevision === null) {
        return {
          message:
            "The canonical scene revision is unavailable. Refetch the scene before building the grid.",
          status: "failed",
        };
      }
      const confirmation = await awaitMeshBuildConfirmation(context, "grid.build-fdm", {
        ...asRecord(context.input),
        kind: "fdm_grid_refresh",
        reason: "explicit_build_grid",
        scene_revision: sceneRevision,
      });
      if (!confirmation.confirmed) {
        return { status: "cancelled" };
      }
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const draftBlocked = rejectCompoundMeshBuildDraft(context, confirmation.requestId);
      if (draftBlocked) return draftBlocked;
      const precondition = meshPreconditionAfterConfirmation(context, confirmation.precondition);
      if (precondition === false) return meshBuildPinChanged(context, confirmation.requestId);
      return runFdmGridRefreshOperation(context, {
        kind: "fdm_grid_refresh",
        precondition: precondition ?? { scene_revision: sceneRevision },
        reason: "explicit_build_grid",
      }, confirmation.requestId);
    },
  },
  ...(["microstrip", "cpw"] as const).map((layout): CommandContribution => ({
    id: `geometry.add-${layout}-antenna`,
    title: layout === "cpw" ? "Add CPW Antenna" : "Add Microstrip Antenna",
    category: "Geometry",
    group: "geometry",
    scope: "workspace",
    isEnabled: isApiAvailable,
    disabledReason: disabledWithoutApi,
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      const preparation = await prepareAuthoringMutation(context);
      const scene = preparation.before ?? await context.api.model.scene(sessionRequestOptions(context));
      assertCurrentSessionScope(context);
      const baseRevision = sceneDocumentRevision(scene);
      if (baseRevision === null) {
        return {
          message: "The canonical scene revision is unavailable. Refetch the scene before adding an antenna.",
          status: "failed",
        };
      }
      preparation.before ??= scene;
      preparation.baseRevision = baseRevision;
      const objectId = draftObjectId("antenna");
      const conductorIds = layout === "cpw"
        ? ["signal", "ground_left", "ground_right"]
        : ["signal", "return"];
      const label = layout === "cpw" ? "CPW antenna" : "Microstrip antenna";
      const request: AuthoringTransactionRequest = {
        base_revision: baseRevision,
        kind: "merge_patch",
        merge_patch: {
          antenna_field_solve_stages: [
            ...sceneArray(scene, "antenna_field_solve_stages"),
            defaultMicrostripFieldSolveStage(objectId),
          ],
          antenna_port_modes: [
            ...sceneArray(scene, "antenna_port_modes"),
            defaultMicrostripPortMode(objectId, conductorIds),
          ],
          current_transports: [
            ...sceneArray(scene, "current_transports"),
            defaultMicrostripCurrentTransport(objectId, conductorIds),
          ],
          objects: [
            ...sceneObjects(scene),
            layout === "cpw" ? defaultCpwAntennaObject(objectId) : defaultMicrostripAntennaObject(objectId),
          ],
        },
      };
      const requestOptions = sessionRequestOptions(context);
      const response = requestOptions
        ? await context.api.model.commitTransaction(request, requestOptions)
        : await context.api.model.commitTransaction(request);
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;
      selectCommittedObject(context, objectId, label);
      await recordAuthoringMutationHistory(
        context,
        `Add ${layout} antenna`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { message: `${label} draft added; field solve requires a mesh-exact ConservativeCurrentView.`, status: "completed" };
    },
  })),
  {
    id: "geometry.commit-object-draft",
    title: "Commit Object Draft",
    category: "Geometry",
    group: "geometry",
    shortcut: "Ctrl+Enter",
    scope: "selection",
    isEnabled: (context) => {
      const selectionKind = context.selection?.get().kind;
      if (selectionKind !== "builder.primitive" && selectionKind !== "object.geometry") {
        return false;
      }
      if (sceneBaseRevision(context) === null) return false;

      const activeForm = context.pendingForms?.current() ?? null;
      if (activeForm) {
        const matchesSelection =
          activeForm.mode === "staged" &&
          (!activeForm.sessionKey ||
            activeForm.sessionKey.includes(
              selectionKind === "builder.primitive"
                ? "::builder.primitive::"
                : "::object.geometry::",
            ));
        if (matchesSelection) {
          return Boolean(context.pendingForms?.canApply());
        }
        const forms = context.pendingForms?.getTransitionSnapshot();
        if (forms && (forms.dirtyOwnerCount > 0 || forms.applyingOwnerCount > 0 || forms.guarded || forms.preparing)) {
          return false;
        }
      }
      return selectionKind === "builder.primitive";
    },
    disabledReason: (context) => {
      const selectionKind = context.selection?.get().kind;
      if (selectionKind !== "builder.primitive" && selectionKind !== "object.geometry") {
        return "Open a primitive draft before committing.";
      }
      if (sceneBaseRevision(context) === null) {
        return "The canonical scene revision is unavailable. Refetch the scene before committing.";
      }
      const activeForm = context.pendingForms?.current() ?? null;
      if (activeForm) {
        const matchesSelection =
          activeForm.mode === "staged" &&
          (!activeForm.sessionKey ||
            activeForm.sessionKey.includes(
              selectionKind === "builder.primitive"
                ? "::builder.primitive::"
                : "::object.geometry::",
            ));
        if (matchesSelection) {
          if (context.pendingForms?.canApply()) return null;
          if (activeForm.lockReason) return activeForm.lockReason;
          if (activeForm.applyBlockReason) return activeForm.applyBlockReason;
          if (activeForm.applying) return "Inspector changes are already being applied.";
          if (!activeForm.valid) return "Resolve Inspector validation errors before applying.";
          return "There are no unapplied Inspector changes.";
        }
        const forms = context.pendingForms?.getTransitionSnapshot();
        if (forms && (forms.dirtyOwnerCount > 0 || forms.applyingOwnerCount > 0 || forms.guarded || forms.preparing)) {
          return "Apply or revert pending Inspector changes before committing.";
        }
      }
      return selectionKind === "object.geometry"
        ? "Open the object geometry editor before committing."
        : null;
    },
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const selection = context.selection?.get();
      const selectionKind = selection?.kind;
      if (selectionKind !== "builder.primitive" && selectionKind !== "object.geometry") {
        return { message: "Open a primitive draft before committing.", status: "failed" };
      }

      const activeForm = context.pendingForms?.current() ?? null;
      if (activeForm && context.pendingForms) {
        const matchesSelection =
          activeForm.mode === "staged" &&
          (!activeForm.sessionKey ||
            activeForm.sessionKey.includes(
              selectionKind === "builder.primitive"
                ? "::builder.primitive::"
                : "::object.geometry::",
            ));
        if (matchesSelection) {
          if (sceneBaseRevision(context) === null) {
            return {
              message: "The canonical scene revision is unavailable. Refetch the scene before committing.",
              status: "failed",
            };
          }
          const applied = await context.pendingForms.apply();
          const obsoleteAfterApply = obsoleteSessionResult(context);
          if (obsoleteAfterApply) return obsoleteAfterApply;
          return applied.status === "completed"
            ? { status: "completed" }
            : { message: applied.message, status: applied.status };
        }
        const forms = context.pendingForms.getTransitionSnapshot();
        if (forms.dirtyOwnerCount > 0 || forms.applyingOwnerCount > 0 || forms.guarded || forms.preparing) {
          return {
            message: "Apply or revert pending Inspector changes before committing.",
            status: "failed",
          };
        }
      }

      if (selectionKind !== "builder.primitive") {
        return { message: "Open the object geometry editor before committing.", status: "failed" };
      }

      const primitiveKind = primitiveKindFromDraftSelection(selection);
      const objectId = draftObjectId(primitiveKind);
      const baseName = primitiveDraftBaseName(selection?.nodeId);
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const preparation = await prepareAuthoringMutation(context);
      assertCurrentSessionScope(context);
      const before = preparation.before;
      const name = resolveDraftObjectName(
        selection?.label ?? baseName,
        baseName,
        before ?? resourceData(context, MODEL_SCENE_PATH),
      );
      const baseRevision =
        typeof before?.revision === "number" && Number.isFinite(before.revision)
          ? before.revision
          : sceneBaseRevision(context);
      if (baseRevision === null) {
        return {
          message: "The canonical scene revision is unavailable. Refetch the scene before committing.",
          status: "failed",
        };
      }

      const response = await createObjectTransaction(context.api, {
        base_revision: baseRevision,
        geometry: defaultPrimitiveGeometry(primitiveKind),
        name,
        object_id: objectId,
        transform: {
          rotation: [0, 0, 0],
          scale: [1, 1, 1],
          translation: [0, 0, 0],
        },
      }, sessionRequestOptions(context));
      const obsoleteAfterWrite = obsoleteSessionResult(context);
      if (obsoleteAfterWrite) return obsoleteAfterWrite;
      selectCommittedObject(context, objectId, name);
      await recordAuthoringMutationHistory(
        context,
        `Create ${name}`,
        preparation,
        response.committed_scene,
        captureAuthoringHistoryWorkspaceState(context),
      );
      assertCurrentSessionScope(context);
      invalidateSceneAuthoringResources(context, response.scene_revision);
      return { status: "completed" };
    },
  },
  {
    id: "geometry.delete-object",
    title: "Delete Object",
    category: "Geometry",
    group: "geometry",
    scope: "selection",
    isEnabled: (context) => {
      const targetId = asString(asRecord(context.input)?.objectId) ?? selectedObjectId(context);
      return Boolean(targetId) && !deleteObjectBlockedReason(context);
    },
    disabledReason: (context) => {
      const targetId = asString(asRecord(context.input)?.objectId) ?? selectedObjectId(context);
      return (targetId ? null : "Select a scene object to use this command.") ??
        deleteObjectBlockedReason(context);
    },
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const inputRecord = asRecord(context.input);
      const objectId = asString(inputRecord?.objectId) ?? selectedObjectId(context);
      if (!objectId) {
        return { message: "No scene object selected.", status: "failed" };
      }
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      const blocked = deleteObjectBlockedReason(context);
      if (blocked) return { message: blocked, status: "failed" };

      if (inputRecord?.confirmed !== true && deleteObjectDialogStore.hasHost()) {
        const sceneSnapshot = asRecord(resourceData(context, MODEL_SCENE_PATH)) as SceneResource | null;
        const confirmed = await deleteObjectDialogStore.requestConfirmation({
          objectId,
          scene: sceneSnapshot,
        });
        if (!confirmed) {
          return { message: "Object deletion cancelled.", status: "cancelled" };
        }
        const obsoleteAfterConfirm = obsoleteSessionResult(context);
        if (obsoleteAfterConfirm) return obsoleteAfterConfirm;
        const blockedAfterConfirm = deleteObjectBlockedReason(context);
        if (blockedAfterConfirm) return { message: blockedAfterConfirm, status: "failed" };
      }

      const controller = context.objectEditSession;
      const lease = controller?.beginSceneMutation(context.sessionScopeKey ?? null, objectId) ?? null;
      if (controller && lease === null) {
        return { message: "Wait for the pending scene change before deleting.", status: "failed" };
      }
      try {
        const preparation = await prepareAuthoringMutation(context);
        assertCurrentSessionScope(context);
        const blockedBeforeWrite = deleteObjectBlockedReason(context, true);
        if (blockedBeforeWrite) return { message: blockedBeforeWrite, status: "failed" };
        const response = await deleteObjectTransaction(
          context.api,
          objectId,
          {},
          sessionRequestOptions(context),
        );
        const obsoleteAfterWrite = obsoleteSessionResult(context);
        if (obsoleteAfterWrite) return obsoleteAfterWrite;
        let selectionClearedByMutation = false;
        if (context.selection?.get().objectId === objectId) {
          context.selection.clear("geometry-authoring");
          selectionClearedByMutation = true;
        }
        await recordAuthoringMutationHistory(
          context,
          `Delete ${objectId}`,
          preparation,
          response.committed_scene,
          selectionClearedByMutation
            ? captureAuthoringHistoryWorkspaceState(context)
            : preparation.beforeWorkspaceState ?? null,
        );
        assertCurrentSessionScope(context);
        invalidateSceneAuthoringResources(context, response.scene_revision);
        return { status: "completed" };
      } finally {
        if (lease !== null) controller?.endSceneMutation(lease);
      }
    },
  },
  {
    id: "geometry.focus-primitive",
    title: "Focus Primitive",
    category: "Geometry",
    group: "geometry",
    shortcut: "F",
    scope: "selection",
    isEnabled: (context) => Boolean(selectedObjectId(context)),
    disabledReason: selectedObjectDisabledReason,
    run: (context) => {
      const target = selectedObjectTarget(context.selection?.get());
      if (!target) {
        return { message: "No scene object selected.", status: "failed" };
      }
      context.visualization?.patchTarget(target, {
        ...renderModePatch("surface+edges"),
        primitiveVisible: true,
      });
      return { status: "completed" };
    },
  },
  {
    id: "mesh.build-selected",
    title: "Build Shared Domain from Selection",
    category: "Mesh",
    group: "mesh",
    shortcut: "Ctrl+B",
    scope: "selection",
    isEnabled: (context) => selectedObjectMeshDisabledReason(context) === null,
    disabledReason: selectedObjectMeshDisabledReason,
    run: async (context) => {
      const laneReason = femMeshCommandDisabledReason(context);
      if (laneReason) {
        return { message: laneReason, status: "failed" };
      }
      const objectId = selectedObjectId(context);
      if (!objectId) {
        return { message: "No scene object selected.", status: "failed" };
      }
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }

      return runMeshBuildOperation(context, "mesh.build-selected", {
        kind: "mesh_build",
        mesh_reason: "selected-object",
        mesh_target: { kind: "object_mesh", object_id: objectId },
      });
    },
  },
  {
    id: "mesh.build-shared-domain",
    title: "Build Shared-Domain Mesh",
    category: "Mesh",
    group: "mesh",
    scope: "workspace",
    isEnabled: (context) => meshCapabilityDisabledReason(context, "fem") === null,
    disabledReason: (context) => meshCapabilityDisabledReason(context, "fem"),
    run: async (context) => {
      const laneReason = femMeshCommandDisabledReason(context);
      if (laneReason) {
        return { message: laneReason, status: "failed" };
      }
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      return runMeshBuildOperation(context, "mesh.build-shared-domain", {
        kind: "mesh_build",
        mesh_reason: "shared-domain",
        mesh_target: { kind: "study_domain" },
      });
    },
  },
  {
    id: "mesh.cancel-build",
    title: "Cancel Mesh Build",
    category: "Mesh",
    group: "mesh",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.api?.meshing?.builds?.cancelCurrent),
    disabledReason: (context) =>
      context.api?.meshing?.builds?.cancelCurrent
        ? null
        : "Control-room API is unavailable.",
    run: async (context) => {
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      if (!context.api?.meshing?.builds?.cancelCurrent) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      await context.api.meshing.builds.cancelCurrent(
        sessionRequestOptions(context),
      );
      const obsoleteAfterCancel = obsoleteSessionResult(context);
      if (obsoleteAfterCancel) return obsoleteAfterCancel;
      const cancelToken = `mesh-cancel:${Date.now()}:${++meshCancelInvalidationSeq}`;
      context.resources?.invalidate(MESHING_BUILDS_CURRENT_PATH, cancelToken);
      context.resources?.invalidate(SIMULATION_COMMANDS_PATH, cancelToken);
      context.resources?.invalidate(SESSION_STATUS_RESOURCE_KEY, cancelToken);
      context.resources?.invalidate(MESHING_BUILDS_PATH, cancelToken);
      return {
        message: "Mesh build cancellation requested.",
        status: "completed",
      };
    },
  },
  {
    id: "mesh.refine-worst-quality-element",
    title: "Refine Worst Quality Element",
    category: "Mesh",
    group: "mesh",
    scope: "workspace",
    isEnabled: (context) =>
      meshCapabilityDisabledReason(context, "fem") === null &&
      !isSharedDomainMeshBuildRunning(context) &&
      qualityRefinementMeshOptions(context) !== null,
    disabledReason: (context) => {
      const capabilityReason = meshCapabilityDisabledReason(context, "fem");
      if (capabilityReason) return capabilityReason;
      if (isSharedDomainMeshBuildRunning(context)) {
        return "A shared-domain mesh build is already running.";
      }
      return "Open Mesh Quality and choose a refinement action.";
    },
    run: async (context) => {
      const laneReason = femMeshCommandDisabledReason(context);
      if (laneReason) {
        return { message: laneReason, status: "failed" };
      }
      if (!context.api) {
        return { message: "Control-room API is unavailable.", status: "failed" };
      }
      const meshOptions = qualityRefinementMeshOptions(context);
      if (!meshOptions) {
        return {
          message: "Refresh Quality Gates and choose a ranking from the current mesh generation.",
          status: "failed",
        };
      }
      return runMeshBuildOperation(context, "mesh.refine-worst-quality-element", {
        kind: "mesh_build",
        mesh_options: meshOptions,
        mesh_reason: "quality_threshold_refinement",
        mesh_target: { kind: "study_domain" },
      });
    },
  },
  meshNavigationCommand(
    "mesh.open-overview",
    "Open Mesh Overview",
    "mesh.root",
    "model:mesh",
    "Mesh",
  ),
  meshNavigationCommand(
    "mesh.open-shared-domain",
    "Open Shared-Domain Mesh",
    "mesh.shared-domain",
    "model:mesh:shared-domain",
    "Shared-Domain Solver Mesh",
  ),
  meshNavigationCommand(
    "mesh.open-builds",
    "Open Mesh Build Pipeline",
    "mesh.builds",
    "model:mesh:builds",
    "Mesh Build Pipeline",
  ),
  meshNavigationCommand(
    "mesh.open-quality",
    "Open Mesh Quality Gates",
    "mesh.quality",
    "model:mesh:quality",
    "Quality Gates",
  ),
  meshNavigationCommand(
    "mesh.open-size-fields",
    "Open Realized Size Fields",
    "mesh.size-fields",
    "model:mesh:size-fields",
    "Realized Size Fields",
  ),
  meshNavigationCommand(
    "mesh.open-regions",
    "Open Mesh Regions And Parts",
    "mesh.regions",
    "model:mesh:regions",
    "Regions And Mesh Parts",
  ),
  {
    id: "mesh.edge",
    title: "Edge",
    category: "Mesh",
    group: "mesh",
    scope: "workspace",
    isEnabled: context => femMeshLaneDisabledReason(context) === null,
    disabledReason: femMeshLaneDisabledReason,
    run: async context => {
      // Selecting CAD entities needs the authored scene, independent of solver readiness.
      const blocked = femMeshLaneDisabledReason(context);
      if (blocked) return { status: "failed", message: blocked };
      const scene = resourceData(context, MODEL_SCENE_PATH) ??
        await context.api?.model.scene(sessionRequestOptions(context));
      const obsolete = obsoleteSessionResult(context);
      if (obsolete) return obsolete;
      const objects = sceneObjects(scene).filter(obj => asString(obj.id));
      const owners = objects.filter(obj => obj.role === "magnet");
      const owner = owners.find(obj => obj.id === selectedObjectId(context)) ?? owners[0] ??
        objects.find(obj => obj.role === "solid" || obj.role === "carrier");
      const objectId = asString(owner?.id);
      if (!objectId || !context.selection) {
        return { status: "failed", message: "Add an object before selecting CAD edges." };
      }
      const nodeId = `model:object:${objectId}:mesh`;
      context.layout?.setActiveViewportMainModule("viewport-3d");
      context.layout?.setPanelVisible("right", true);
      context.selection.set({
        kind: "object.mesh", label: asString(owner?.name) ?? objectId, nodeId, objectId,
        ref: { type: "scene-object", kind: "object.mesh", objectId, nodeId,
          initialMeshTab: "refinement", cadRequest: crypto.randomUUID(),
          visualizationTargetId: `object:${objectId}` },
      }, "mesh");
      return { status: "completed" };
    },
  },
  {
    id: "mesh.open-object-report",
    title: "Open Object Mesh Report",
    category: "Mesh",
    group: "mesh",
    scope: "selection",
    isEnabled: (context) =>
      femMeshCommandDisabledReason(context) === null &&
      Boolean(selectedObjectId(context)),
    disabledReason: (context) =>
      femMeshCommandDisabledReason(context) ?? selectedObjectDisabledReason(context),
    run: (context) => {
      const laneReason = femMeshCommandDisabledReason(context);
      if (laneReason) {
        return { message: laneReason, status: "failed" };
      }
      const objectId = selectedObjectId(context);
      if (!objectId) {
        return { message: "No scene object selected.", status: "failed" };
      }
      context.selection?.set(
        {
          kind: "object.mesh",
          label: context.selection.get().label,
          nodeId: `model:object:${objectId}:mesh`,
          objectId,
          ref: {
            kind: "object.mesh",
            nodeId: `model:object:${objectId}:mesh`,
            objectId,
            type: "scene-object",
            visualizationTargetId: `object:${objectId}`,
          },
        },
        "mesh",
      );
      return { status: "completed" };
    },
  },
];

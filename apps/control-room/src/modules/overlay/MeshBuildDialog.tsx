"use client";

import { Box, Grid3x3, X } from "lucide-react";
import { useEffect, useMemo, useReducer, useRef } from "react";

import type { JsonObject } from "@/kernel/api/apiTypes";
import {
  FDM_MESH_COMMAND_NOT_APPLICABLE_REASON,
  resumeMeshBuildObservation,
  UNKNOWN_MESH_COMMAND_LANE_REASON,
} from "@/kernel/authoring/geometryLifecycleCommandContributions";
import { createCommandContext } from "@/kernel/commands/commandContext";
import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";
import {
  useDomainMetaResource,
  useFdmRegionMembershipResource,
  useMeshBuildCurrent,
  useMeshBuildLatestSuccessful,
  useMeshSharedDomainManifestResource,
  useMeshSharedDomainPolicyResource,
  useMeshSharedDomainQualityResource,
  useMeshSummaryResource,
  useModelRegionDiagnosticsResource,
  useObjectMeshPolicyResource,
  useSceneResource,
  useUniverseMeshPolicyResource,
} from "@/kernel/resources/geometryLifecycleResources";
import { resolveSessionAuthoringDiscretization } from "@/kernel/resources/sessionDiscretization";
import { useCommandQueueResource } from "@/kernel/resources/studyRuntimeResources";
import {
  resolveFdmGridBuildOperation,
  resolveFemMeshBuildOperation,
} from "@/kernel/resources/useActiveLaneCapabilities";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import type { KernelApi } from "@/kernel/types";
import { matchesQualityRefinementGeneration } from "@/shared/domain/mesh/meshQualityRefinement";
import { authoredObjectBounds } from "@/shared/domain/mesh/domainPresentation";
import { buildMeshSnapshotRows } from "@/shared/domain/mesh/meshBuildSnapshots";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

import {
  FdmGridBuildConfirmContent,
  FdmGridBuildConfirmFooter,
} from "./mesh-build/FdmGridBuildConfirmContent";
import {
  MeshBuildConfirmDialogContent,
  MeshBuildConfirmFooter,
} from "./mesh-build/MeshBuildConfirmDialog";
import {
  buildFemHeroCards,
  buildFemPolicyDiffRows,
  buildLiveMeshBuildProgress,
  buildTechnicalDetails,
  resolveObjectDisplayName,
  resolveSceneObjectMeshConfig,
} from "./mesh-build/meshBuildDialogPresentation";
import {
  initialMeshBuildDialogState,
  meshBuildDialogReducer,
} from "./mesh-build/meshBuildDialogState";
import { buildRegionMeshBuildReasonRows } from "./mesh-build/meshBuildRegionReasons";
import {
  extractSceneAutomaticMesh,
  fdmGridExtentMismatch,
  fdmGridPreflightState,
  fdmPhysicsBlockReason,
  femMeshAirboxBlockReason,
  hasExplicitDomainMesh,
  meshBuildDialogUnavailableMessage,
  resolveFdmCellSpacingFromShape,
  resolveMeshBuildDialogLane,
  resolveMeshBuildSceneRevision,
  shouldLoadMeshBuildDialogFemResources,
  unionFdmMagneticObjectBounds,
} from "./MeshBuildDialog.model";
import { openMeshBuildDiagnostics } from "./meshBuildDiagnosticsNavigation";
import {
  meshBuildDialogRuntimeStatusEquals,
  selectMeshBuildDialogRuntimeStatus,
} from "./MeshBuildDialogRuntimeStatus";

function asRecord(value: unknown): JsonObject | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonObject)
    : null;
}

function asFiniteNumber(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim().length > 0) {
    const parsed = Number(value.trim());
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

function text(value: unknown, fallback = "—"): string {
  if (value === null || value === undefined) return fallback;
  if (typeof value === "string") {
    const trimmed = value.trim();
    return trimmed.length > 0 ? trimmed : fallback;
  }
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return JSON.stringify(value);
}

type MeshBuildDialogSnapshot = {
  requestId: string;
  sceneRevision: number;
  meshRevision: number;
  policyKey: string;
  previousSnapshot: JsonObject | null;
  objectPolicyConfig: JsonObject | null;
  sharedPolicyConfig: JsonObject | null;
  universePolicyConfig: JsonObject | null;
  stats: {
    build: JsonObject | null;
    manifest: JsonObject | null;
    quality: JsonObject | null;
  };
};

const tuple3 = (values: unknown): [number, number, number] | null => {
  if (!Array.isArray(values) || values.length < 3) return null;
  const tuple = values.slice(0, 3);
  return tuple.every((value) => typeof value === "number" && Number.isFinite(value))
    ? (tuple as [number, number, number])
    : null;
};

const IDLE_GEOMETRY_DIAGNOSTICS = { data: null, status: "idle" as const };
const useSafeGeometryDiagnosticsResource =
  typeof geometryLifecycleResources.useGeometryDiagnosticsResource === "function"
    ? geometryLifecycleResources.useGeometryDiagnosticsResource
    : () => IDLE_GEOMETRY_DIAGNOSTICS;

export function MeshBuildDialog({ kernel }: { kernel: KernelApi }) {
  const [state, dispatch] = useReducer(meshBuildDialogReducer, initialMeshBuildDialogState);
  const stateRef = useRef(state);
  useEffect(() => {
    stateRef.current = state;
  }, [state]);
  const [snapshotBefore, captureSnapshot] = useReducer(
    (
      _previous: MeshBuildDialogSnapshot | null,
      next: MeshBuildDialogSnapshot | null,
    ) => next,
    null,
  );

  const runtimeStatus = useSessionStatusSelector(
    selectMeshBuildDialogRuntimeStatus,
    { enabled: state.open, isEqual: meshBuildDialogRuntimeStatusEquals },
  );
  const sessionStatusRefetch = useSessionStatusSelector(
    (status) => status.refetch,
    { enabled: state.open },
  );
  const lane = resolveMeshBuildDialogLane(
    resolveSessionAuthoringDiscretization(runtimeStatus),
  );
  const activeLane = runtimeStatus?.capabilities.active_lane ?? null;
  const isFdmGridBuildRequest =
    lane === "fdm" &&
    (state.request?.commandId === "grid.build-fdm" ||
      state.acceptedCommandId === "grid.build-fdm");
  const refreshingFdmPlan = isFdmGridBuildRequest && activeLane?.operations.grid_build?.state === "stale";
  const refreshingFemPlan = lane === "fem" && activeLane?.operations.shared_mesh_build?.state === "stale";
  const commandQueue = useCommandQueueResource({
    enabled: state.open && state.phase === "pre-build" && (refreshingFdmPlan || refreshingFemPlan),
  });
  const fdmGridBuildOperation = resolveFdmGridBuildOperation(activeLane, commandQueue.data);
  const buildOperation = resolveFemMeshBuildOperation(activeLane, commandQueue.data);
  const explicitFemLane = shouldLoadMeshBuildDialogFemResources(
    state.open,
    lane,
  );
  const unavailableMessage = meshBuildDialogUnavailableMessage(
    lane,
    runtimeStatus?.capabilities.active_lane?.operations.grid_build.reason,
  );
  const activeBuild = useMeshBuildCurrent({
    enabled: explicitFemLane,
  });
  const latestBuild = useMeshBuildLatestSuccessful({
    enabled: explicitFemLane,
  });
  const summary = useMeshSummaryResource({
    enabled: explicitFemLane,
  });
  const manifest = useMeshSharedDomainManifestResource({
    enabled: explicitFemLane,
  });
  const sharedQuality = useMeshSharedDomainQualityResource({
    enabled: explicitFemLane && state.open,
  });
  const regionDiagnostics = useModelRegionDiagnosticsResource({
    enabled: explicitFemLane && state.open,
  });
  const geometryDiagnostics = useSafeGeometryDiagnosticsResource({
    enabled: explicitFemLane && state.open,
  });

  const inputRecord = asRecord(state.request?.input);
  const target = asRecord(inputRecord?.mesh_target);
  const objectId = typeof target?.object_id === "string" ? target.object_id : null;
  const scene = useSceneResource({ enabled: state.open });
  const fdmDomain = useDomainMetaResource({ enabled: state.open && lane === "fdm" });
  const fdmMembership = useFdmRegionMembershipResource({
    enabled: state.open && lane === "fdm",
  });
  const objectPolicy = useObjectMeshPolicyResource(objectId, {
    enabled: explicitFemLane && Boolean(objectId),
  });
  const universePolicy = useUniverseMeshPolicyResource({
    enabled: explicitFemLane,
  });
  // Always enable shared-domain policy on FEM lane so inherited sizing, order,
  // and optimizer defaults are resolved for both shared-domain and object builds.
  const sharedPolicy = useMeshSharedDomainPolicyResource({
    enabled: explicitFemLane,
  });

  const sceneObjects = useMemo(
    () => (Array.isArray(scene.data?.objects) ? scene.data.objects : []),
    [scene.data],
  );
  const sceneRegions = useMemo(() => {
    const collected: Array<{
      id?: string | null;
      mesh_policy?: Record<string, unknown> | null;
      name?: string | null;
      owner_object_id?: string | null;
      realization_policy?: string | null;
      region_id?: string | null;
    }> = [];
    for (const obj of sceneObjects) {
      const objRec = asRecord(obj);
      const objRegions = Array.isArray(objRec?.regions) ? objRec.regions : [];
      for (const rawReg of objRegions) {
        const regRec = asRecord(rawReg);
        if (!regRec) continue;
        collected.push({
          id: typeof regRec.id === "string" ? regRec.id : null,
          mesh_policy: asRecord(regRec.mesh_policy),
          name: typeof regRec.name === "string" ? regRec.name : null,
          owner_object_id:
            typeof regRec.owner_object_id === "string"
              ? regRec.owner_object_id
              : obj.id,
          realization_policy:
            typeof regRec.realization_policy === "string"
              ? regRec.realization_policy
              : null,
          region_id: typeof regRec.region_id === "string" ? regRec.region_id : null,
        });
      }
    }
    const topRegions = asRecord(scene.data)?.regions;
    if (Array.isArray(topRegions)) {
      for (const rawReg of topRegions) {
        const regRec = asRecord(rawReg);
        if (!regRec) continue;
        collected.push({
          id: typeof regRec.id === "string" ? regRec.id : null,
          mesh_policy: asRecord(regRec.mesh_policy),
          name: typeof regRec.name === "string" ? regRec.name : null,
          owner_object_id:
            typeof regRec.owner_object_id === "string"
              ? regRec.owner_object_id
              : null,
          realization_policy:
            typeof regRec.realization_policy === "string"
              ? regRec.realization_policy
              : null,
          region_id: typeof regRec.region_id === "string" ? regRec.region_id : null,
        });
      }
    }
    return collected;
  }, [scene.data, sceneObjects]);

  const requestedPolicyKey = JSON.stringify(
    objectId
      ? {
          override: objectPolicy.data?.config ?? null,
          shared_domain: sharedPolicy.data?.config ?? null,
          universe: universePolicy.data?.config ?? null,
        }
      : {
          objects: sceneObjects.map((obj) => ({
            id: obj.id,
            mesh_config: resolveSceneObjectMeshConfig(obj),
          })),
          regions: sceneRegions.map((reg) => {
            const rec = asRecord(reg);
            return {
              id: rec?.region_id ?? rec?.id ?? null,
              mesh_policy: rec?.mesh_policy ?? null,
              realization_policy: rec?.realization_policy ?? null,
            };
          }),
          shared_domain: sharedPolicy.data?.config ?? null,
          universe: universePolicy.data?.config ?? null,
        },
  );

  const resourceSceneRevision =
    typeof scene.data?.revision === "number"
      ? scene.data.revision
      : typeof scene.data?.scene_revision === "number"
        ? scene.data.scene_revision
        : null;
  // Preflight may use a scene revision only when the resource and status
  // projections agree. Taking the maximum would allow an old scene snapshot
  // to authorize a build against a newer session revision.
  const statusSceneRevision = runtimeStatus?.resources.scene_revision;
  const sceneRevision = resolveMeshBuildSceneRevision(
    resourceSceneRevision,
    statusSceneRevision,
  );
  const requestedSceneRevision =
    typeof inputRecord?.scene_revision === "number"
      ? inputRecord.scene_revision
      : null;
  const fdmPreflight = fdmGridPreflightState(
    requestedSceneRevision,
    resourceSceneRevision,
    statusSceneRevision,
  );
  const policyLoaded = objectId
    ? objectPolicy.status === "ready" &&
      universePolicy.status === "ready" &&
      sharedPolicy.status === "ready"
    : universePolicy.status === "ready" && sharedPolicy.status === "ready";
  const qualityGenerationChanged = state.request?.commandId === "mesh.refine-worst-quality-element" &&
    !matchesQualityRefinementGeneration(
      inputRecord?.mesh_options, runtimeStatus,
      manifest.status === "ready" && !manifest.refreshError ? manifest.data : null,
    );
  const computedSnapshot = useMemo(() => {
    if (lane === "fdm") {
      if (
        !state.request?.requestId ||
        fdmPreflight !== "current" ||
        requestedSceneRevision === null ||
        !runtimeStatus
      ) {
        return null;
      }
      return {
        requestId: state.request.requestId,
        sceneRevision: requestedSceneRevision,
        meshRevision: runtimeStatus.resources.mesh_revision,
        policyKey: requestedPolicyKey,
        previousSnapshot: null,
        objectPolicyConfig: null,
        sharedPolicyConfig: null,
        universePolicyConfig: null,
        stats: {
          build: null,
          manifest: null,
          quality: null,
        },
      };
    }

    const isReadyOrNotBuilt = (resource: { status: string; error?: unknown }) => {
      if (resource.status === "ready") return true;
      if (resource.status === "error") {
        const err = resource.error as { code?: string } | null;
        const code = typeof err?.code === "string" ? err.code.toLowerCase() : "";
        if (
          code === "no_mesh_yet" ||
          code === "mesh_not_built" ||
          code === "mesh_not_found"
        ) {
          return true;
        }
      }
      return false;
    };

    if (
      !state.request?.requestId ||
      !policyLoaded ||
      sceneRevision == null ||
      !runtimeStatus ||
      !isReadyOrNotBuilt(summary) ||
      !isReadyOrNotBuilt(latestBuild) ||
      !isReadyOrNotBuilt(manifest) ||
      !isReadyOrNotBuilt(sharedQuality)
    ) {
      return null;
    }
    const previousSnapshot = asRecord(
      asRecord(latestBuild.data?.last_success)?.canonical_policy_snapshot,
    );
    return {
      requestId: state.request.requestId,
      sceneRevision,
      meshRevision: runtimeStatus.resources.mesh_revision,
      policyKey: requestedPolicyKey,
      previousSnapshot: previousSnapshot
        ? asRecord(structuredClone(previousSnapshot))
        : null,
      objectPolicyConfig: objectId
        ? asRecord(structuredClone(objectPolicy.data?.config ?? null))
        : null,
      sharedPolicyConfig: asRecord(
        structuredClone(sharedPolicy.data?.config ?? null),
      ),
      universePolicyConfig: asRecord(
        structuredClone(universePolicy.data?.config ?? null),
      ),
      stats: {
        build:
          latestBuild.status === "ready"
            ? asRecord(structuredClone(latestBuild.data))
            : null,
        manifest:
          manifest.status === "ready"
            ? asRecord(structuredClone(manifest.data))
            : null,
        quality:
          sharedQuality.status === "ready"
            ? asRecord(structuredClone(sharedQuality.data))
            : null,
      },
    };
  }, [
    lane,
    state.request,
    policyLoaded,
    fdmPreflight,
    requestedSceneRevision,
    sceneRevision,
    runtimeStatus,
    summary,
    latestBuild,
    manifest,
    sharedQuality,
    objectId,
    objectPolicy.data?.config,
    sharedPolicy.data?.config,
    universePolicy.data?.config,
    requestedPolicyKey,
  ]);

  const stableSnapshotBefore = snapshotBefore ?? computedSnapshot;
  const snapshotCurrent =
    stableSnapshotBefore !== null &&
    !qualityGenerationChanged &&
    stableSnapshotBefore.sceneRevision === sceneRevision &&
    stableSnapshotBefore.meshRevision === runtimeStatus?.resources.mesh_revision &&
    stableSnapshotBefore.policyKey === requestedPolicyKey;
  const currentSnapshot = state.open ? stableSnapshotBefore : null;

  const importingMesh = explicitFemLane && hasExplicitDomainMesh(scene.data);
  const objectDisplayName = useMemo(
    () => (objectId ? resolveObjectDisplayName(objectId, sceneObjects) : null),
    [objectId, sceneObjects],
  );

  const diffRows = useMemo(
    () =>
      explicitFemLane && !importingMesh
        ? buildFemPolicyDiffRows({
            objectDisplayName,
            objectId,
            objectPolicyConfig:
              currentSnapshot?.objectPolicyConfig ??
              asRecord(objectPolicy.data?.config),
            previousSnapshot: currentSnapshot?.previousSnapshot ?? null,
            sceneObjects,
            sceneRegions,
            sharedPolicyConfig:
              currentSnapshot?.sharedPolicyConfig ??
              asRecord(sharedPolicy.data?.config),
            universePolicyConfig:
              currentSnapshot?.universePolicyConfig ??
              asRecord(universePolicy.data?.config),
          })
        : [],
    [
      currentSnapshot?.objectPolicyConfig,
      currentSnapshot?.previousSnapshot,
      currentSnapshot?.sharedPolicyConfig,
      currentSnapshot?.universePolicyConfig,
      explicitFemLane,
      importingMesh,
      objectDisplayName,
      objectId,
      objectPolicy.data?.config,
      sceneObjects,
      sceneRegions,
      sharedPolicy.data?.config,
      universePolicy.data?.config,
    ],
  );

  const fdmPolicy = asRecord(asRecord(asRecord(scene.data)?.study)?.fdm);
  const geometryBounds = useMemo(() => {
    if (sceneObjects.length === 0) return null;
    return unionFdmMagneticObjectBounds(
      sceneObjects
        .filter((obj) => obj.role == null || obj.role === "magnet")
        .map((obj) => authoredObjectBounds(obj)),
    );
  }, [sceneObjects]);

  const authoredFdmCell = tuple3(
    Array.isArray(fdmPolicy?.default_cell)
      ? fdmPolicy.default_cell.filter((v): v is number => typeof v === "number")
      : null,
  );
  const requestedGridShape = tuple3(fdmPolicy?.grid_shape);
  const countModeSpacing = resolveFdmCellSpacingFromShape(
    geometryBounds,
    requestedGridShape,
  );
  const hasPendingAuthoredGrid =
    refreshingFdmPlan &&
    (authoredFdmCell !== null || countModeSpacing !== null);
  const gridSpacing =
    requestedGridShape !== null
      ? countModeSpacing
      : hasPendingAuthoredGrid
        ? authoredFdmCell
        : tuple3(fdmDomain.data?.grid?.spacing) ??
          authoredFdmCell ??
          countModeSpacing;
  const gridShape =
    requestedGridShape ??
    (hasPendingAuthoredGrid ? null : tuple3(fdmDomain.data?.grid?.shape)) ??
    (geometryBounds && gridSpacing && gridSpacing.every((v) => v > 0)
      ? ([
          Math.max(
            1,
            Math.ceil(
              (geometryBounds.max[0] - geometryBounds.min[0]) / gridSpacing[0] -
                1e-9,
            ),
          ),
          Math.max(
            1,
            Math.ceil(
              (geometryBounds.max[1] - geometryBounds.min[1]) / gridSpacing[1] -
                1e-9,
            ),
          ),
          Math.max(
            1,
            Math.ceil(
              (geometryBounds.max[2] - geometryBounds.min[2]) / gridSpacing[2] -
                1e-9,
            ),
          ),
        ] as [number, number, number])
      : null);
  const gridTotalCells = gridShape
    ? gridShape[0] * gridShape[1] * gridShape[2]
    : null;
  const gridMemoryMB =
    gridTotalCells != null ? (gridTotalCells * 4) / (1024 * 1024) : null;

  const targetLabel =
    targetLabelForPendingCommand(
      state.request?.commandId,
      state.request?.input,
      sceneObjects,
    ) ?? targetLabelForBuild(activeBuild.data?.active_build, sceneObjects);

  const regionReasonRows = buildRegionMeshBuildReasonRows(
    regionDiagnostics.data,
  );
  const regionReasonSummary =
    regionReasonRows.length > 0
      ? regionReasonRows
          .map((row) =>
            row.value.charAt(0).toUpperCase() + row.value.slice(1),
          )
          .join("; ")
      : null;

  const currentManifest = currentSnapshot?.stats.manifest ?? null;
  const currentQuality = currentSnapshot?.stats.quality ?? null;
  const currentElementCount =
    asFiniteNumber(currentManifest?.element_count) ??
    asFiniteNumber(asRecord(currentManifest?.topology_counts)?.element_count);

  const heroCards = useMemo(
    () =>
      explicitFemLane
        ? buildFemHeroCards({
            currentManifest,
            currentQuality,
            meshRevision:
              currentSnapshot?.meshRevision ??
              runtimeStatus?.resources.mesh_revision ??
              null,
            objectDisplayName,
            objectId,
            objectPolicy: objectPolicy.data,
            objects: sceneObjects,
            regions: sceneRegions,
            scene: asRecord(scene.data),
            sharedPolicy: sharedPolicy.data,
            universePolicy: universePolicy.data,
          })
        : undefined,
    [
      currentManifest,
      currentQuality,
      currentSnapshot?.meshRevision,
      explicitFemLane,
      objectDisplayName,
      objectId,
      objectPolicy.data,
      runtimeStatus?.resources.mesh_revision,
      scene.data,
      sceneObjects,
      sceneRegions,
      sharedPolicy.data,
      universePolicy.data,
    ],
  );

  const technicalDetails = useMemo(
    () =>
      explicitFemLane
        ? buildTechnicalDetails({
            commandId:
              state.acceptedCommandId ?? state.request?.commandId ?? null,
            hasBaselinePolicy: Boolean(currentSnapshot?.previousSnapshot),
            manifest: currentManifest,
            meshRevision:
              currentSnapshot?.meshRevision ??
              runtimeStatus?.resources.mesh_revision ??
              null,
            objectId,
            sceneRevision: currentSnapshot?.sceneRevision ?? sceneRevision,
          })
        : [],
    [
      currentManifest,
      currentSnapshot?.meshRevision,
      currentSnapshot?.previousSnapshot,
      currentSnapshot?.sceneRevision,
      explicitFemLane,
      objectId,
      runtimeStatus?.resources.mesh_revision,
      sceneRevision,
      state.acceptedCommandId,
      state.request?.commandId,
    ],
  );

  const liveProgress = useMemo(
    () =>
      explicitFemLane && state.phase === "submitting"
        ? buildLiveMeshBuildProgress(asRecord(activeBuild.data))
        : null,
    [activeBuild.data, explicitFemLane, state.phase],
  );

  const snapshotRows = buildMeshSnapshotRows({
    current: currentSnapshot?.stats ?? {
      build: asRecord(latestBuild.data),
      manifest: null,
      quality: null,
    },
    next: {
      build: asRecord(activeBuild.data),
      manifest: asRecord(manifest.data),
      quality: asRecord(sharedQuality.data),
    },
  });

  useEffect(() => {
    const offRequested = kernel.bus.on(
      "mesh:build-confirm-requested",
      (request) => {
        const previous = stateRef.current;
        if (previous.request?.requestId && previous.phase === "pre-build") {
          kernel.bus.emit("mesh:build-confirm-resolved", {
            requestId: previous.request.requestId,
            confirmed: false,
          });
        }
        captureSnapshot(null);
        dispatch({ type: "request", request });
      },
    );
    const offRestore = kernel.bus.on(
      "mesh:build-observation-requested",
      (event) => {
        captureSnapshot(null);
        dispatch({ type: "restore", event });
      },
    );
    const offSubmitted = kernel.bus.on("mesh:build-submitted", (event) =>
      dispatch({ type: "accepted", event }),
    );
    const offObserved = kernel.bus.on("mesh:build-observed", (event) =>
      dispatch({ type: "observed", event }),
    );
    const offRendered = kernel.bus.on("mesh:topology-rendered", (event) =>
      dispatch({ type: "rendered", revision: event.meshRevision }),
    );
    return () => {
      offRequested();
      offRestore();
      offSubmitted();
      offObserved();
      offRendered();
    };
  }, [kernel.bus]);

  useEffect(() => {
    if (
      state.phase === "pre-build" &&
      snapshotBefore === null &&
      computedSnapshot !== null
    ) {
      captureSnapshot(computedSnapshot);
    }
  }, [computedSnapshot, snapshotBefore, state.phase]);

  function closeDialog(): void {
    if (state.phase === "pre-build" && state.request?.requestId) {
      kernel.bus.emit("mesh:build-confirm-resolved", {
        requestId: state.request.requestId,
        confirmed: false,
      });
    }
    dispatch({ open: false, type: "open" });
  }

  const activeBuildOperation = isFdmGridBuildRequest
    ? fdmGridBuildOperation
    : buildOperation;

  const fdmGridSizingMismatch = isFdmGridBuildRequest
    ? fdmGridExtentMismatch(geometryBounds, gridSpacing)
    : null;
  const fdmPhysicsBlock =
    isFdmGridBuildRequest && scene.status === "ready"
      ? fdmPhysicsBlockReason(scene.data)
      : null;
  const airboxPreflightReady =
    !explicitFemLane ||
    (scene.status === "ready" && universePolicy.status === "ready");
  const airboxBlockReason =
    explicitFemLane && airboxPreflightReady
      ? femMeshAirboxBlockReason(
          scene.data,
          universePolicy.data,
          geometryDiagnostics.data,
        )
      : null;
  const sceneRevisionMismatch =
    explicitFemLane &&
    resourceSceneRevision !== null &&
    typeof statusSceneRevision === "number" &&
    resourceSceneRevision !== statusSceneRevision;
  const isStale =
    (stableSnapshotBefore !== null && !snapshotCurrent) ||
    sceneRevisionMismatch ||
    (isFdmGridBuildRequest && fdmPreflight === "stale");
  const isReady =
    snapshotCurrent &&
    activeBuildOperation.enabled &&
    airboxPreflightReady &&
    !airboxBlockReason &&
    !fdmGridSizingMismatch &&
    !fdmPhysicsBlock;
  const isRebuild = isFdmGridBuildRequest
    ? (fdmMembership.data?.region_membership_revision ?? 0) > 0
    : Boolean(currentManifest);

  const headerStatusBadge: {
    label: string;
    variant: "success" | "accent" | "warning" | "danger" | "secondary";
  } | null = !explicitFemLane && !isFdmGridBuildRequest
    ? null
    : state.phase === "post-build"
      ? { label: "Complete", variant: "success" }
      : state.phase === "error"
        ? { label: "Failed", variant: "danger" }
        : state.phase === "submitting"
          ? { label: "Building…", variant: "accent" }
          : state.phase === "waiting"
            ? { label: "Paused", variant: "warning" }
            : isStale
              ? { label: "Preflight stale", variant: "warning" }
              : !activeBuildOperation.enabled || airboxBlockReason || fdmGridSizingMismatch || fdmPhysicsBlock
                ? { label: "Preflight blocked", variant: "danger" }
                : !isReady
                  ? { label: "Preparing…", variant: "secondary" }
                  : isRebuild
                    ? { label: "Rebuild", variant: "accent" }
                    : { label: "Ready to build", variant: "success" };

  const femGlobalHmaxLabel = useMemo(() => {
    if (!explicitFemLane) return null;
    if (importingMesh) return "From file";
    const automaticMesh = extractSceneAutomaticMesh(scene.data);
    const rawHmax =
      (objectId
        ? asRecord(objectPolicy.data?.config)?.maximum_element_size ??
          asRecord(objectPolicy.data?.config)?.hmax
        : null) ??
      asRecord(sharedPolicy.data?.config)?.maximum_element_size ??
      asRecord(sharedPolicy.data?.config)?.hmax ??
      asRecord(universePolicy.data?.config)?.airbox_hmax ??
      asRecord(universePolicy.data?.config)?.maximum_element_size ??
      asRecord(universePolicy.data?.config)?.hmax;
    if (typeof rawHmax === "string" && rawHmax.trim().toLowerCase() === "auto") {
      return "Automatic";
    }
    const numericHmax =
      typeof rawHmax === "number"
        ? rawHmax
        : typeof rawHmax === "string" && rawHmax.trim() !== ""
          ? Number(rawHmax)
          : NaN;
    if (!Number.isFinite(numericHmax) || numericHmax <= 0) {
      if (objectId ? automaticMesh.bodyObjectIds.has(objectId) : automaticMesh.active) {
        return "Automatic";
      }
      return null;
    }
    if (numericHmax < 1e-6) return `${Number((numericHmax * 1e9).toFixed(2))} nm`;
    if (numericHmax < 1e-3) return `${Number((numericHmax * 1e6).toFixed(2))} µm`;
    if (numericHmax < 1) return `${Number((numericHmax * 1e3).toFixed(2))} mm`;
    return `${Number(numericHmax.toFixed(3))} m`;
  }, [explicitFemLane, importingMesh, objectId, objectPolicy.data?.config, scene.data, sharedPolicy.data?.config, universePolicy.data?.config]);

  function confirmBuild(): void {
    if (
      !state.request?.requestId ||
      !stableSnapshotBefore ||
      !snapshotCurrent ||
      !activeBuildOperation.enabled ||
      !airboxPreflightReady ||
      airboxBlockReason ||
      fdmGridSizingMismatch ||
      fdmPhysicsBlock ||
      state.phase !== "pre-build"
    ) {
      return;
    }
    dispatch({ type: "submitting" });
    kernel.bus.emit("mesh:build-confirm-resolved", {
      requestId: state.request.requestId,
      confirmed: true,
      precondition: {
        scene_revision: stableSnapshotBefore.sceneRevision,
        mesh_revision: stableSnapshotBefore.meshRevision,
      },
    });
  }

  function refreshPreflight(): void {
    captureSnapshot(null);
    sessionStatusRefetch();
    scene.refetch();
    if (!explicitFemLane) return;
    if (objectId) objectPolicy.refetch();
    sharedPolicy.refetch();
    universePolicy.refetch();
    activeBuild.refetch();
    latestBuild.refetch();
    summary.refetch();
    manifest.refetch();
    sharedQuality.refetch();
    regionDiagnostics.refetch();
  }

  const femDialogTitle =
    state.phase === "post-build"
      ? "Mesh Build Complete"
      : state.phase === "error"
        ? "Mesh Build Failed"
        : objectId
          ? "Object Mesh Build"
          : "Shared-Domain Mesh Build";

  const femDialogDescription =
    state.phase === "post-build"
      ? "Compare the newly published mesh topology and quality metrics against the previous baseline."
      : state.phase === "submitting"
        ? "Meshing pipeline is running. Progress updates automatically as each stage completes."
        : importingMesh
          ? "Build reads the supplied mesh. Local sizing rules apply only to meshes generated from geometry."
          : objectId
          ? `Review effective sizing, topology, and policy changes for ${objectDisplayName ?? targetLabel}.`
          : "Review domain sizing, topology, and policy changes before generating the FEM mesh.";

  const useCompactWidth = isFdmGridBuildRequest || !explicitFemLane;

  return (
    <Dialog
      open={state.open}
      onOpenChange={(open) => {
        if (!open) closeDialog();
      }}
    >
      <DialogContent
        aria-describedby="fm-mesh-build-dialog-description"
        className={
          useCompactWidth
            ? "fm-mesh-build-confirm-dialog fm-mesh-build-confirm-dialog--compact"
            : "fm-mesh-build-confirm-dialog"
        }
      >
        <DialogHeader className="fm-mesh-build-confirm__header">
          <div className="flex items-center justify-between gap-3">
            <div className="flex min-w-0 items-center gap-2.5">
              {explicitFemLane ? (
                <span
                  aria-hidden="true"
                  className="fm-mesh-build-confirm__header-icon"
                >
                  {objectId ? <Box size={15} /> : <Grid3x3 size={15} />}
                </span>
              ) : null}
              <DialogTitle>
                {isFdmGridBuildRequest
                  ? state.phase === "post-build"
                    ? "FDM Grid Build Complete"
                    : state.phase === "error"
                      ? "FDM Grid Build Failed"
                      : "FDM Grid Build Confirmation"
                  : !explicitFemLane
                    ? lane === "fdm"
                      ? "FDM Grid & Mask Refresh"
                      : "FEM Mesh Controls Unavailable"
                    : femDialogTitle}
              </DialogTitle>
              {headerStatusBadge ? (
                <Badge
                  className="shrink-0"
                  variant={headerStatusBadge.variant}
                >
                  {headerStatusBadge.label}
                </Badge>
              ) : null}
            </div>
            <DialogClose asChild>
              <Button
                aria-label="Close mesh build dialog"
                size="icon"
                type="button"
                variant="ghost"
              >
                <X aria-hidden="true" size={15} />
              </Button>
            </DialogClose>
          </div>
          <DialogDescription id="fm-mesh-build-dialog-description">
            {isFdmGridBuildRequest
              ? "Review the structured grid resolution and scene extents before materializing masks."
              : importingMesh
              ? "Build reads the supplied mesh. Local sizing rules apply only to meshes generated from geometry."
              : explicitFemLane
                ? femDialogDescription
                : unavailableMessage}
          </DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body fm-mesh-build-confirm__body">
          {explicitFemLane ? (
            <MeshBuildConfirmDialogContent
              commandId={
                state.acceptedCommandId ?? state.request?.commandId ?? null
              }
              commandStatus={state.lastCommandStatus}
              currentElementCount={currentElementCount}
              currentSummary={[]}
              diffRows={diffRows}
              errorMessage={state.errorMessage}
              heroCards={heroCards}
              hideFooter
              isRebuild={isRebuild}
              liveProgress={liveProgress}
              mode={state.phase}
              objectsCount={sceneObjects.length}
              postBuildRows={snapshotRows}
              ready={
                snapshotCurrent &&
                buildOperation.enabled &&
                airboxPreflightReady &&
                !airboxBlockReason
              }
              regionReasonSummary={regionReasonSummary}
              rendered={state.lastCommandStatus === "rendered"}
              sceneRevision={sceneRevision}
              stale={isStale}
              preflightBlockReason={qualityGenerationChanged
                ? "The mesh generation changed or is unavailable. Reopen Quality Gates to refresh the ranking."
                : airboxBlockReason}
              globalHmaxLabel={femGlobalHmaxLabel}
              targetLabel={targetLabel}
              technicalDetails={technicalDetails}
              onApplyBuild={() => {
                void confirmBuild();
              }}
              onCancel={closeDialog}
              onConfigureAirbox={() => {
                closeDialog();
                kernel.selection.set(
                  {
                    kind: "airbox.mesh.parameters",
                    label: "Mesh Parameters",
                    nodeId: "model:airbox:mesh:parameters",
                    objectId: null,
                    ref: null,
                  },
                  "inspector",
                );
              }}
              onOpenMeshJobs={() => {
                closeDialog();
                openMeshBuildDiagnostics(kernel);
              }}
              onRefresh={refreshPreflight}
              onResumeObservation={() => {
                dispatch({ type: "submitting" });
                void resumeMeshBuildObservation(
                  createCommandContext(
                    state.request?.source ?? "inspector",
                    kernel,
                  ),
                );
              }}
            />
          ) : isFdmGridBuildRequest ? (
            <FdmGridBuildConfirmContent
              commandId={
                state.acceptedCommandId ??
                state.request?.commandId ??
                "grid.build-fdm"
              }
              commandStatus={state.lastCommandStatus}
              errorMessage={state.errorMessage}
              geometryBounds={geometryBounds}
              gridExtentMismatch={fdmGridSizingMismatch}
              gridMemoryMB={gridMemoryMB}
              gridShape={gridShape}
              gridSpacing={gridSpacing}
              hideFooter
              membershipRevision={
                fdmMembership.data?.region_membership_revision ?? null
              }
              mode={state.phase}
              objectsCount={sceneObjects.length}
              physicsBlockReason={fdmPhysicsBlock}
              ready={
                snapshotCurrent &&
                fdmGridBuildOperation.enabled &&
                !fdmGridSizingMismatch &&
                !fdmPhysicsBlock
              }
              rendered={state.lastCommandStatus === "rendered"}
              sceneRevision={sceneRevision}
              stale={isStale}
              totalCells={gridTotalCells}
              onApplyBuild={() => {
                void confirmBuild();
              }}
              onCancel={closeDialog}
              onConfigurePhysics={() => {
                closeDialog();
                kernel.selection.set(
                  {
                    kind: "physics.scope.global",
                    label: "Global Physics",
                    nodeId: "model:physics:global",
                    objectId: null,
                    ref: null,
                  },
                  "inspector",
                );
              }}
              onEditGridSizing={() => {
                closeDialog();
                kernel.selection.set(
                  {
                    kind: "mesh.root",
                    label: "Mesh",
                    nodeId: "model:mesh",
                    objectId: null,
                    ref: null,
                  },
                  "inspector",
                );
              }}
              onOpenMeshOverview={() => {
                closeDialog();
                openMeshBuildDiagnostics(kernel);
              }}
            />
          ) : (
            <section
              aria-label={
                lane === "fdm"
                  ? "FDM grid and mask refresh unavailable"
                  : "FEM mesh controls unavailable"
              }
              className="fm-mesh-build-confirm__section fm-mesh-build-confirm__banner"
              data-command-unavailable-reason={
                lane === "fdm"
                  ? FDM_MESH_COMMAND_NOT_APPLICABLE_REASON
                  : UNKNOWN_MESH_COMMAND_LANE_REASON
              }
            >
              <h3 className="fm-mesh-build-confirm__section-title">
                {lane === "fdm"
                  ? "Structured-grid lifecycle"
                  : "Structured-grid lane"}
              </h3>
              <p className="fm-mesh-build-confirm__empty">
                {unavailableMessage}
              </p>
              {lane === "fdm" ? (
                <p className="fm-mesh-build-confirm__empty">
                  Grid dimensions and membership masks are materialized by the
                  resolved execution plan; this dialog never substitutes FEM
                  mesh policy controls for them.
                </p>
              ) : null}
            </section>
          )}
        </div>
        <DialogFooter className="fm-mesh-build-confirm__footer">
          {explicitFemLane ? (
            <MeshBuildConfirmFooter
              isRebuild={isRebuild}
              mode={state.phase}
              ready={
                snapshotCurrent &&
                buildOperation.enabled &&
                airboxPreflightReady &&
                !airboxBlockReason
              }
              stale={isStale}
              onApplyBuild={() => {
                void confirmBuild();
              }}
              onCancel={closeDialog}
              onOpenMeshJobs={() => {
                closeDialog();
                openMeshBuildDiagnostics(kernel);
              }}
              onRefresh={refreshPreflight}
              onResumeObservation={() => {
                dispatch({ type: "submitting" });
                void resumeMeshBuildObservation(
                  createCommandContext(
                    state.request?.source ?? "inspector",
                    kernel,
                  ),
                );
              }}
            />
          ) : isFdmGridBuildRequest ? (
            <FdmGridBuildConfirmFooter
              mode={state.phase}
              ready={
                snapshotCurrent &&
                fdmGridBuildOperation.enabled &&
                !fdmGridSizingMismatch &&
                !fdmPhysicsBlock
              }
              onApplyBuild={() => {
                void confirmBuild();
              }}
              onCancel={closeDialog}
              onOpenMeshOverview={() => {
                closeDialog();
                openMeshBuildDiagnostics(kernel);
              }}
            />
          ) : (
            <Button
              size="sm"
              type="button"
              variant="secondary"
              onClick={closeDialog}
            >
              Close
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function targetLabelForPendingCommand(
  commandId: string | undefined,
  input: unknown,
  sceneObjects: readonly { id?: string | null; name?: string | null }[],
): string | null {
  if (commandId === "mesh.build-shared-domain") return "Shared-domain mesh";
  if (commandId === "mesh.refine-worst-quality-element") {
    return "Save a local rule at the worst element and rebuild the shared FEM domain";
  }
  if (commandId === "grid.build-fdm") return "FDM structured grid & masks";
  if (commandId === "mesh.build-selected") {
    const inputRecord = asRecord(input);
    const target = asRecord(inputRecord?.mesh_target) ?? asRecord(inputRecord?.target);
    const objectId = typeof target?.object_id === "string" ? target.object_id :
      typeof inputRecord?.object_id === "string" ? inputRecord.object_id : null;
    return `Shared FEM domain · selected policy: ${resolveObjectDisplayName(objectId, sceneObjects)}`;
  }
  return null;
}

function targetLabelForBuild(
  value: unknown,
  sceneObjects: readonly { id?: string | null; name?: string | null }[],
): string {
  const record = asRecord(value);
  const target = asRecord(record?.mesh_target) ?? asRecord(record?.target);
  const kind = text(target?.kind ?? record?.target_kind, "mesh");
  if (kind === "object_mesh") {
    const rawId =
      typeof target?.object_id === "string"
        ? target.object_id
        : typeof record?.object_id === "string"
          ? record.object_id
          : null;
    return resolveObjectDisplayName(rawId, sceneObjects);
  }
  if (kind === "study_domain" || kind === "shared_domain") {
    return "Shared-domain mesh";
  }
  return "Shared-domain mesh";
}

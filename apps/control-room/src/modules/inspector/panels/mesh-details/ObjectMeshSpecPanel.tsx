"use client";

import {
  Activity,
  Box,
  Gauge,
  Grid3x3,
  History,
  Layers,
  Ruler,
  Settings2,
  SlidersHorizontal,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";

import {
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
} from "@/kernel/api/apiPaths";
import type { JsonObject } from "@/kernel/api/apiTypes";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";
import * as meshPolicyResourceCache from "@/kernel/resources/meshPolicyResourceCache";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import * as sessionStatusHooks from "@/kernel/resources/useSessionStatus";
import {
  normalizeMeshBuildHistory,
  type MeshBuildHistoryEntry,
} from "@/shared/domain/mesh/meshBuildHistory";
import { resolveMeshBuildFreshness } from "@/shared/domain/mesh/meshBuildFreshness";
import { normalizeMeshQualityStatistics } from "@/shared/domain/mesh/qualityStatistics";
import { Button } from "@/shared/ui/Button";

import type { InspectorPanelProps } from "../../inspectorTypes";
import { LENGTH_UNITS } from "../../inspectors/mesh/meshShared";
import type { InspectorNotice, InspectorSpec } from "../../template";
import {
  resolveFdmObjectMeshInspectorModel,
  type FdmObjectMeshInspectorResources,
} from "../fdmMeshInspectorModel";
import type { MeshSizeDistributionHoverBin } from "../MeshQualityChart";
import { asRecord, recordField } from "../MeshResourceView";
import { emitMeshSizeHistogramHover } from "../meshSizeHistogramHover";
import {
  buildObjectMeshPolicyReplaceRequest,
  clearObjectMeshStrategyFromConfig,
  draftFromObjectMeshPolicyResource,
  nodePlaneCount,
  objectMeshPolicyJsonError,
  resolveObjectMeshTopologyCapabilities,
  updateObjectMeshPolicyDraft,
  validateObjectMeshTopologyCapabilities,
  type ObjectMeshPolicyDraft,
} from "../ObjectMeshPolicyPanelModel";
import {
  formatCountClean,
  MeshBuildHistorySpecView,
  MeshQualityStatisticsSpecView,
  sanitizeMeshDisplayText,
} from "./MeshQualityAndHistorySpecViews";
import { AutomaticMeshPreparationControl } from "./AutomaticMeshPreparationControl";
import { SpecInspectorHost } from "./SpecInspectorHost";
import { useFreshAutomaticMeshSettings } from "./useFreshAutomaticMeshSettings";
import {
  automaticBodyDraftPatch,
  automaticMeshTargetsMet,
  automaticRefinementSummary,
  hasAutomaticBodyIntent,
} from "./automaticMeshPreparationSettings";

function safeModField<M extends object, K extends keyof M>(
  mod: M,
  key: K,
): M[K] | undefined {
  return key in mod ? mod[key] : undefined;
}

const SESSION_STATUS_KEY =
  safeModField(sessionStatusHooks, "SESSION_STATUS_RESOURCE_KEY") ??
  "/session/status";

const useSafeObjectMeshReportResource =
  safeModField(geometryLifecycleResources, "useObjectMeshReportResource") ??
  ((_id: string | null | undefined, _opts?: { enabled?: boolean }) =>
    emptyResource<{ report?: unknown }>());
const useSafeObjectMeshSizeFieldResource =
  safeModField(geometryLifecycleResources, "useObjectMeshSizeFieldResource") ??
  ((_id: string | null | undefined, _opts?: { enabled?: boolean }) =>
    emptyResource<{ size_field?: unknown }>());
const useSafeObjectTopologyResource =
  safeModField(geometryLifecycleResources, "useObjectTopologyResource") ??
  ((_id: string | null | undefined, _opts?: { enabled?: boolean }) =>
    emptyResource<{
      boundaryFaceCount?: number;
      elementCount?: number;
      nodeCount?: number;
    }>());
const useSafeMeshCapabilitiesResource =
  safeModField(geometryLifecycleResources, "useMeshCapabilitiesResource") ??
  ((_opts?: { enabled?: boolean }) =>
    emptyResource<{ mesh_capabilities?: Record<string, unknown> }>());
const useSafeMeshBuildHistoryResource =
  safeModField(geometryLifecycleResources, "useMeshBuildHistoryResource") ??
  ((_opts?: { enabled?: boolean }) =>
    emptyResource<{ entries?: unknown[]; history?: unknown }>());
const useSafeMeshSharedDomainManifestResource =
  safeModField(geometryLifecycleResources, "useMeshSharedDomainManifestResource") ??
  ((_opts?: { enabled?: boolean }) => emptyResource<Record<string, unknown>>());
const useSafeFdmRegionMembershipResource =
  safeModField(geometryLifecycleResources, "useFdmRegionMembershipResource") ??
  ((_opts?: { enabled?: boolean }) => emptyResource<never>());
const useSafeFdmRegionMembershipBinaryResource =
  safeModField(
    geometryLifecycleResources,
    "useFdmRegionMembershipBinaryResource",
  ) ??
  ((_url?: string, _opts?: { enabled?: boolean }) => emptyResource<never>());

function emptyResource<T>() {
  return {
    data: null as T | null,
    error: null,
    refetch: () => Promise.resolve(null),
    revision: 0,
    status: "ready" as const,
  };
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

function asNumber(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim()) {
    const parsed = Number(value.trim());
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function formatLengthSmartLocal(meters: number | null | undefined): string | null {
  if (meters === null || meters === undefined || !Number.isFinite(meters)) return null;
  const abs = Math.abs(meters);
  if (abs === 0) return "0 nm";
  if (abs < 1e-6) return `${Number((meters * 1e9).toFixed(2))} nm`;
  if (abs < 1e-3) return `${Number((meters * 1e6).toFixed(2))} µm`;
  if (abs < 1) return `${Number((meters * 1e3).toFixed(3))} mm`;
  return `${Number(meters.toFixed(4))} m`;
}

const OBJECT_MESH_LENGTH_KEYS = [
  "maximumElementSize",
  "minimumElementSize",
  "boundaryLayerThickness",
  "interfaceMaximumElementSize",
  "interfaceThickness",
  "coreRelaxationMaximumElementSize",
  "coreRelaxationSurfaceMaximumElementSize",
  "coreRelaxationSurfaceDistance",
  "coreRelaxationEdgeMaximumElementSize",
  "coreRelaxationEdgeDistance",
  "manualBoxSizeFieldVIn",
  "manualBoxSizeFieldVOut",
  "manualBoxSizeFieldXMin",
  "manualBoxSizeFieldXMax",
  "manualBoxSizeFieldYMin",
  "manualBoxSizeFieldYMax",
  "manualBoxSizeFieldZMin",
  "manualBoxSizeFieldZMax",
  "edgeMaximumElementSize",
  "edgeThickness",
  "cornerMaximumElementSize",
  "cornerExtent",
] as const;

type ObjectMeshLengthKey = (typeof OBJECT_MESH_LENGTH_KEYS)[number];
const OBJECT_MESH_LENGTH_KEY_SET = new Set<string>(OBJECT_MESH_LENGTH_KEYS);

export type ObjectMeshSpecDraft = Omit<ObjectMeshPolicyDraft, ObjectMeshLengthKey> & {
  [K in ObjectMeshLengthKey]: number | null;
} & {
  policyMode: "inherit" | "custom";
};

function toSpecDraft(draft: ObjectMeshPolicyDraft): ObjectMeshSpecDraft {
  const next: Record<string, unknown> = {
    ...draft,
    policyMode: draft.present ? "custom" : "inherit",
  };
  for (const key of OBJECT_MESH_LENGTH_KEYS) {
    next[key] = asNumber(draft[key]);
  }
  return next as unknown as ObjectMeshSpecDraft;
}

function toPolicyDraft(draft: ObjectMeshSpecDraft): ObjectMeshPolicyDraft {
  const next: Record<string, unknown> = {
    ...draft,
    present: draft.policyMode === "custom",
  };
  delete next.policyMode;
  for (const key of OBJECT_MESH_LENGTH_KEYS) {
    const val = draft[key];
    next[key] = typeof val === "number" && Number.isFinite(val) ? String(val) : "";
  }
  return next as unknown as ObjectMeshPolicyDraft;
}

const MESH_SIZE_CALIBRATIONS: readonly { label: string; value: string }[] = [
  { label: "Inherited", value: "" },
  { label: "General physics", value: "general_physics" },
  { label: "Micromagnetics static", value: "micromagnetics_static" },
  { label: "Micromagnetics relaxation", value: "micromagnetics_relaxation" },
  { label: "Micromagnetics frequency domain", value: "micromagnetics_frequency_domain" },
  { label: "Magnetostatics dominated", value: "magnetostatics_dominated" },
  { label: "Imported surface cleanup", value: "imported_surface_cleanup" },
];

const MESH_SIZE_PRESETS: readonly { label: string; value: string }[] = [
  { label: "Inherited", value: "" },
  { label: "Extremely fine", value: "extremely_fine" },
  { label: "Extra fine", value: "extra_fine" },
  { label: "Finer", value: "finer" },
  { label: "Fine", value: "fine" },
  { label: "Normal", value: "normal" },
  { label: "Coarse", value: "coarse" },
  { label: "Coarser", value: "coarser" },
  { label: "Extra coarse", value: "extra_coarse" },
  { label: "Extremely coarse", value: "extremely_coarse" },
];

function useActiveMeshLane(): "fdm" | "fem" | "unresolved" {
  const raw = sessionStatusHooks.useSessionStatusSelector(
    (status) => status.data?.domain?.discretization ?? null,
  );
  if (typeof raw !== "string") return "unresolved";
  const normalized = raw.trim().toLowerCase();
  if (normalized === "fdm") return "fdm";
  if (normalized === "fem") return "fem";
  return "unresolved";
}

function createMeshPolicyControllerSlot(): {
  acknowledgeCommitted: () => void;
  set: (ctrl: { acknowledgeCommitted: () => void; requestApply: () => Promise<boolean> }) => void;
} {
  let current: { acknowledgeCommitted: () => void; requestApply: () => Promise<boolean> } | null =
    null;
  return {
    acknowledgeCommitted: () => {
      current?.acknowledgeCommitted();
    },
    set: (ctrl) => {
      current = ctrl;
    },
  };
}

export function ObjectMeshInspectorSpecPanel({
  selection,
}: InspectorPanelProps): ReactNode {
  const kernel = useKernel();
  const sessionScopeKey =
    sessionRequestScopeKey(sessionStatusHooks.useSessionResourceIdentity()) ?? undefined;
  const activeLane = useActiveMeshLane();
  const fdmMode = activeLane === "fdm";
  const femMode = activeLane === "fem";

  const objectId =
    selection.objectId ?? asString(asRecord(selection.ref)?.objectId) ?? "";

  const scene = geometryLifecycleResources.useSceneResource({
    enabled: Boolean(objectId),
  });
  const automaticBodyActive = femMode && hasAutomaticBodyIntent(scene.data, objectId);
  const preparedAutomaticMesh = useFreshAutomaticMeshSettings(
    scene.data,
    automaticBodyActive,
  );
  const automaticBodyReport = useMemo(
    () => automaticBodyActive
      ? automaticBodyDraftPatch(preparedAutomaticMesh, objectId)
      : null,
    [automaticBodyActive, objectId, preparedAutomaticMesh],
  );
  const policyRes = geometryLifecycleResources.useObjectMeshPolicyResource(objectId, {
    enabled: Boolean(objectId) && femMode,
  });
  const qualityRes = geometryLifecycleResources.useObjectMeshQualityResource(objectId, {
    enabled: Boolean(objectId) && femMode,
  });
  const reportRes = useSafeObjectMeshReportResource(objectId, {
    enabled: Boolean(objectId) && femMode,
  });
  const sizeFieldRes = useSafeObjectMeshSizeFieldResource(objectId, {
    enabled: Boolean(objectId) && femMode,
  });
  const topologyRes = useSafeObjectTopologyResource(objectId, {
    enabled: Boolean(objectId) && femMode,
  });
  const capabilitiesRes = useSafeMeshCapabilitiesResource({ enabled: femMode });
  const buildHistoryRes = useSafeMeshBuildHistoryResource({ enabled: femMode });
  const sharedManifestRes = useSafeMeshSharedDomainManifestResource({ enabled: femMode });
  const [controllerSlot] = useState(createMeshPolicyControllerSlot);

  const fdmDomain = geometryLifecycleResources.useDomainMetaResource({
    enabled: fdmMode,
  });
  const fdmMembership = useSafeFdmRegionMembershipResource({
    enabled: fdmMode,
  });
  const fdmMembershipBinary = useSafeFdmRegionMembershipBinaryResource(
    undefined,
    { enabled: fdmMode },
  );

  const fdmModel = useMemo(() => {
    if (!fdmMode) return null;
    const resources: FdmObjectMeshInspectorResources = {
      binary: fdmMembershipBinary as FdmObjectMeshInspectorResources["binary"],
      domain: fdmDomain,
      membership: fdmMembership as FdmObjectMeshInspectorResources["membership"],
    };
    return resolveFdmObjectMeshInspectorModel({
      lane: "fdm",
      objectId,
      resources,
    });
  }, [fdmDomain, fdmMembership, fdmMembershipBinary, fdmMode, objectId]);

  const sceneObject = useMemo(() => {
    const objs = Array.isArray(scene.data?.objects) ? scene.data.objects : [];
    return objs.map(asRecord).find((obj) => asString(obj?.id) === objectId) ?? null;
  }, [objectId, scene.data]);

  const objectName = asString(sceneObject?.name) ?? (objectId || "Object");
  const geometryRec = asRecord(sceneObject?.geometry);
  const geometryKind =
    asString(geometryRec?.geometry_kind) ?? asString(geometryRec?.kind) ?? "Primitive";

  const reportRecord = asRecord(asRecord(reportRes.data)?.report);
  const effectiveTarget = asRecord(
    recordField(reportRecord, "effective_target"),
  ) as JsonObject | null;

  const resource = useMemo(
    () =>
      policyRes.data ?? {
        config: null,
        effective_config: null,
        object_id: objectId,
        revision: 0,
      },
    [objectId, policyRes.data],
  );

  const baseline = useMemo<ObjectMeshSpecDraft>(() => {
    const rawDraft = draftFromObjectMeshPolicyResource(resource, {
      effectiveTarget,
    });
    return toSpecDraft(rawDraft);
  }, [effectiveTarget, resource]);

  const displayBaseline = useMemo<ObjectMeshSpecDraft>(() => {
    if (!automaticBodyActive) return baseline;

    const authored = asRecord(resource.config) ?? {};
    const explicitMinimum =
      asNumber(authored.minimum_element_size) ??
      asNumber(authored.hmin) ??
      null;
    const explicitCurvature = asNumber(authored.curvature_factor);
    const explicitSizeFromCurvature = asNumber(authored.size_from_curvature);
    const explicitNarrowRegions = asNumber(authored.narrow_regions);
    const explicitNarrowResolution = asNumber(authored.narrow_region_resolution);
    const automaticFields: Partial<ObjectMeshSpecDraft> = {
      maximumElementSize: null,
      minimumElementSize: explicitMinimum,
      maximumElementGrowthRate: "",
      curvatureFactor: explicitCurvature === null ? "" : String(explicitCurvature),
      sizeFromCurvature:
        explicitSizeFromCurvature === null ? "" : String(explicitSizeFromCurvature),
      narrowRegions: explicitNarrowRegions === null ? "" : String(explicitNarrowRegions),
      narrowRegionResolution:
        explicitNarrowResolution === null ? "" : String(explicitNarrowResolution),
      transitionDistance: "",
      transitionGrowth: "",
      algorithm2d: "",
      algorithm3d: "",
      optimize: "",
      optimizeIterations: "",
      order: "1",
    };

    return {
      ...baseline,
      ...automaticFields,
      ...(automaticBodyReport ?? {}) as Partial<ObjectMeshSpecDraft>,
    };
  }, [automaticBodyActive, automaticBodyReport, baseline, resource.config]);

  const automaticBodySummary = useMemo(() => {
    if (!automaticBodyActive) return null;
    const body = asRecord(asRecord(preparedAutomaticMesh?.settings.bodies)?.[objectId]);
    const geometryName = asString(body?.geometry_name);
    const refinementSummary = automaticRefinementSummary(body);
    let targetStatus: string;
    if (!preparedAutomaticMesh) {
      targetStatus = "Waiting for FEM preparation."
    } else if (!body) {
      targetStatus = "The current report has no resolved settings for this body.";
    } else if (automaticMeshTargetsMet(preparedAutomaticMesh)) {
      targetStatus = "Preparation targets met.";
    } else {
      targetStatus = "Tolerance missed. Review the preparation report."
    }
    return {
      geometryName,
      refinementSummary,
      settingsAvailable: Boolean(body),
      targetStatus,
    };
  }, [automaticBodyActive, objectId, preparedAutomaticMesh]);

  const [restoredOverrides, setRestoredOverrides] =
    useState<Partial<ObjectMeshSpecDraft> | undefined>(undefined);
  const [statusFeedback, setStatusFeedback] = useState<{
    tone: "info" | "warn" | "err";
    text: string;
  } | null>(null);

  useEffect(() => {
    if (!kernel?.bus?.on || !femMode || !objectId) return;
    const offRestore = kernel.bus.on("mesh:build-history-restore-requested", (event) => {
      if (event.meshTarget !== null && !event.meshTarget.endsWith(`:${objectId}`)) {
        return;
      }
      const objectSnapshots = asRecord(event.snapshot?.objects);
      if (!objectSnapshots || !Object.hasOwn(objectSnapshots, objectId)) return;
      const snapshotValue = objectSnapshots[objectId];
      const objectSnapshot = snapshotValue === null ? null : asRecord(snapshotValue);
      if (snapshotValue !== null && !objectSnapshot) return;
      const restored = toSpecDraft(
        draftFromObjectMeshPolicyResource(
          { ...resource, config: objectSnapshot as JsonObject | null },
          { effectiveTarget },
        ),
      );
      setRestoredOverrides(restored);
      setStatusFeedback({
        text: `Build ${event.buildId ?? event.entryId} restored into draft. Click Apply to persist.`,
        tone: "info",
      });
    });
    if (policyRes.status === "ready") {
      kernel.bus.emit?.("mesh:build-history-editor-ready", {
        target: `object:${objectId}`,
      });
    }
    return () => {
      offRestore();
    };
  }, [
    effectiveTarget,
    femMode,
    kernel.bus,
    objectId,
    policyRes.status,
    resource,
  ]);

  const topologyCapabilities = useMemo(
    () =>
      resolveObjectMeshTopologyCapabilities(
        capabilitiesRes.data as Parameters<
          typeof resolveObjectMeshTopologyCapabilities
        >[0],
      ),
    [capabilitiesRes.data],
  );

  const qualityRaw =
    asRecord(qualityRes.data)?.quality ?? asRecord(qualityRes.data) ?? null;
  const qualityStatistics = useMemo(
    () => normalizeMeshQualityStatistics(qualityRaw),
    [qualityRaw],
  );

  const realizedObjectSizeFields = useMemo(() => {
    const sizeFieldRecord = asRecord(asRecord(sizeFieldRes.data)?.size_field);
    return Array.isArray(recordField(sizeFieldRecord, "size_fields"))
      ? (recordField(sizeFieldRecord, "size_fields") as unknown[])
      : [];
  }, [sizeFieldRes.data]);
  const sizeFieldKinds = useMemo(() => {
    const kinds: string[] = [];
    for (const entry of realizedObjectSizeFields) {
      const k = asString(asRecord(entry)?.kind);
      if (k) kinds.push(k);
    }
    return kinds;
  }, [realizedObjectSizeFields]);

  const buildHistoryEntries = useMemo(() => {
    const rawHistory =
      asRecord(buildHistoryRes.data)?.history ??
      asRecord(buildHistoryRes.data)?.entries ??
      buildHistoryRes.data;
    const all = normalizeMeshBuildHistory(rawHistory);
    if (!objectId) return all;
    return all.filter((entry) => {
      if (!entry.meshTarget || entry.meshTarget === "all") return true;
      if (
        entry.meshTarget === `object:${objectId}` ||
        entry.meshTarget === `object_mesh:${objectId}`
      ) {
        return true;
      }
      const objectSnapshots = asRecord(entry.canonicalPolicySnapshot?.objects);
      return objectSnapshots ? Object.hasOwn(objectSnapshots, objectId) : false;
    });
  }, [buildHistoryRes.data, objectId]);

  const sessionStatusData = sessionStatusHooks.useSessionStatusSelector((s) => s.data);
  const sharedDomainFreshness = useMemo(() => {
    if (!femMode) return null;
    const manifestRec = asRecord(sharedManifestRes.data);
    if (!manifestRec) return null;
    return resolveMeshBuildFreshness({
      manifest: manifestRec,
      sceneRevision: scene.data?.revision ?? null,
      statusMeshRevision: sessionStatusData?.resources?.mesh_revision ?? null,
    });
  }, [femMode, scene.data?.revision, sessionStatusData?.resources?.mesh_revision, sharedManifestRes.data]);

  const buildCommandContext = useCallback(
    (input?: unknown) =>
      createCommandContext("inspector", kernel, {
        ...(input !== undefined ? { input } : {}),
        resourceData: {
          ...(sessionStatusData
            ? {
                [sessionStatusHooks.SESSION_STATUS_RESOURCE_KEY ?? "session:status"]:
                  sessionStatusData,
              }
            : {}),
          ...(scene.data
            ? { [geometryLifecycleResources.SCENE_RESOURCE_KEY]: scene.data }
            : {}),
          ...(capabilitiesRes.data
            ? {
                [geometryLifecycleResources.MESH_CAPABILITIES_RESOURCE_KEY]:
                  capabilitiesRes.data,
              }
            : {}),
        },
        sessionScopeKey: sessionScopeKey ?? null,
        sourceDetail: "object.mesh",
      }),
    [capabilitiesRes.data, kernel, scene.data, sessionScopeKey, sessionStatusData],
  );

  const commandContext = useMemo(() => buildCommandContext(), [buildCommandContext]);

  const persistObjectPolicy = useCallback(
    async (draft: ObjectMeshSpecDraft): Promise<boolean> => {
      if (!objectId) return false;
      const manualDraft = automaticBodyActive
        ? {
            ...draft,
            maximumElementSize: baseline.maximumElementSize,
            minimumElementSize: baseline.minimumElementSize,
            maximumElementGrowthRate: baseline.maximumElementGrowthRate,
            curvatureFactor: baseline.curvatureFactor,
            sizeFromCurvature: baseline.sizeFromCurvature,
            narrowRegions: baseline.narrowRegions,
            narrowRegionResolution: baseline.narrowRegionResolution,
            transitionDistance: baseline.transitionDistance,
            transitionGrowth: baseline.transitionGrowth,
            algorithm2d: baseline.algorithm2d,
            algorithm3d: baseline.algorithm3d,
            optimize: baseline.optimize,
            optimizeIterations: baseline.optimizeIterations,
            order: baseline.order,
          }
        : draft;
      const synced = toPolicyDraft(manualDraft);
      if (synced.present) {
        const capErr = validateObjectMeshTopologyCapabilities(
          synced,
          topologyCapabilities,
        );
        if (capErr) {
          throw new Error(capErr);
        }
      }
      const built = buildObjectMeshPolicyReplaceRequest(synced);
      if ("error" in built) {
        throw new Error(built.error);
      }
      const wireRequest = built.request.config
        ? {
            ...built.request,
            config: { ...built.request.config, mode: "custom" } as JsonObject,
          }
        : { config: null };

      const next = await kernel.api.meshing.replaceObjectPolicy(
        objectId,
        wireRequest,
        sessionScopeKey ? { sessionScopeKey } : undefined,
      );
      const nextRev = typeof next?.revision === "number" ? next.revision : `w5:${Date.now()}`;
      if (sessionScopeKey && next && typeof next.revision === "number") {
        meshPolicyResourceCache.publishCommittedMeshPolicyResource?.(
          kernel.resources,
          geometryLifecycleResources.resolveObjectMeshPolicyResourceKey(objectId),
          sessionScopeKey,
          next,
          kernel.api.resourceCacheScope,
        );
      }
      kernel.resources.invalidate(
        geometryLifecycleResources.resolveObjectMeshPolicyResourceKey(objectId),
        nextRev,
      );
      const resolveReportKey = safeModField(
        geometryLifecycleResources,
        "resolveObjectMeshReportResourceKey",
      );
      if (resolveReportKey) {
        kernel.resources.invalidate(resolveReportKey(objectId), nextRev);
      }
      const resolveQualityKey = safeModField(
        geometryLifecycleResources,
        "resolveObjectMeshQualityResourceKey",
      );
      if (resolveQualityKey) {
        kernel.resources.invalidate(resolveQualityKey(objectId), nextRev);
      }
      const buildCurrentKey = safeModField(
        geometryLifecycleResources,
        "MESH_BUILD_CURRENT_RESOURCE_KEY",
      );
      if (buildCurrentKey) {
        kernel.resources.invalidate(buildCurrentKey, nextRev);
      }
      const buildLatestKey = safeModField(
        geometryLifecycleResources,
        "MESH_BUILD_LATEST_SUCCESSFUL_RESOURCE_KEY",
      );
      if (buildLatestKey) {
        kernel.resources.invalidate(buildLatestKey, nextRev);
      }
      kernel.resources.invalidate(
        geometryLifecycleResources.MESH_SEMANTICS_RESOURCE_KEY,
        nextRev,
      );
      const universePolicyKey = safeModField(
        geometryLifecycleResources,
        "MESH_UNIVERSE_POLICY_RESOURCE_KEY",
      );
      if (universePolicyKey) {
        kernel.resources.invalidate(universePolicyKey, nextRev);
      }
      kernel.resources.invalidate(MODEL_GEOMETRY_VALIDATION_PATH, nextRev);
      kernel.resources.invalidate(MODEL_GEOMETRY_DIAGNOSTICS_PATH, nextRev);
      kernel.resources.invalidate(MODEL_READINESS_PATH, nextRev);
      kernel.resources.invalidate(
        geometryLifecycleResources.SCENE_RESOURCE_KEY,
        nextRev,
      );
      kernel.resources.invalidate(
        SESSION_STATUS_KEY,
        `mesh-policy:object:${objectId}:${String(nextRev)}`,
      );
      setRestoredOverrides(undefined);
      return true;
    },
    [
      kernel.api.meshing,
      kernel.api.resourceCacheScope,
      kernel.resources,
      automaticBodyActive,
      baseline,
      objectId,
      sessionScopeKey,
      setRestoredOverrides,
      topologyCapabilities,
    ],
  );

  const runMeshBuildCommand = useCallback(
    async (
      commandId: "mesh.build-selected" | "mesh.build-shared-domain",
      currentDraft: ObjectMeshSpecDraft,
      baseDraft: ObjectMeshSpecDraft,
    ) => {
      setStatusFeedback(null);
      try {
        if (JSON.stringify(currentDraft) !== JSON.stringify(baseDraft)) {
          const persisted = await persistObjectPolicy(currentDraft);
          if (persisted) {
            controllerSlot.acknowledgeCommitted();
          }
        }
        const ctx =
          commandId === "mesh.build-selected" && objectId
            ? buildCommandContext({ object_id: objectId })
            : buildCommandContext();
        const outcome = await kernel.commands.execute(commandId, ctx);
        if (
          outcome &&
          (outcome.status === "failed" ||
            (outcome.status === "cancelled" && Boolean(outcome.message)))
        ) {
          setStatusFeedback({
            tone: "err",
            text:
              outcome.message ||
              (commandId === "mesh.build-selected"
                ? "Unable to build object mesh."
                : "Unable to build shared-domain mesh."),
          });
        } else if (outcome?.status === "pending" && outcome.message) {
          setStatusFeedback({
            tone: "warn",
            text: outcome.message,
          });
        }
      } catch (error) {
        setStatusFeedback({
          tone: "err",
          text:
            error instanceof Error
              ? error.message
              : "Failed to save object mesh policy or start mesh build.",
        });
      }
    },
    [buildCommandContext, controllerSlot, kernel.commands, objectId, persistObjectPolicy],
  );

  const hoverSizeDistributionBin = useCallback(
    (bin: MeshSizeDistributionHoverBin | null) => {
      emitMeshSizeHistogramHover({
        bin,
        kernel,
        scope: objectId ? { kind: "object", objectId } : { kind: "all" },
      });
    },
    [kernel, objectId],
  );

  const handleAfterFieldChange = useCallback(
    <K extends keyof ObjectMeshSpecDraft & string>(
      key: K,
      value: ObjectMeshSpecDraft[K],
      helpers: {
        draft: ObjectMeshSpecDraft;
        patchDraft: (partial: Partial<ObjectMeshSpecDraft>) => void;
      },
    ) => {
      const basePolicyDraft = toPolicyDraft(helpers.draft);
      if (key === "policyMode") {
        const present = value === "custom";
        const updated = updateObjectMeshPolicyDraft(
          { ...basePolicyDraft, present },
          { present },
        );
        helpers.patchDraft(toSpecDraft(updated));
        return;
      }
      if (key === "coreRelaxationEnabled") {
        const enabled = Boolean(value);
        const corePatch: Partial<ObjectMeshPolicyDraft> = enabled
          ? {
              coreRelaxationEnabled: true,
              coreRelaxationGeometryName:
                helpers.draft.coreRelaxationGeometryName.trim() || objectId || "",
              coreRelaxationSamplingSurface:
                helpers.draft.coreRelaxationSamplingSurface.trim() || "12",
              coreRelaxationSamplingEdge:
                helpers.draft.coreRelaxationSamplingEdge.trim() || "20",
            }
          : { coreRelaxationEnabled: false };
        const updated = updateObjectMeshPolicyDraft(basePolicyDraft, corePatch);
        helpers.patchDraft(toSpecDraft(updated));
        return;
      }
      if (key === "meshStrategy") {
        const nextStrategy = String(value ?? "");
        const strategyPatch: Partial<ObjectMeshPolicyDraft> =
          nextStrategy === "swept_prism"
            ? {
                exactLayerCount: "true",
                meshStrategy: "swept_prism",
                order: "1",
                sweepDirection: helpers.draft.sweepDirection || "auto",
                sweepFaceMeshing: "triangular",
                throughThicknessDistribution: "fixed",
                throughThicknessElementRatio:
                  helpers.draft.throughThicknessElementRatio || "1",
                throughThicknessElements:
                  helpers.draft.throughThicknessElements || "2",
                throughThicknessSymmetric:
                  helpers.draft.throughThicknessSymmetric || "false",
                topology: "prismatic",
                transitionPolicy:
                  helpers.draft.transitionPolicy === "pure_prism"
                    ? "pure_prism"
                    : "pyramid_to_tetrahedra",
              }
            : nextStrategy === "swept_hex"
              ? {
                  exactLayerCount: "true",
                  meshStrategy: "swept_hex",
                  order: "1",
                  sweepDirection: helpers.draft.sweepDirection || "auto",
                  sweepFaceMeshing: "quadrilateral",
                  throughThicknessDistribution:
                    helpers.draft.throughThicknessDistribution || "fixed",
                  throughThicknessElementRatio:
                    helpers.draft.throughThicknessElementRatio || "1",
                  throughThicknessElements:
                    helpers.draft.throughThicknessElements || "2",
                  throughThicknessSymmetric:
                    helpers.draft.throughThicknessSymmetric || "false",
                  topology: "hexahedral",
                  transitionPolicy:
                    helpers.draft.transitionPolicy === "pyramid_to_tetrahedra"
                      ? "pyramid_to_tetrahedra"
                      : "pure_hex",
                }
              : nextStrategy === "thin_film_tetrahedral"
                ? {
                    configText: clearObjectMeshStrategyFromConfig(
                      helpers.draft.configText,
                    ),
                    exactLayerCount: "",
                    meshStrategy: "thin_film_tetrahedral",
                    sweepDirection: "",
                    sweepFaceMeshing: "",
                    throughThicknessDistribution: "",
                    throughThicknessElementRatio: "",
                    throughThicknessElements:
                      helpers.draft.throughThicknessElements || "2",
                    throughThicknessSymmetric: "",
                    topology: "",
                    transitionPolicy: "",
                  }
                : {
                    configText: clearObjectMeshStrategyFromConfig(
                      helpers.draft.configText,
                    ),
                    exactLayerCount: "",
                    meshStrategy: nextStrategy,
                    sweepDirection: "",
                    sweepFaceMeshing: "",
                    throughThicknessDistribution: "",
                    throughThicknessElementRatio: "",
                    throughThicknessElements: "",
                    throughThicknessSymmetric: "",
                    topology: "",
                    transitionPolicy: "",
                  };
        const updated = updateObjectMeshPolicyDraft(basePolicyDraft, strategyPatch);
        helpers.patchDraft(toSpecDraft(updated));
        return;
      }
      if (key === "configText") {
        const updated = updateObjectMeshPolicyDraft(basePolicyDraft, {
          configText: String(value ?? ""),
        });
        const nextSpec = toSpecDraft(updated);
        const diff: Partial<ObjectMeshSpecDraft> = {};
        for (const fieldKey of Object.keys(nextSpec) as (keyof ObjectMeshSpecDraft)[]) {
          if (fieldKey === "configText" || fieldKey === "policyMode") continue;
          if (!Object.is(nextSpec[fieldKey], helpers.draft[fieldKey])) {
            (diff as Record<string, unknown>)[fieldKey] = nextSpec[fieldKey];
          }
        }
        if (Object.keys(diff).length > 0) {
          helpers.patchDraft(diff);
        }
        return;
      }
      const policyPatchValue = OBJECT_MESH_LENGTH_KEY_SET.has(key)
        ? typeof value === "number" && Number.isFinite(value)
          ? String(value)
          : ""
        : value;
      const updated = updateObjectMeshPolicyDraft(
        basePolicyDraft,
        { [key]: policyPatchValue } as Partial<ObjectMeshPolicyDraft>,
      );
      if (updated.configText !== helpers.draft.configText) {
        helpers.patchDraft({
          configSynchronized: updated.configSynchronized,
          configText: updated.configText,
          syncedConfigText: updated.syncedConfigText,
        });
      }
    },
    [objectId],
  );

  const spec = useMemo<InspectorSpec<ObjectMeshSpecDraft>>(() => {
    const automaticLabel = (
      field: keyof ObjectMeshSpecDraft,
      preparedLabel: string,
      automaticLabel: string,
      manualLabel: string,
    ) => {
      if (!automaticBodyActive) return manualLabel;
      return automaticBodyReport && Object.hasOwn(automaticBodyReport, field) && automaticBodyReport[field] !== ""
        ? preparedLabel
        : automaticLabel;
    };
    const realizedElements =
      qualityStatistics?.elementCount ??
      asNumber(topologyRes.data?.elementCount) ??
      asNumber(asRecord(qualityRes.data)?.element_count);
    const customDisabled = (d: ObjectMeshSpecDraft) => {
      if (automaticBodyActive) return "Set by FEM";
      return d.policyMode !== "custom"
        ? "Switch Policy ownership to Custom object policy to edit per-object mesh parameters."
        : null;
    };
    const studyFdm = asRecord(asRecord(asRecord(scene.data)?.study)?.fdm);
    const authoredDefaultCell =
      Array.isArray(studyFdm?.default_cell) && studyFdm.default_cell.length >= 3
        ? (studyFdm.default_cell as unknown[]).map(asNumber)
        : null;
    const hasAuthoredFdmCell = Boolean(
      authoredDefaultCell && authoredDefaultCell.every((v) => v !== null && v > 0),
    );
    const authoredCellLabel =
      hasAuthoredFdmCell && authoredDefaultCell
        ? `${Number(((authoredDefaultCell[0] ?? 0) * 1e9).toFixed(2))} × ${Number(((authoredDefaultCell[1] ?? 0) * 1e9).toFixed(2))} × ${Number(((authoredDefaultCell[2] ?? 0) * 1e9).toFixed(2))} nm`
        : null;
    const fdmGridMissing =
      fdmMode &&
      (!fdmModel?.shape ||
        Boolean(fdmModel.notice?.includes("DomainMeta is missing")));
    const openSessionMeshSizing = () => {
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
    };

    return {
      id: "object.mesh",
      header: {
        breadcrumbs: [
          {
            id: "objects",
            label: "Objects",
            selection: {
              kind: "objects.root",
              label: "Objects",
              nodeId: "model:objects",
              objectId: null,
              ref: null,
            },
          },
          {
            id: "object",
            label: objectName,
            selection: {
              kind: "object.root",
              label: objectName,
              nodeId: `model:object:${objectId}`,
              objectId,
              ref: null,
            },
          },
          { id: "mesh", label: "Mesh" },
        ],
        canFitView: true,
        extraMenuActions: fdmMode
          ? undefined
          : [
              {
                icon: Layers,
                id: "build-shared-domain",
                label: "Build Shared-Domain Mesh",
                onSelect: async (ctx) => {
                  await runMeshBuildCommand(
                    "mesh.build-shared-domain",
                    ctx.draft,
                    ctx.baseline,
                  );
                },
              },
            ],
      },
      identity: {
        domain: "mesh",
        entityId: objectId ? `object:${objectId}:mesh` : undefined,
        icon: Box,
        kindLabel: fdmMode ? "FDM voxel participation" : "Object FEM mesh policy",
        statePill: (d) =>
          fdmMode
            ? { label: "Structured mask", tone: "info" }
            : sharedDomainFreshness?.state === "stale"
              ? { label: "Stale", tone: "warn" }
              : automaticBodyActive
                ? { label: "Automatic", tone: "info" }
                : d.policyMode === "custom"
                  ? { label: "Custom policy", tone: "ok" }
                  : { label: "Inherited", tone: "neutral" },
        title: () => `${objectName} Mesh`,
      },
      facts: (d) => {
        if (fdmMode) {
          return [
            { id: "mode", label: "Lane", value: "FDM Voxel Mask" },
            {
              id: "shape",
              label: "Grid shape",
              value: fdmModel?.shape ? fdmModel.shape.join(" × ") : null,
            },
            {
              id: "active-cells",
              label: "Active cells",
              value:
                fdmModel?.activeCellCount != null
                  ? fdmModel.activeCellCount.toLocaleString("en-US")
                  : null,
            },
            { id: "source", label: "Geometry", value: geometryKind },
          ];
        }
        return [
          {
            id: "mode",
            label: "Policy mode",
            value: automaticBodyActive ? "Automatic" : d.policyMode === "custom" ? "Custom override" : "Inherit domain",
          },
          { id: "source", label: "Geometry source", value: geometryKind },
          {
            id: "hmax",
            label: "Max element h_max",
            value: formatLengthSmartLocal(d.maximumElementSize),
          },
          {
            id: "elements",
            label: "Realized elements",
            value:
              realizedElements !== null && realizedElements !== undefined
                ? realizedElements.toLocaleString("en-US")
                : null,
          },
        ];
      },
      notices: (d) => {
        const notices: InspectorNotice<ObjectMeshSpecDraft>[] = [];
        if (statusFeedback) {
          notices.push({
            id: "restore-feedback",
            text: statusFeedback.text,
            tone: statusFeedback.tone,
          });
        }
        if (femMode && sharedDomainFreshness?.state === "stale") {
          notices.push({
            id: "shared-domain-stale",
            text: "Shared-domain mesh is stale relative to scene edits; rebuild required.",
            title: "Mesh rebuild required",
            tone: "warn",
          });
        }
        if (fdmMode && fdmGridMissing) {
          notices.push({
            id: "fdm-notice",
            quickFix: {
              label: "Configure Cell Size",
              onApply: openSessionMeshSizing,
            },
            text: authoredCellLabel
              ? `Session cell size (${authoredCellLabel}) is configured, but the structured FDM grid has not been built yet. Build the grid to materialize voxel cells and enable grid wireframe.`
              : "Cell size (Δx, Δy, Δz) is configured at the session Mesh level. Open Discretization & Mesh to set cell size and build the FDM grid.",
            title: "FDM grid not built yet",
            tone: "warn",
          });
        } else if (fdmMode && fdmModel?.notice) {
          notices.push({
            id: "fdm-notice",
            text: sanitizeMeshDisplayText(fdmModel.notice),
            tone: fdmModel.status === "error" ? "err" : "warn",
          });
        }
        if (!fdmMode && d.policyMode === "custom") {
          const capErr = validateObjectMeshTopologyCapabilities(
            toPolicyDraft(d),
            topologyCapabilities,
          );
          if (capErr) {
            notices.push({
              id: "cap-err",
              text: sanitizeMeshDisplayText(capErr),
              title: "Topology capability gate",
              tone: "err",
            });
          }
          if (d.meshStrategy === "swept_prism" && d.throughThicknessElements === "1") {
            notices.push({
              id: "single-prism-layer",
              text: "One exact prism layer requires layer-convergence evidence (1/2/3 layers) before scientific qualification.",
              tone: "warn",
            });
          }
          const hasBoundarySizing =
            Boolean(d.boundaryLayerCount.trim()) ||
            d.boundaryLayerThickness !== null;
          const hasBoundaryTargets =
            Boolean(d.boundaryLayerTargetSurfaceTags.trim()) ||
            Boolean(d.boundaryLayerTargetCurveTags.trim()) ||
            (Boolean(d.boundaryLayerTargetSurfaceSelectors.trim()) &&
              d.boundaryLayerTargetSurfaceSelectors.trim() !== "[]") ||
            (Boolean(d.boundaryLayerTargetCurveSelectors.trim()) &&
              d.boundaryLayerTargetCurveSelectors.trim() !== "[]");
          if (hasBoundarySizing && !hasBoundaryTargets) {
            notices.push({
              id: "boundary-layer-missing-targets",
              text: 'Boundary layer sizing requires at least one target surface/curve tag or selector (e.g. [{"kind":"nearest_surface_to_point","point":[0,0,8e-8]}]), otherwise Gmsh ignores it.',
              title: "Boundary-layer targets required",
              tone: "warn",
            });
          }
        }
        return notices;
      },
      modeTabs: fdmMode
        ? undefined
        : [
            { id: "policy", label: "Policy & Strategy" },
            { id: "refinement", label: "Refinement & Fields" },
            { commitModeOverride: "readOnly", id: "quality", label: "Quality" },
            { commitModeOverride: "readOnly", id: "history", label: "History" },
          ],
      sections: fdmMode
        ? [
            {
              defaultOpen: true,
              footer: () => (
                <div className="flex flex-wrap gap-2">
                  <Button
                    size="sm"
                    type="button"
                    variant={fdmGridMissing && !hasAuthoredFdmCell ? "primary" : "secondary"}
                    onClick={openSessionMeshSizing}
                  >
                    Configure Cell Size (Mesh)
                  </Button>
                  <Button
                    size="sm"
                    type="button"
                    variant={fdmGridMissing && hasAuthoredFdmCell ? "primary" : "secondary"}
                    onClick={() => {
                      if (fdmGridMissing && !hasAuthoredFdmCell) {
                        openSessionMeshSizing();
                        return;
                      }
                      void kernel.commands.execute("grid.build-fdm", commandContext);
                    }}
                  >
                    {fdmGridMissing ? "Build FDM Grid" : "Re-voxelize / Build Grid"}
                  </Button>
                </div>
              ),
              icon: Grid3x3,
              id: "fdm-participation",
              rows: [
                {
                  format: () => authoredCellLabel ?? "Not configured — set in Mesh",
                  hint: "Structured FDM cell spacing (Δx, Δy, Δz) is shared across the session.",
                  label: "Session cell size",
                  mono: Boolean(authoredCellLabel),
                  type: "readonly",
                },
                {
                  format: () => "Execution-plan owned structured grid (read-only)",
                  label: "Mesh policy",
                  type: "readonly",
                },
                {
                  format: () => sanitizeMeshDisplayText(fdmModel?.status, "ready"),
                  label: "Grid status",
                  type: "readonly",
                },
                {
                  format: () =>
                    fdmModel?.origin
                      ? `${fdmModel.origin.join(", ")} m`
                      : "Not materialized",
                  label: "Origin",
                  mono: true,
                  type: "readonly",
                },
                {
                  format: () =>
                    fdmModel?.spacing
                      ? `${fdmModel.spacing.join(", ")} m`
                      : "Not materialized",
                  label: "Spacing",
                  mono: true,
                  type: "readonly",
                },
                {
                  format: () =>
                    fdmModel?.shape ? fdmModel.shape.join(" × ") : "Not materialized",
                  label: "Grid shape",
                  mono: true,
                  type: "readonly",
                },
                {
                  format: () =>
                    fdmModel?.totalCells != null
                      ? fdmModel.totalCells.toLocaleString("en-US")
                      : "Not materialized",
                  label: "Total cells",
                  mono: true,
                  type: "readonly",
                },
                {
                  format: () => {
                    if (!fdmModel) return "Not materialized";
                    if (fdmModel.participation === "canonical-mask") {
                      return `${(fdmModel.activeCellCount ?? 0).toLocaleString("en-US")} active · ${(fdmModel.inactiveCellCount ?? 0).toLocaleString("en-US")} outside support`;
                    }
                    if (fdmModel.participation === "descriptor-only") {
                      return "Canonical mask descriptor available; binary mask pending";
                    }
                    if (fdmModel.participation === "legacy-ambiguous") {
                      return "Legacy mask is ambiguous; classification withheld";
                    }
                    return "Not materialized";
                  },
                  label: "Cell participation",
                  type: "readonly",
                },
                {
                  format: () =>
                    fdmModel && fdmModel.metadata.length > 0
                      ? fdmModel.metadata
                          .map((entry) => `${entry.regionId} (${entry.numericId})`)
                          .join(", ")
                      : "None for selected object",
                  label: "Region metadata",
                  type: "readonly",
                },
                {
                  format: () => fdmModel?.gridFingerprint ?? "Not materialized",
                  label: "Grid fingerprint",
                  mono: true,
                  type: "readonly",
                },
              ],
              title: "Structured grid participation",
            },
          ]
        : [
            // TAB 1: Policy & Strategy
            {
              defaultOpen: true,
              footer: (ctx) => (
                <div className="flex flex-wrap gap-2">
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => {
                      void runMeshBuildCommand(
                        "mesh.build-selected",
                        ctx.draft,
                        ctx.baseline,
                      );
                    }}
                  >
                    {JSON.stringify(ctx.draft) !== JSON.stringify(ctx.baseline)
                      ? "Apply & Build Object Mesh"
                      : "Build Object Mesh"}
                  </Button>
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => {
                      void runMeshBuildCommand(
                        "mesh.build-shared-domain",
                        ctx.draft,
                        ctx.baseline,
                      );
                    }}
                  >
                    Build Shared-Domain Mesh
                  </Button>
                </div>
              ),
              icon: SlidersHorizontal,
              id: "policy-mode",
              modeTabId: "policy",
              rows: [
                ...(femMode && sceneObject?.role === "magnet" ? [{
                  type: "custom" as const,
                  wide: true,
                  render: () => <AutomaticMeshPreparationControl bodyId={objectId} scene={scene.data} sessionScopeKey={sessionScopeKey} />,
                }] : []),
                ...(automaticBodySummary ? [{
                  type: "custom" as const,
                  wide: true,
                  render: () => (
                    <div className="space-y-1" data-slot="automatic-body-resolved-settings">
                      <p>
                        {automaticBodySummary.geometryName
                          ? `Prepared settings for ${automaticBodySummary.geometryName}. `
                          : "Automatic body settings. "}
                        {automaticBodySummary.targetStatus}
                      </p>
                      {automaticBodySummary.settingsAvailable && automaticBodySummary.refinementSummary && (
                        <p>{automaticBodySummary.refinementSummary}.</p>
                      )}
                    </div>
                  ),
                }] : []),
                {
                  showWhen: () => !automaticBodyActive,
                  key: "policyMode",
                  label: "Policy ownership",
                  options: [
                    { label: "Inherit shared domain", value: "inherit" },
                    { label: "Custom object policy", value: "custom" },
                  ],
                  structural: true,
                  type: "segmented",
                },
                {
                  format: () =>
                    `${formatLengthSmartLocal(asNumber(recordField(effectiveTarget, "minimum_element_size"))) ?? "unset"} → ${formatLengthSmartLocal(asNumber(recordField(effectiveTarget, "maximum_element_size"))) ?? "unset"} (${sanitizeMeshDisplayText(recordField(effectiveTarget, "source"), "domain")})`,
                  showWhen: () => !automaticBodyActive,
                  label: "Effective target",
                  mono: true,
                  type: "readonly",
                },
                {
                  disabledReason: customDisabled,
                  key: "calibrateFor",
                  label: "Calibrate for",
                  options: MESH_SIZE_CALIBRATIONS,
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "sizePreset",
                  label: "Size preset",
                  options: MESH_SIZE_PRESETS,
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "sizeFactor",
                  label: "Preset size factor",
                  mono: true,
                  placeholder: "1.0",
                  type: "text",
                },
              ],
              title: "Policy ownership & presets",
            },
            {
              defaultOpen: true,
              icon: Ruler,
              id: "element-size-semantics",
              modeTabId: "policy",
              rows: [
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "maximumElementSize",
                  label: automaticLabel(
                    "maximumElementSize",
                    "Prepared maximum element size",
                    "Automatic maximum element size",
                    "Maximum element size",
                  ),
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  symbol: (
                    <>
                      h<sub>max</sub>
                    </>
                  ),
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "minimumElementSize",
                  label: automaticLabel(
                    "minimumElementSize",
                    "Prepared minimum element size",
                    "Minimum element size constraint",
                    "Minimum element size",
                  ),
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  symbol: (
                    <>
                      h<sub>min</sub>
                    </>
                  ),
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  disabledReason: customDisabled,
                  key: "maximumElementGrowthRate",
                  label: automaticLabel(
                    "maximumElementGrowthRate",
                    "Prepared maximum growth rate",
                    "Maximum growth rate",
                    "Maximum growth rate",
                  ),
                  mono: true,
                  placeholder: "1.3",
                  symbol: <>g</>,
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "curvatureFactor",
                  label: automaticLabel(
                    "curvatureFactor",
                    "Prepared curvature factor",
                    "Curvature factor",
                    "Curvature factor",
                  ),
                  mono: true,
                  placeholder: "0.35",
                  symbol: <>&kappa;</>,
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "sizeFromCurvature",
                  label: "Size from curvature",
                  mono: true,
                  placeholder: "0",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "narrowRegions",
                  label: "Narrow regions",
                  mono: true,
                  placeholder: "0",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "narrowRegionResolution",
                  label: automaticLabel(
                    "narrowRegionResolution",
                    "Prepared narrow region resolution",
                    "Narrow region resolution",
                    "Narrow region resolution",
                  ),
                  mono: true,
                  placeholder: "2",
                  type: "text",
                },
                {
                  disabledReason: (d) =>
                    automaticBodyActive
                      ? "Automatic sizing uses linear tetrahedra."
                      : d.policyMode !== "custom"
                        ? "Switch to Custom object policy to edit FEM order."
                        : d.meshStrategy === "swept_prism" ||
                            d.meshStrategy === "swept_hex"
                          ? "Swept prism and hexahedral strategies fix polynomial order to P1."
                          : null,
                  hint: "P2 generates quadratic Tet10/Tri6 elements for mesh & quality inspection (P1-only FEM solvers will report incompatibility).",
                  key: "order",
                  label: "FEM polynomial order",
                  options: [
                    { label: "Inherited", value: "" },
                    { label: "P1 Linear (1)", value: "1" },
                    { label: "P2 Quadratic (2)", value: "2" },
                  ],
                  type: "select",
                },
              ],
              title: "Element size parameters",
            },
            {
              defaultOpen: true,
              icon: Layers,
              id: "sweep-strategy",
              showWhen: () => !automaticBodyActive,
              modeTabId: "policy",
              rows: [
                {
                  disabledReason: customDisabled,
                  key: "meshStrategy",
                  label: "Mesh strategy",
                  options: [
                    { label: "Inherited", value: "" },
                    { label: "Free tetrahedral", value: "free_tetrahedral" },
                    { label: "Thin-film tetrahedral", value: "thin_film_tetrahedral" },
                    {
                      disabledReason: topologyCapabilities.layeredPrism.enabled
                        ? undefined
                        : sanitizeMeshDisplayText(
                            topologyCapabilities.layeredPrism.reason,
                            "Layered prism capability is not enabled",
                          ),
                      label: "Layered prism (swept / mixed)",
                      value: "swept_prism",
                    },
                    {
                      disabledReason: topologyCapabilities.sweptHex.enabled
                        ? undefined
                        : sanitizeMeshDisplayText(
                            topologyCapabilities.sweptHex.reason,
                            "Swept hex capability is not enabled",
                          ),
                      label: "Swept hexahedral (hex8)",
                      value: "swept_hex",
                    },
                  ],
                  structural: true,
                  type: "select",
                },
                {
                  disabledReason: (d) => {
                    if (
                      d.policyMode !== "custom" ||
                      (d.meshStrategy !== "thin_film_tetrahedral" &&
                        d.meshStrategy !== "swept_prism" &&
                        d.meshStrategy !== "swept_hex")
                    ) {
                      return "Select Thin-film tetrahedral, Layered prism, or Swept hexahedral to choose layer count.";
                    }
                    if (
                      d.meshStrategy === "swept_prism" &&
                      !topologyCapabilities.layeredPrism.enabled
                    ) {
                      return sanitizeMeshDisplayText(
                        topologyCapabilities.layeredPrism.reason,
                      );
                    }
                    if (
                      d.meshStrategy === "swept_hex" &&
                      !topologyCapabilities.sweptHex.enabled
                    ) {
                      return sanitizeMeshDisplayText(
                        topologyCapabilities.sweptHex.reason,
                      );
                    }
                    return null;
                  },
                  key: "throughThicknessElements",
                  label: "Through-thickness elements",
                  options: [
                    { label: "1 layer (2 node planes)", value: "1" },
                    { label: "2 layers (3 node planes)", value: "2" },
                    { label: "3 layers (4 node planes)", value: "3" },
                  ],
                  showWhen: (d) =>
                    d.meshStrategy === "thin_film_tetrahedral" ||
                    d.meshStrategy === "swept_prism" ||
                    d.meshStrategy === "swept_hex",
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "transitionPolicy",
                  label: "Transition policy",
                  options: [
                    {
                      label: "Mixed pyramid to tetrahedra (airbox)",
                      value: "pyramid_to_tetrahedra",
                    },
                    { label: "Pure extruded prism", value: "pure_prism" },
                  ],
                  showWhen: (d) => d.meshStrategy === "swept_prism",
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "transitionPolicy",
                  label: "Transition policy",
                  options: [
                    { label: "Pure extruded hex", value: "pure_hex" },
                    {
                      label: "Mixed pyramid to tetrahedra (airbox)",
                      value: "pyramid_to_tetrahedra",
                    },
                  ],
                  showWhen: (d) => d.meshStrategy === "swept_hex",
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "sweepDirection",
                  label: "Sweep direction",
                  options: [
                    { label: "Auto (thin axis)", value: "auto" },
                    { label: "X axis", value: "x" },
                    { label: "Y axis", value: "y" },
                    { label: "Z axis", value: "z" },
                  ],
                  showWhen: (d) =>
                    d.meshStrategy === "swept_prism" || d.meshStrategy === "swept_hex",
                  type: "select",
                },
                {
                  disabledReason: (d) =>
                    customDisabled(d) ??
                    (d.meshStrategy === "swept_prism"
                      ? "Swept prism strategy requires triangular (prism6) face meshing."
                      : d.meshStrategy === "swept_hex"
                        ? "Swept hex strategy requires quadrilateral (hex8) face meshing."
                        : null),
                  key: "sweepFaceMeshing",
                  label: "Sweep face meshing",
                  options: [
                    { label: "Triangular (prism6)", value: "triangular" },
                    { label: "Quadrilateral (hex8)", value: "quadrilateral" },
                  ],
                  showWhen: (d) =>
                    d.meshStrategy === "swept_prism" || d.meshStrategy === "swept_hex",
                  type: "select",
                },
                {
                  disabledReason: (d) =>
                    customDisabled(d) ??
                    (d.meshStrategy === "swept_prism"
                      ? "Strict prismatic sweeps require fixed (uniform) layer distribution."
                      : null),
                  key: "throughThicknessDistribution",
                  label: "Through-thickness distribution",
                  options: [
                    { label: "Fixed (uniform)", value: "fixed" },
                    { label: "Linear progression", value: "linear" },
                    { label: "Exponential progression", value: "exponential" },
                  ],
                  showWhen: (d) =>
                    d.meshStrategy === "swept_prism" || d.meshStrategy === "swept_hex",
                  structural: true,
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "throughThicknessElementRatio",
                  label: "Thickness element ratio",
                  mono: true,
                  placeholder: "1.0",
                  showWhen: (d) =>
                    d.meshStrategy === "swept_hex" &&
                    (d.throughThicknessDistribution === "linear" ||
                      d.throughThicknessDistribution === "exponential"),
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "throughThicknessSymmetric",
                  label: "Symmetric layer grading",
                  options: [
                    { label: "Off", value: "false" },
                    { label: "On", value: "true" },
                  ],
                  showWhen: (d) =>
                    d.meshStrategy === "swept_prism" || d.meshStrategy === "swept_hex",
                  type: "select",
                },
                {
                  disabledReason: (d) =>
                    customDisabled(d) ??
                    (d.meshStrategy === "swept_prism" || d.meshStrategy === "swept_hex"
                      ? "Swept prism and swept hex strategies always enforce exact layer counts."
                      : null),
                  key: "exactLayerCount",
                  label: "Exact layer count",
                  options: [
                    { label: "Enforced", value: "true" },
                    { label: "Advisory", value: "false" },
                  ],
                  showWhen: (d) =>
                    d.meshStrategy === "swept_prism" || d.meshStrategy === "swept_hex",
                  type: "select",
                },
                {
                  format: (d) => {
                    const planes = nodePlaneCount(d.throughThicknessElements);
                    return `${d.topology || "inherited"} · dir: ${d.sweepDirection || "auto"} · node planes: ${planes ?? "unset"} · transition: ${d.transitionPolicy || "none"}`;
                  },
                  label: "Resolved sweep contract",
                  mono: true,
                  type: "readonly",
                },
              ],
              title: "Mesh strategy & sweep topology",
            },
            {
              defaultOpen: false,
              icon: Settings2,
              id: "backend-parameters",
              modeTabId: "policy",
              rows: [
                {
                  disabledReason: customDisabled,
                  key: "algorithm2d",
                  label: "Gmsh 2D algorithm",
                  mono: true,
                  placeholder: "6",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "algorithm3d",
                  label: automaticLabel(
                    "algorithm3d",
                    "Prepared Gmsh 3D algorithm",
                    "Gmsh 3D algorithm",
                    "Gmsh 3D algorithm",
                  ),
                  mono: true,
                  placeholder: "1",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "smoothingSteps",
                  label: "Smoothing steps",
                  mono: true,
                  placeholder: "1",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "optimize",
                  label: automaticLabel(
                    "optimize",
                    "Prepared post-mesh optimizer",
                    "Post-mesh optimizer",
                    "Post-mesh optimizer",
                  ),
                  options: [
                    { label: "Inherited", value: "" },
                    { label: "Netgen", value: "Netgen" },
                    { label: "High order", value: "HighOrder" },
                    { label: "Relocate 3D", value: "Relocate3D" },
                  ],
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "optimizeIterations",
                  label: automaticLabel(
                    "optimizeIterations",
                    "Prepared optimizer iterations",
                    "Optimizer iterations",
                    "Optimizer iterations",
                  ),
                  mono: true,
                  placeholder: "1",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "computeQuality",
                  label: "Compute quality",
                  options: [
                    { label: "Inherited", value: "" },
                    { label: "Enabled", value: "true" },
                    { label: "Disabled", value: "false" },
                  ],
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "perElementQuality",
                  label: "Per-element quality",
                  options: [
                    { label: "Inherited", value: "" },
                    { label: "Enabled", value: "true" },
                    { label: "Disabled", value: "false" },
                  ],
                  type: "select",
                },
                {
                  disabledReason: customDisabled,
                  key: "boundaryLayerCount",
                  label: "Boundary-layer count",
                  mono: true,
                  type: "text",
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "boundaryLayerThickness",
                  label: "Boundary-layer thickness",
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  disabledReason: customDisabled,
                  key: "boundaryLayerStretching",
                  label: "Boundary-layer stretching",
                  mono: true,
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "boundaryLayerTargetSurfaceTags",
                  label: "Boundary-layer surface tags",
                  mono: true,
                  placeholder: "e.g. 1, 2",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "boundaryLayerTargetCurveTags",
                  label: "Boundary-layer curve tags",
                  mono: true,
                  placeholder: "e.g. 3, 4",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  hint: 'Example: [{"kind":"nearest_surface_to_point","point":[0,0,8e-8]}]',
                  key: "boundaryLayerTargetSurfaceSelectors",
                  label: "Boundary-layer surface selectors (JSON)",
                  multiline: true,
                  placeholder: '[{"kind":"nearest_surface_to_point","point":[0,0,8e-8]}]',
                  type: "expression",
                  wide: true,
                },
                {
                  disabledReason: customDisabled,
                  key: "boundaryLayerTargetCurveSelectors",
                  label: "Boundary-layer curve selectors (JSON)",
                  multiline: true,
                  placeholder: "[]",
                  type: "expression",
                  wide: true,
                },
                {
                  format: () =>
                    `${realizedObjectSizeFields.length} (${sizeFieldKinds.length > 0 ? sizeFieldKinds.join(", ") : "none"})`,
                  label: "Realized object size fields",
                  type: "readonly",
                },
                {
                  disabledReason: customDisabled,
                  key: "configText",
                  label: "Advanced policy JSON",
                  multiline: true,
                  type: "expression",
                  validate: (val) => objectMeshPolicyJsonError(val),
                  wide: true,
                },
              ],
              title: "Backend Gmsh & boundary-layer parameters",
            },

            // TAB 2: Refinement & Size Fields
            {
              defaultOpen: true,
              icon: Ruler,
              id: "interface-transition",
              modeTabId: "refinement",
              rows: [
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "interfaceMaximumElementSize",
                  label: "Interface max element size",
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "interfaceThickness",
                  label: "Interface thickness",
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  disabledReason: customDisabled,
                  hint: "Positive length in meters or airbox_boundary",
                  key: "transitionDistance",
                  label: "Transition distance",
                  mono: true,
                  placeholder: "airbox_boundary",
                  type: "text",
                },
                {
                  disabledReason: customDisabled,
                  key: "transitionGrowth",
                  label: "Transition growth",
                  mono: true,
                  type: "text",
                },
              ],
              title: "Interface & transition refinement",
            },
            {
              defaultOpen: true,
              icon: Activity,
              id: "core-relaxation",
              modeTabId: "refinement",
              rows: [
                {
                  disabledReason: customDisabled,
                  key: "coreRelaxationEnabled",
                  label: "Use object core relaxation",
                  structural: true,
                  type: "switch",
                },
                {
                  key: "coreRelaxationGeometryName",
                  label: "Geometry name",
                  placeholder: objectId || "object_id",
                  showWhen: (d) => d.coreRelaxationEnabled,
                  type: "text",
                  validate: (val, d) =>
                    d.coreRelaxationEnabled && !val.trim()
                      ? "Geometry name is required (defaults to object ID)."
                      : null,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "coreRelaxationMaximumElementSize",
                  label: "Core max element size",
                  min: 0,
                  minExclusive: true,
                  showWhen: (d) => d.coreRelaxationEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "coreRelaxationSurfaceMaximumElementSize",
                  label: "Surface max element size",
                  min: 0,
                  minExclusive: true,
                  showWhen: (d) => d.coreRelaxationEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "coreRelaxationSurfaceDistance",
                  label: "Surface distance",
                  min: 0,
                  minExclusive: true,
                  showWhen: (d) => d.coreRelaxationEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "coreRelaxationEdgeMaximumElementSize",
                  label: "Edge max element size",
                  min: 0,
                  minExclusive: true,
                  showWhen: (d) => d.coreRelaxationEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "coreRelaxationEdgeDistance",
                  label: "Edge distance",
                  min: 0,
                  minExclusive: true,
                  showWhen: (d) => d.coreRelaxationEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  key: "coreRelaxationSamplingSurface",
                  label: "Surface sampling",
                  mono: true,
                  placeholder: "12",
                  showWhen: (d) => d.coreRelaxationEnabled,
                  type: "text",
                  validate: (val, d) => {
                    if (!d.coreRelaxationEnabled) return null;
                    const n = Number(val.trim());
                    return !val.trim() || !Number.isInteger(n) || n < 2
                      ? "Surface sampling must be an integer >= 2."
                      : null;
                  },
                },
                {
                  key: "coreRelaxationSamplingEdge",
                  label: "Edge sampling",
                  mono: true,
                  placeholder: "20",
                  showWhen: (d) => d.coreRelaxationEnabled,
                  type: "text",
                  validate: (val, d) => {
                    if (!d.coreRelaxationEnabled) return null;
                    const n = Number(val.trim());
                    return !val.trim() || !Number.isInteger(n) || n < 2
                      ? "Edge sampling must be an integer >= 2."
                      : null;
                  },
                },
              ],
              title: "Object Core Relaxation",
            },
            {
              defaultOpen: false,
              icon: Box,
              id: "manual-box-field",
              modeTabId: "refinement",
              rows: [
                {
                  disabledReason: customDisabled,
                  key: "manualBoxSizeFieldEnabled",
                  label: "Use Manual Box size field",
                  structural: true,
                  type: "switch",
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "manualBoxSizeFieldVIn",
                  label: "Box VIn",
                  min: 0,
                  minExclusive: true,
                  showWhen: (d) => d.manualBoxSizeFieldEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "manualBoxSizeFieldVOut",
                  label: "Box VOut",
                  min: 0,
                  minExclusive: true,
                  showWhen: (d) => d.manualBoxSizeFieldEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "manualBoxSizeFieldXMin",
                  label: "Box X min",
                  showWhen: (d) => d.manualBoxSizeFieldEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "manualBoxSizeFieldXMax",
                  label: "Box X max",
                  showWhen: (d) => d.manualBoxSizeFieldEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "manualBoxSizeFieldYMin",
                  label: "Box Y min",
                  showWhen: (d) => d.manualBoxSizeFieldEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "manualBoxSizeFieldYMax",
                  label: "Box Y max",
                  showWhen: (d) => d.manualBoxSizeFieldEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "manualBoxSizeFieldZMin",
                  label: "Box Z min",
                  showWhen: (d) => d.manualBoxSizeFieldEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  key: "manualBoxSizeFieldZMax",
                  label: "Box Z max",
                  showWhen: (d) => d.manualBoxSizeFieldEnabled,
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
              ],
              title: "Manual Box Size Field",
            },
            {
              defaultOpen: false,
              icon: SlidersHorizontal,
              id: "edge-corner-refinement",
              modeTabId: "refinement",
              rows: [
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "edgeMaximumElementSize",
                  label: "Edge max element size",
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "edgeThickness",
                  label: "Edge thickness",
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  disabledReason: customDisabled,
                  hint: "Positive meters or airbox_boundary",
                  key: "edgeTransitionDistance",
                  label: "Edge transition distance",
                  mono: true,
                  type: "text",
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "cornerMaximumElementSize",
                  label: "Corner max element size",
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: customDisabled,
                  key: "cornerExtent",
                  label: "Corner extent",
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  disabledReason: customDisabled,
                  hint: "Positive meters or airbox_boundary",
                  key: "cornerTransitionDistance",
                  label: "Corner transition distance",
                  mono: true,
                  type: "text",
                },
              ],
              title: "Edge & Corner Refinement",
            },

            // TAB 3: Quality
            {
              defaultOpen: true,
              icon: Gauge,
              id: "object-quality-tab",
              modeTabId: "quality",
              rows: [
                {
                  format: () => formatCountClean(topologyRes.data?.nodeCount),
                  label: "Nodes",
                  mono: true,
                  type: "readonly",
                },
                {
                  format: () => formatCountClean(topologyRes.data?.elementCount),
                  label: "Elements",
                  mono: true,
                  type: "readonly",
                },
                {
                  format: () => formatCountClean(topologyRes.data?.boundaryFaceCount),
                  label: "Boundary faces",
                  mono: true,
                  type: "readonly",
                },
                {
                  format: () =>
                    asNumber(asRecord(qualityRes.data)?.revision) !== null
                      ? String(asNumber(asRecord(qualityRes.data)?.revision))
                      : "Not published",
                  label: "Quality revision",
                  mono: true,
                  type: "readonly",
                },
                {
                  render: () => (
                    <MeshQualityStatisticsSpecView
                      statistics={qualityStatistics}
                      onHoverSizeDistributionBin={hoverSizeDistributionBin}
                    />
                  ),
                  type: "custom",
                  wide: true,
                },
              ],
              title: "Object topology & quality distributions",
            },

            // TAB 4: History
            {
              defaultOpen: true,
              footer: (ctx) => (
                <Button
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() =>
                    ctx.selectNode({
                      kind: "mesh.builds",
                      label: "Mesh Build Pipeline",
                      nodeId: "model:mesh:builds",
                      objectId: null,
                      ref: null,
                    })
                  }
                >
                  View Mesh Pipeline
                </Button>
              ),
              icon: History,
              id: "object-history-tab",
              modeTabId: "history",
              rows: [
                {
                  render: (ctx) => (
                    <MeshBuildHistorySpecView
                      entries={buildHistoryEntries}
                      onRestore={(entry: MeshBuildHistoryEntry) => {
                        const objectSnapshots = asRecord(
                          entry.canonicalPolicySnapshot?.objects,
                        );
                        if (
                          !objectSnapshots ||
                          !Object.hasOwn(objectSnapshots, objectId)
                        ) {
                          setStatusFeedback({
                            text: `Build ${entry.id} contains no mesh snapshot for ${objectId}.`,
                            tone: "err",
                          });
                          return;
                        }
                        const snapshotValue = objectSnapshots[objectId];
                        const objectSnapshot =
                          snapshotValue === null ? null : asRecord(snapshotValue);
                        const restored = toSpecDraft(
                          draftFromObjectMeshPolicyResource(
                            {
                              ...resource,
                              config: objectSnapshot as JsonObject | null,
                            },
                            { effectiveTarget },
                          ),
                        );
                        ctx.patchDraft(restored);
                        setStatusFeedback({
                          text: `Build ${entry.id} restored to object draft. Click Apply to persist.`,
                          tone: "info",
                        });
                      }}
                    />
                  ),
                  type: "custom",
                  wide: true,
                },
              ],
              title: "Object mesh build history",
            },
          ],
      commitBar: fdmMode
        ? {
            mode: "readOnly",
            statusMessage: () =>
              "FDM voxel mask derives automatically from object geometry",
          }
        : {
            cleanMessage: (d) =>
              d.policyMode === "inherit"
                ? "Inheriting shared-domain FEM sizing"
                : "Custom object mesh policy saved",
            mode: "staged",
            onApply: persistObjectPolicy,
          },
    };
  }, [
    automaticBodyActive,
    automaticBodyReport,
    automaticBodySummary,
    buildHistoryEntries,
    commandContext,
    effectiveTarget,
    fdmMode,
    fdmModel,
    geometryKind,
    hoverSizeDistributionBin,
    kernel.commands,
    kernel.selection,
    objectId,
    objectName,
    femMode,
    sceneObject?.role,
    persistObjectPolicy,
    qualityRes.data,
    qualityStatistics,
    realizedObjectSizeFields.length,
    resource,
    runMeshBuildCommand,
    scene.data,
    sessionScopeKey,
    setStatusFeedback,
    sharedDomainFreshness,
    sizeFieldKinds,
    statusFeedback,
    topologyCapabilities,
    topologyRes.data,
  ]);

  const handleControllerReady = useCallback(
    (ctrl: { acknowledgeCommitted: () => void; requestApply: () => Promise<boolean> }) => {
      controllerSlot.set(ctrl);
    },
    [controllerSlot],
  );

  return (
    <SpecInspectorHost
      baseline={displayBaseline}
      seedStagedOverrides={restoredOverrides}
      selection={selection}
      spec={spec}
      onAfterFieldChange={handleAfterFieldChange}
      onControllerReady={handleControllerReady}
    />
  );
}

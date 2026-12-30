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
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { cadSelection, type CadCatalog, type CadTarget } from "@/shared/domain/mesh/cadSelection";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { ownerWoodpile, readLocalMeshRules, validateLocalMeshFields } from "@/shared/domain/mesh/localRules";
import { minimumSizeConflict } from "@/shared/domain/mesh/localRulePreview";
import { CadReferencePreview } from "./CadRuleEditor";
import { LocalRuleEditor } from "./LocalRuleEditor";
import { WoodpileShellEditor } from "./WoodpileShellEditor";
import { hasShellOperations, readShellRecipe, shellExtent } from "@/shared/domain/mesh/woodpileShell";
import { ImportedStlSummary } from "./ImportedStlSummary";
import type { CommandQueueStatusResource, JsonObject, MeshObjectConfigResource } from "@/kernel/api/apiTypes";
import { SIMULATION_COMMANDS_PATH } from "@/kernel/api/apiPaths";
import {
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
} from "@/kernel/api/apiPaths";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";
import * as meshPolicyResourceCache from "@/kernel/resources/meshPolicyResourceCache";
import { sessionRequestScopeKey, sessionResourceIdentityKey } from "@/kernel/resources/sessionResourceIdentity";
import * as studyRuntimeResources from "@/kernel/resources/studyRuntimeResources";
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
const useSafeCommandQueueResource =
  safeModField(studyRuntimeResources, "useCommandQueueResource") ??
  ((_opts?: { enabled?: boolean }) => emptyResource<CommandQueueStatusResource>());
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

function objectFieldReportText(
  value: unknown, objectId: string, generation: string | null | undefined, revision: number | null | undefined,
): string {
  const resource = asRecord(value);
  const summary = asRecord(asRecord(resource?.size_field)?.realization_summary);
  const id = asString(summary?.mesh_generation_id);
  if (!resource || !summary || !id || resource.object_id !== objectId || summary.status === "unavailable") {
    return "Report unavailable";
  }
  if (summary.status === "stale" || (generation && id !== generation) ||
      (revision != null && resource.revision !== revision)) {
    return "Out of date · Rebuild to verify the saved fields";
  }
  const counts = [summary.reported, summary.hits, summary.applied, summary.skipped];
  if (summary.status !== "current" ||
      !counts.every((n) => typeof n === "number" && Number.isSafeInteger(n) && n >= 0)) {
    return "Report unavailable";
  }
  return [
    `${summary.reported} reported`, `${summary.hits} hits`, `${summary.applied} applied`,
    `${summary.skipped} skipped`, summary.rejected ? `${summary.rejected} rejected` : "",
    summary.requested ? `${summary.requested} requested` : "", id,
  ].filter(Boolean).join(" · ");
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
  const identity = sessionStatusHooks.useSessionResourceIdentity();
  const sessionScopeKey = sessionRequestScopeKey(identity) ?? undefined;
  const previewSession = identity ? sessionResourceIdentityKey(identity) : null;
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

  // A PUT replaces the full policy, including fields hidden on other tabs.
  // Keep the entire authoring baseline until the user resolves a conflict.
  const policyKey = JSON.stringify([sessionScopeKey, objectId]);
  const [pinned, setPinned] = useState<{
    key: string;
    resource: MeshObjectConfigResource;
    expectedRevision: number;
  } | null>(null);
  const draftBase = pinned?.key === policyKey ? pinned : null;
  const latest = policyRes.data?.object_id === objectId ? policyRes.data : null;
  const onDraftDirtyChange = useCallback((dirty: boolean) => {
    setPinned((previous) => {
      if (!dirty) return null;
      if (previous?.key === policyKey || !latest) return previous;
      return { key: policyKey, resource: latest, expectedRevision: latest.revision };
    });
  }, [latest, policyKey]);
  const expectedRevision = draftBase?.expectedRevision ?? latest?.revision;
  const conflict = draftBase && latest && latest.revision !== draftBase.expectedRevision
    ? latest.revision : null;
  const resource = useMemo(
    () =>
      draftBase?.resource ?? latest ?? {
        config: null,
        effective_config: null,
        object_id: objectId,
        revision: 0,
      },
    [draftBase, latest, objectId],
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

  const [ruleEdit, setRuleEdit] = useState<KernelEventMap["mesh:local-rule-edit"] | null>(null);
  const pendingEdit = ruleEdit?.objectId === objectId ? ruleEdit : null;
  const cadRequest = selection.ref?.type === "scene-object" ? selection.ref.cadRequest : undefined;
  const cadReferenceOnly = !!cadRequest && (sceneObject?.role === "solid" || sceneObject?.role === "carrier");
  const appliedCadRequest = useRef<string | null>(null);
  const cadCatalog = useRef<CadCatalog | null | undefined>(undefined);
  const sceneRevision = scene.data?.scene_revision ?? scene.data?.revision ?? null;
  useEffect(() => {
    if (!cadRequest || !femMode || !objectId || !sceneObject || (!cadReferenceOnly && policyRes.status !== "ready") ||
        appliedCadRequest.current === cadRequest) return;
    appliedCadRequest.current = cadRequest;
    setRuleEdit({ objectId, openCad: true });
  }, [cadRequest, cadReferenceOnly, sceneObject, femMode, objectId, policyRes.status]);
  useEffect(() => {
    if (!femMode || !objectId || policyRes.status !== "ready") return;
    const off = kernel.bus.on("mesh:local-rule-edit", (edit) => {
      if (edit.objectId === objectId) setRuleEdit(edit);
    });
    kernel.bus.emit("mesh:local-rule-editor-ready", { objectId });
    return () => off();
  }, [femMode, kernel.bus, objectId, policyRes.status]);

  const [restoredOverrides, setRestoredOverrides] =
    useState<Partial<ObjectMeshSpecDraft> | undefined>(undefined);
  const [statusFeedback, setStatusFeedback] = useState<{
    tone: "info" | "warn" | "err";
    text: string;
    reviewScript?: boolean;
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

  const savedFieldsText = useMemo(() => {
    if (!latest || policyRes.status !== "ready") return "Saved size fields unavailable";
    const shell = readShellRecipe(latest.config?.operations);
    if (typeof shell === "string") return shell;
    if (shell) return "Saved woodpile shell · " + shell.regions.length + " refinement regions";
    const saved = latest.config?.size_fields;
    const entries = Array.isArray(saved) ? saved : [];
    const disabled = entries.filter((entry) => {
      const field = asRecord(entry);
      return field?.kind === "LocalRule" && asRecord(field.params)?.enabled === false;
    });
    return `Saved size fields · ${entries.length} · ${disabled.length} disabled`;
  }, [latest, policyRes.status]);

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
  const buildOperation = sessionStatusData?.capabilities?.active_lane?.operations.shared_mesh_build;
  const commandQueue = useSafeCommandQueueResource({
    enabled: femMode && buildOperation?.state === "stale",
  });
  const fieldReportText = sizeFieldRes.status === "loading" ? "Loading report…"
    : sizeFieldRes.status !== "ready" || ("refreshError" in sizeFieldRes && sizeFieldRes.refreshError)
      ? "Report unavailable"
      : objectFieldReportText(sizeFieldRes.data, objectId,
          sessionStatusData?.resources?.domain_generation_id ?? sessionStatusData?.domain?.generation_id,
          sessionStatusData?.resources?.mesh_revision);
  const reportSummary = asRecord(asRecord(asRecord(sizeFieldRes.data)?.size_field)?.realization_summary);
  const currentGeneration = sessionStatusData?.resources?.domain_generation_id ?? sessionStatusData?.domain?.generation_id;
  const matchingReport = sizeFieldRes.status === "ready" && currentGeneration != null &&
    reportSummary?.mesh_generation_id === currentGeneration && asRecord(sizeFieldRes.data)?.object_id === objectId &&
    asRecord(sizeFieldRes.data)?.revision === sessionStatusData?.resources?.mesh_revision &&
    !("refreshError" in sizeFieldRes && sizeFieldRes.refreshError);
  const reportGeneration = matchingReport && reportSummary?.status === "current" ? currentGeneration : null;
  const staleBinding = matchingReport && reportSummary?.status === "stale";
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
          [SIMULATION_COMMANDS_PATH]: commandQueue.data,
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
    [capabilitiesRes.data, commandQueue.data, kernel, scene.data, sessionScopeKey, sessionStatusData],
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
      const shell = readShellRecipe(built.request.config?.operations);
      if (typeof shell === "string") throw Error(shell);
      if (shell) {
        if (sceneRevision == null || scene.status !== "ready") throw Error("Wait for the current CAD scene.");
        if (automaticBodyActive) throw Error("Disable automatic sizing before applying a woodpile shell.");
        const owner = scene.data?.objects?.find(obj => obj.id === objectId);
        if (owner?.role !== "magnet") throw Error("A woodpile shell requires a magnetic body.");
        if (!shellExtent(owner.geometry)) throw Error("A shell requires a Difference of two Woodpile stacks.");
      }
      const localError = validateLocalMeshFields(built.request.config?.size_fields, objectId, scene.data?.objects);
      if (localError) throw new Error(localError);
      const localRules = readLocalMeshRules(built.request.config?.size_fields);
      const cad = localRules.filter(rule => rule.enabled && rule.target.kind === "cad");
      if (cad.length) {
        if (sceneRevision == null || scene.status !== "ready") throw Error("Wait for the current CAD scene.");
        // The server also resolves every selector against the pinned revision,
        // including rules edited directly via the advanced JSON panel.
        const catalog = cadCatalog.current;
        if (catalog !== undefined && catalog?.revision !== sceneRevision) {
          throw Error("Wait for a CAD catalog matching the current scene before applying.");
        }
        if (catalog) {
          for (const rule of cad) {
            const error = cadSelection(catalog.entities, rule.target as CadTarget, objectId).error;
            if (error) throw Error(rule.name + " · " + error);
          }
        }
      }
      const sizeError = minimumSizeConflict(
        localRules,
        asNumber(built.request.config?.minimum_element_size ?? built.request.config?.hmin),
        ownerWoodpile(scene.data?.objects?.find((obj) => obj.id === objectId)),
      );
      if (sizeError) throw new Error(sizeError);
      const wireRequest = built.request.config
        ? {
            ...built.request,
            config: { ...built.request.config, mode: "custom" } as JsonObject,
          }
        : { config: null };

      if (!sessionScopeKey || expectedRevision == null || !latest) {
        throw new Error("Wait for the saved object policy before applying.");
      }
      if (conflict != null) {
        throw new Error("Review the newer mesh policy. Choose Keep draft or Revert before applying.");
      }
      let next: MeshObjectConfigResource;
      try {
        next = await meshPolicyResourceCache.saveObjectPolicyWithReadback(
          kernel.api.meshing,
          objectId,
          { ...wireRequest, expected_revision: expectedRevision,
            ...((cad.length || shell) && sceneRevision != null ? { expected_scene_revision: sceneRevision } : {}) },
          sessionScopeKey,
        );
      } catch (error) {
        policyRes.refetch();
        throw error;
      }
      const nextRev = next.revision;
      if (sessionScopeKey && next && typeof next.revision === "number") {
        meshPolicyResourceCache.publishCommittedMeshPolicyResource?.(
          kernel.resources,
          geometryLifecycleResources.resolveObjectMeshPolicyResourceKey(objectId),
          sessionScopeKey,
          next,
          kernel.api.resourceCacheScope,
        );
      }
      const policyMutationToken = `mesh-policy:object:${objectId}:${String(nextRev)}:${Date.now()}`;
      kernel.resources.invalidate(
        geometryLifecycleResources.resolveObjectMeshPolicyResourceKey(objectId),
        policyMutationToken,
      );
      const resolveReportKey = safeModField(
        geometryLifecycleResources,
        "resolveObjectMeshReportResourceKey",
      );
      if (resolveReportKey) {
        kernel.resources.invalidate(resolveReportKey(objectId), policyMutationToken);
      }
      const resolveQualityKey = safeModField(
        geometryLifecycleResources,
        "resolveObjectMeshQualityResourceKey",
      );
      if (resolveQualityKey) {
        kernel.resources.invalidate(resolveQualityKey(objectId), policyMutationToken);
      }
      const buildCurrentKey = safeModField(
        geometryLifecycleResources,
        "MESH_BUILD_CURRENT_RESOURCE_KEY",
      );
      if (buildCurrentKey) {
        kernel.resources.invalidate(buildCurrentKey, policyMutationToken);
      }
      const buildLatestKey = safeModField(
        geometryLifecycleResources,
        "MESH_BUILD_LATEST_SUCCESSFUL_RESOURCE_KEY",
      );
      if (buildLatestKey) {
        kernel.resources.invalidate(buildLatestKey, policyMutationToken);
      }
      kernel.resources.invalidate(
        geometryLifecycleResources.MESH_SEMANTICS_RESOURCE_KEY,
        policyMutationToken,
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
        policyMutationToken,
      );
      kernel.resources.invalidate(
        SESSION_STATUS_KEY,
        policyMutationToken,
      );
      setRestoredOverrides(undefined);
      setStatusFeedback(shell || hasShellOperations(baseline.configText) ? {
        tone: "info", reviewScript: true,
        text: "Check Code before saving the workspace. If Python is out of sync, review your edits and use Sync Script from Scene.",
      } : null);
      setPinned((previous) => previous?.key === policyKey
        ? { key: policyKey, resource: next, expectedRevision: next.revision }
        : previous);
      return true;
    },
    [
      conflict,
      expectedRevision,
      latest,
      policyKey,
      policyRes,
      kernel.api.meshing,
      kernel.api.resourceCacheScope,
      kernel.resources,
      automaticBodyActive,
      baseline,
      objectId,
      scene.data?.objects,
      scene.status,
      sceneRevision,
      sessionScopeKey,
      setRestoredOverrides,
      topologyCapabilities,
    ],
  );

  const applyRef = useRef<(() => Promise<boolean>) | null>(null);
  const runMeshBuildCommand = useCallback(
    async (
      commandId: "mesh.build-selected" | "mesh.build-shared-domain",
      currentDraft: ObjectMeshSpecDraft,
      baseDraft: ObjectMeshSpecDraft,
    ) => {
      setStatusFeedback(null);
      try {
        if (JSON.stringify(currentDraft) !== JSON.stringify(baseDraft)) {
          if (!await applyRef.current?.()) return;
        }
        const ctx = commandId === "mesh.build-selected" && objectId
          ? buildCommandContext({ object_id: objectId }) : buildCommandContext();
        const result = await kernel.commands.execute(commandId, ctx);
        if (result.status === "failed" || (result.status === "cancelled" && result.message)) {
          setStatusFeedback({
            tone: "err",
            text: result.message ?? "Build failed. Review the build report.",
          });
        } else if (result.status === "pending") {
          setStatusFeedback({
            tone: "warn",
            text: result.message ?? "Build completion is unconfirmed.",
          });
        }
      } catch (error) {
        setStatusFeedback({
          tone: "err",
          text: error instanceof Error ? error.message : "The mesh operation failed.",
        });
      }
    },
    [buildCommandContext, kernel.commands, objectId],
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
      const reportedValue = automaticBodyReport?.[field];
      return automaticBodyReport &&
        Object.hasOwn(automaticBodyReport, field) &&
        reportedValue !== "" &&
        reportedValue !== null &&
        reportedValue !== undefined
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
    // Each policy row asks about the same immutable draft during render.
    const shells = new WeakMap<ObjectMeshSpecDraft, boolean>();
    const usesShell = (d: ObjectMeshSpecDraft) => {
      const known = shells.get(d);
      if (known !== undefined) return known;
      const active = hasShellOperations(d.configText);
      shells.set(d, active);
      return active;
    };
    const conventionalOnly = (d: ObjectMeshSpecDraft) => usesShell(d)
      ? "Woodpile shell uses its own sizing and meshing settings."
      : customDisabled(d);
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
        if (conflict != null) {
          notices.push({
            id: "object-policy-revision",
            title: "Object mesh policy changed",
            text: `The draft started at revision ${expectedRevision}. The current revision is ${conflict}. Revert to load it, or keep the draft and Apply to replace the saved policy.`,
            tone: "warn",
            quickFix: {
              label: "Keep draft",
              onApply: () => setPinned((value) => value?.key === policyKey
                ? { ...value, expectedRevision: conflict }
                : value),
            },
          });
        }
        if (statusFeedback) {
          notices.push({
            id: "restore-feedback",
            text: statusFeedback.text,
            tone: statusFeedback.tone,
            ...(statusFeedback.reviewScript && {
              quickFix: {
                label: "Review Python",
                onApply: () => { void kernel.commands.execute("workspace.script-view", commandContext); },
              },
            }),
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
                      ? "Apply & Build Domain from Selection"
                      : "Build Domain from Selection"}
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
                  render: (context: { baseline: ObjectMeshSpecDraft; draft: ObjectMeshSpecDraft }) => (
                    <AutomaticMeshPreparationControl
                      bodyId={objectId}
                      disabled={(!automaticBodyActive && usesShell(context.draft)) ||
                        JSON.stringify(context.draft) !== JSON.stringify(context.baseline)}
                      scene={scene.data}
                      sessionScopeKey={sessionScopeKey}
                    />
                  ),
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
                  disabledReason: conventionalOnly,
                  key: "calibrateFor",
                  label: "Calibrate for",
                  options: MESH_SIZE_CALIBRATIONS,
                  type: "select",
                },
                {
                  disabledReason: conventionalOnly,
                  key: "sizePreset",
                  label: "Size preset",
                  options: MESH_SIZE_PRESETS,
                  type: "select",
                },
                {
                  disabledReason: conventionalOnly,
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
                  disabledReason: conventionalOnly,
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
                  disabledReason: conventionalOnly,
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
                  disabledReason: conventionalOnly,
                  key: "sizeFromCurvature",
                  label: "Size from curvature",
                  mono: true,
                  placeholder: "0",
                  type: "text",
                },
                {
                  disabledReason: conventionalOnly,
                  key: "narrowRegions",
                  label: "Narrow regions",
                  mono: true,
                  placeholder: "0",
                  type: "text",
                },
                {
                  disabledReason: conventionalOnly,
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
                    usesShell(d) ? "Set quadratic geometry in the study." :
                    automaticBodyActive ? "Automatic sizing fixes Tet4 connectivity at order 1." : d.policyMode !== "custom"
                      ? "Switch to Custom object policy to edit connectivity order."
                      : d.meshStrategy === "swept_prism" || d.meshStrategy === "swept_hex"
                        ? "Swept strategies require connectivity order 1."
                        : null,
                  key: "order",
                  label: "Connectivity order",
                  hint: "Set geometry and magnetization orders separately for all objects in Study → Execution.",
                  options: [
                    { label: "Inherited", value: "" },
                    { label: "First order (1)", value: "1" },
                  ],
                  validate: (value) => value === "" || value === "1"
                    ? null
                    : "Use connectivity order 1. Select quadratic geometry or P2 magnetization in Study → Execution.",
                  type: "select",
                },
              ],
              title: "Element size parameters",
            },
            {
              defaultOpen: true,
              icon: Layers,
              id: "sweep-strategy",
              showWhen: d => !automaticBodyActive && !usesShell(d),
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
                  disabledReason: conventionalOnly,
                  key: "algorithm2d",
                  label: "Gmsh 2D algorithm",
                  mono: true,
                  placeholder: "6",
                  type: "text",
                },
                {
                  disabledReason: conventionalOnly,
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
                  disabledReason: conventionalOnly,
                  key: "smoothingSteps",
                  label: "Smoothing steps",
                  mono: true,
                  placeholder: "1",
                  type: "text",
                },
                {
                  disabledReason: conventionalOnly,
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
                    { disabledReason: "HighOrder requires quadratic connectivity.", label: "High order", value: "HighOrder" },
                    { label: "Relocate 3D", value: "Relocate3D" },
                  ],
                  type: "select",
                },
                {
                  disabledReason: conventionalOnly,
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
                  disabledReason: conventionalOnly,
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
                  disabledReason: conventionalOnly,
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
                  disabledReason: conventionalOnly,
                  key: "boundaryLayerCount",
                  label: "Boundary-layer count",
                  mono: true,
                  type: "text",
                },
                {
                  allowEmpty: true,
                  defaultDisplayUnit: "nm",
                  disabledReason: conventionalOnly,
                  key: "boundaryLayerThickness",
                  label: "Boundary-layer thickness",
                  min: 0,
                  minExclusive: true,
                  placeholder: "Inherit",
                  type: "quantity",
                  units: LENGTH_UNITS,
                },
                {
                  disabledReason: conventionalOnly,
                  key: "boundaryLayerStretching",
                  label: "Boundary-layer stretching",
                  mono: true,
                  type: "text",
                },
                {
                  disabledReason: conventionalOnly,
                  key: "boundaryLayerTargetSurfaceTags",
                  label: "Boundary-layer surface tags",
                  mono: true,
                  placeholder: "e.g. 1, 2",
                  type: "text",
                },
                {
                  disabledReason: conventionalOnly,
                  key: "boundaryLayerTargetCurveTags",
                  label: "Boundary-layer curve tags",
                  mono: true,
                  placeholder: "e.g. 3, 4",
                  type: "text",
                },
                {
                  disabledReason: conventionalOnly,
                  hint: 'Example: [{"kind":"nearest_surface_to_point","point":[0,0,8e-8]}]',
                  key: "boundaryLayerTargetSurfaceSelectors",
                  label: "Boundary-layer surface selectors (JSON)",
                  multiline: true,
                  placeholder: '[{"kind":"nearest_surface_to_point","point":[0,0,8e-8]}]',
                  type: "expression",
                  wide: true,
                },
                {
                  disabledReason: conventionalOnly,
                  key: "boundaryLayerTargetCurveSelectors",
                  label: "Boundary-layer curve selectors (JSON)",
                  multiline: true,
                  placeholder: "[]",
                  type: "expression",
                  wide: true,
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

            {
              id: "local-rules",
              icon: Grid3x3,
              title: "Local size rules",
              modeTabId: "refinement",
              defaultOpen: true,
              flush: true,
              rows: [{
                // Keep the draft, history and focus across policy and status refreshes.
                key: "configText",
                type: "custom",
                wide: true,
                render: (ctx) => (
                  <>
                    {geometryKind === "ImportedGeometry" && (
                      <ImportedStlSummary
                        geometry={geometryRec}
                        objectId={objectId}
                        sceneRevision={scene.data?.scene_revision ?? scene.data?.revision}
                      />
                    )}
                    <div className="mb-2 space-y-1 break-words text-xs tabular-nums">
                      <p>{savedFieldsText}</p>
                      {!usesShell(ctx.draft) && <p>Object build report · {fieldReportText}</p>}
                    </div>
                    {sceneObject?.role === "magnet" && <WoodpileShellEditor
                      key={"shell-" + policyKey}
                      objectId={objectId}
                      geometry={geometryRec}
                      publication={{
                        session: previewSession, binding: staleBinding ? "stale" : reportGeneration ? "current" : "unreported",
                        sceneRevision, generation: currentGeneration, meshRevision: sessionStatusData?.resources?.mesh_revision,
                        saved: ctx.draft.configText === ctx.baseline.configText && conflict === null &&
                          ctx.draft.policyMode === "custom" && ctx.baseline.policyMode === "custom",
                      }}
                      configText={ctx.draft.configText}
                      custom={ctx.draft.policyMode === "custom"}
                      onIncompatibleRequest={pendingEdit ? () => {
                        setRuleEdit(null);
                        setStatusFeedback({ tone: "warn", text: "This shell uses ordered refinement regions. Remove the profile before adding conventional size fields." });
                      } : undefined}
                      disabled={automaticBodyActive || (policyRes.status !== "ready" && !draftBase)}
                      onChange={configText => {
                        if (usesShell(ctx.draft) && hasShellOperations(configText) && ctx.draft.policyMode === "custom") {
                          // Only ordered operations changed. Project sizes on Apply
                          // instead of staging auxiliary sync flags as user edits.
                          ctx.patchDraft({ configText });
                        } else {
                          ctx.setField("configText", configText);
                          ctx.patchDraft({ present: true, policyMode: "custom" });
                        }
                      }}
                    />}
                    {cadReferenceOnly ? <CadReferencePreview objectId={objectId} sceneRevision={sceneRevision}
                      onOpened={pendingEdit ? () => setRuleEdit(null) : undefined} /> :
                      usesShell(ctx.draft) ? null : <LocalRuleEditor
                      key={JSON.stringify([sessionScopeKey, objectId])}
                      configText={ctx.draft.configText}
                      custom={ctx.draft.policyMode === "custom"}
                      disabled={policyRes.status !== "ready" && !draftBase}
                      hmax={ctx.draft.maximumElementSize}
                      hmin={ctx.draft.minimumElementSize}
                      objectId={objectId}
                      objects={scene.data?.objects ?? []}
                      pending={pendingEdit}
                      sceneRevision={sceneRevision}
                      catalogRef={cadCatalog}
                      savedFields={latest?.config?.size_fields}
                      reportGeneration={reportGeneration}
                      onConsumed={() => setRuleEdit(null)}
                      onChange={(configText, custom) => {
                        ctx.setField("configText", configText);
                        ctx.patchDraft({
                          policyMode: custom ? "custom" : "inherit",
                          present: custom,
                          ...(configText === ctx.baseline.configText
                            ? { configSynchronized: ctx.baseline.configSynchronized }
                            : {}),
                        });
                      }}
                    />}
                  </>
                ),
              }],
            },
            // TAB 2: Refinement & Size Fields
            {
              defaultOpen: true,
              icon: Ruler,
              id: "interface-transition",
              showWhen: d => !usesShell(d),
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
              showWhen: d => !usesShell(d),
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
              showWhen: d => !usesShell(d),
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
              showWhen: d => !usesShell(d),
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
    conflict,
    expectedRevision,
    policyKey,
    effectiveTarget,
    fdmMode,
    fdmModel,
    geometryKind,
    geometryRec,
    hoverSizeDistributionBin,
    kernel.commands,
    kernel.selection,
    objectId,
    objectName,
    femMode,
    sceneObject?.role,
    persistObjectPolicy,
    draftBase,
    pendingEdit,
    previewSession,
    cadReferenceOnly,
    currentGeneration,
    sessionStatusData?.resources?.mesh_revision,
    sceneRevision,
    reportGeneration,
    staleBinding,
    latest,
    policyRes.status,
    qualityRes.data,
    qualityStatistics,
    savedFieldsText,
    resource,
    runMeshBuildCommand,
    scene.data,
    sessionScopeKey,
    setStatusFeedback,
    fieldReportText,
    sharedDomainFreshness,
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
      key={policyKey}
      baseline={displayBaseline}
      onDraftDirtyChange={onDraftDirtyChange}
      applyRef={applyRef}
      options={selection.ref?.type === "scene-object"
        ? { initialModeTabId: selection.ref.initialMeshTab }
        : undefined}
      requestedModeTabId={pendingEdit ? "refinement" : undefined}
      seedStagedOverrides={restoredOverrides}
      selection={selection}
      spec={spec}
      onAfterFieldChange={handleAfterFieldChange}
      onControllerReady={handleControllerReady}
    />
  );
}

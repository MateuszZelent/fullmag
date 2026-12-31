"use client";

import { useCallback, useMemo, useState, useSyncExternalStore } from "react";
import { Layers } from "lucide-react";

import type {
  PlanarCropState,
  PlanarFieldSource,
  SceneResource,
  VisualizationStatePatch,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { useKernel } from "@/kernel/KernelContext";
import { createCommandContext } from "@/kernel/commands/commandContext";
import {
  useDomainMetaResource,
  useFdmMultilayerLayoutResource,
  useSceneResource,
} from "@/kernel/resources/geometryLifecycleResources";
import {
  planarFieldQueryFromMeta,
  usePlanarFieldMetaResource,
  usePlanarMaskResource,
} from "@/kernel/resources/planarFieldResources";
import { usePlanarMonitorsResource } from "@/kernel/resources/planarMonitorResources";
import { tensorProjectionOutputKind } from "@/kernel/api/tensorFieldProjection";
import {
  quantityCatalogEntrySpatialProjections,
  quantityCatalogEntrySupportsAnySpatialVisualization,
  resolveCanonicalQuantityId,
} from "@/kernel/api/quantityIds";
import { useFieldCatalogResource, useQuantityCatalogResource } from "@/kernel/resources/studyRuntimeResources";
import {
  planarGridResolutionPresets,
  planarSectionAxes,
  resolvePlanarSectionGeometry,
  resolvePlanarSectionGeometryFromMeta,
  withDomainNativeResolution,
  type PlanarSectionAxis,
  type PlanarSectionGeometry,
  type PlanarSectionPlane,
} from "@/kernel/visualization/planarSectionModel";
import { resolveSessionDiscretization } from "@/kernel/resources/sessionDiscretization";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import { resolveActiveLaneOperation } from "@/kernel/resources/useActiveLaneCapabilities";
import {
  AIRBOX_VISUALIZATION_TARGET,
  resolveVisualizationTargetFromSelection,
  targetForFdmNativeLayer,
  visualizationStateScopeIdForTarget,
} from "@/kernel/visualization/ObjectVisualizationController";
import {
  findPlanarTargetWireframeOverride,
  planarTargetPresentationReason,
  resolvePlanarTargetWireframeStyle,
} from "@/kernel/visualization/planarTargetPresentation";
import { useVisualizationStateResource } from "@/kernel/visualization/useVisualizationStateResource";
import {
  fieldMapSurfaceStore,
  useFieldMapSurfaceEvidenceStatus,
} from "@/kernel/visualization/fieldMapSurfaceStore";
import { projectPlanarPresentationState } from "@/kernel/visualization/planarPresentationProjection";
import {
  planarScopeCapability,
  resolvePlanarInspectorCapabilities,
  type FieldMapCapability,
} from "@/kernel/visualization/planarCapabilities";
import type { Selection } from "@/kernel/selection/selectionTypes";
import { resolveTargetBoundsMeters, type Vec3 } from "@/shared/domain/magnetization-texture/boundsResolver";
import {
  fieldMapDisplayStore,
  useFieldMapDisplayOptions,
  useFieldMapMeshTruncated,
  usePlanarSamplingState,
} from "@/modules/field-map/public";
import { resourceHasDisplayableData } from "@/kernel/resources/resourceState";

import { useRegisterInspectorEditSession } from "../InspectorEditSession";
import { FieldRow } from "../primitives/FieldRow";
import { InspectorGroup } from "../primitives/InspectorGroup";
import { SCALAR_COLOR_PALETTE_ITEMS } from "../panels/ObjectVisualizationPanelModel";
import {
  PlanarPointsSection,
  PlanarProvenanceSection,
  PlanarQualitySection,
  PlanarWireframeSection,
} from "./PlanarPresentationSections";
import { planarVisualizationCoverage } from "./VisualizationViewContext";
import {
  PlanarTargetFieldSection,
  type PlanarLayerPassReasons,
  type PlanarLayerWriteOptions,
} from "./PlanarTargetFieldSection";
import { PlanarFieldLayerList, type PlanarFieldLayerCandidate } from "./PlanarFieldLayerList";
import { PlanarSectionPlaneSection } from "./PlanarSectionPlaneSection";
import { PlanarCropViewSection } from "./PlanarCropViewSection";
import {
  addFieldLayer,
  createFieldLayer,
  effectivePlanarFieldLayers,
  fieldLayerTargetSupported,
  inheritedFieldLayer,
  isScalarQuantityOption,
  layerIdForTarget,
  layerVisible,
  PLANAR_FIELD_LAYERS_MAX,
  scopeKindForTarget,
  type PlanarFieldLayer,
  type PlanarFieldQuantityOption,
} from "./planarFieldLayers";
import { defaultPlanarDisplayPatch, planarDisplayDiffersFromDefault } from "./planarDisplayDefaults";
import { planarInteractionPatch, planarResolutionPatch } from "./presentationSemantics";

const currentFieldMapSectionGeometry = () => fieldMapSurfaceStore.get().sectionGeometry;
const serverFieldMapSectionGeometry = () => null;
const currentFieldMapObjectLayers = () => fieldMapSurfaceStore.get().objectLayers;
const SERVER_OBJECT_LAYERS: readonly never[] = [];
const serverFieldMapObjectLayers = () => SERVER_OBJECT_LAYERS;

const PLANE_COMMAND_IDS: Record<PlanarSectionPlane, string> = {
  xy: "field-map.plane.xy",
  xz: "field-map.plane.xz",
  yz: "field-map.plane.yz",
};

type PlanarPatch = NonNullable<VisualizationStatePatch["planar"]>;

const PLANAR_COMPONENTS = [
  "x", "y", "z", "u", "v", "normal", "magnitude", "in_plane_magnitude", "orientation",
] as const;

const AUTHORED_AXIS_INDEX: Record<PlanarSectionAxis, 0 | 1 | 2> = { x: 0, y: 1, z: 2 };

function asAuthoredRecord(value: unknown): Record<string, unknown> | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asAuthoredVec3(value: unknown): Vec3 | null {
  if (!Array.isArray(value) || value.length < 3) return null;
  const x = typeof value[0] === "number" && Number.isFinite(value[0]) ? value[0] : null;
  const y = typeof value[1] === "number" && Number.isFinite(value[1]) ? value[1] : null;
  const z = typeof value[2] === "number" && Number.isFinite(value[2]) ? value[2] : null;
  return x !== null && y !== null && z !== null ? [x, y, z] : null;
}

function isAuthoredFieldFileAsset(asset: Record<string, unknown>): boolean {
  const kind = typeof asset.kind === "string" ? asset.kind.trim().toLowerCase() : "";
  if (kind === "sampled" || kind === "field_file" || kind === "field-file" || kind === "imported_field") {
    return true;
  }
  return asset.source_mode === "field-file";
}

function authoredMagneticObjectIds(scene: SceneResource | null | undefined): string[] {
  if (!scene || !Array.isArray(scene.objects)) return [];
  const assets = Array.isArray(scene.magnetization_assets) ? scene.magnetization_assets : [];
  const ids: string[] = [];
  for (const rawObj of scene.objects) {
    const obj = asAuthoredRecord(rawObj);
    if (!obj || obj.visible === false) continue;
    const role = typeof obj.role === "string" ? obj.role.trim().toLowerCase() : "";
    if (role && role !== "magnet") continue;
    const id = typeof obj.id === "string" && obj.id.trim().length > 0 ? obj.id.trim() : null;
    if (!id) continue;
    const regions = Array.isArray(obj.regions) ? obj.regions : [];
    const hasRegionOverride = regions.some((rawRegion) => {
      const region = asAuthoredRecord(rawRegion);
      if (!region || region.enabled === false) return false;
      const init = asAuthoredRecord(asAuthoredRecord(region.texture_override)?.initial_magnetization);
      return Boolean(init && !isAuthoredFieldFileAsset(init));
    });
    const refId = typeof obj.magnetization_ref === "string" ? obj.magnetization_ref.trim() : "";
    const hasObjectAsset = Boolean(
      refId &&
      assets.some((rawAsset) => {
        const asset = asAuthoredRecord(rawAsset);
        return Boolean(asset && asset.id === refId && !isAuthoredFieldFileAsset(asset));
      }),
    );
    if (hasRegionOverride || hasObjectAsset) {
      ids.push(id);
    }
  }
  return ids;
}

function transformAuthoredCorner(pointLocal: Vec3, transform: Record<string, unknown> | null): Vec3 {
  if (!transform) return pointLocal;
  const scale = asAuthoredVec3(transform.scale) ?? [1, 1, 1];
  const translation = asAuthoredVec3(transform.translation) ?? [0, 0, 0];
  const pivot = asAuthoredVec3(transform.pivot) ?? [0, 0, 0];
  const rawQuat = Array.isArray(transform.rotation_quat) ? transform.rotation_quat : null;
  const quat: [number, number, number, number] =
    rawQuat && rawQuat.length >= 4 && rawQuat.slice(0, 4).every((c) => typeof c === "number" && Number.isFinite(c))
      ? [rawQuat[0] as number, rawQuat[1] as number, rawQuat[2] as number, rawQuat[3] as number]
      : [0, 0, 0, 1];
  const sx = (pointLocal[0] - pivot[0]) * scale[0];
  const sy = (pointLocal[1] - pivot[1]) * scale[1];
  const sz = (pointLocal[2] - pivot[2]) * scale[2];
  const qLen = Math.hypot(quat[0], quat[1], quat[2], quat[3]);
  let rx = sx;
  let ry = sy;
  let rz = sz;
  if (Number.isFinite(qLen) && qLen > 1e-14) {
    const qx = quat[0] / qLen;
    const qy = quat[1] / qLen;
    const qz = quat[2] / qLen;
    const qw = quat[3] / qLen;
    const tx = 2 * (qy * sz - qz * sy);
    const ty = 2 * (qz * sx - qx * sz);
    const tz = 2 * (qx * sy - qy * sx);
    rx = sx + qw * tx + (qy * tz - qz * ty);
    ry = sy + qw * ty + (qz * tx - qx * tz);
    rz = sz + qw * tz + (qx * ty - qy * tx);
  }
  return [pivot[0] + rx + translation[0], pivot[1] + ry + translation[1], pivot[2] + rz + translation[2]];
}

function resolveAuthoredSectionFallback(
  scene: SceneResource | null | undefined,
  objectIds: readonly string[],
  plane: PlanarSectionPlane,
): { sectionGeometry: PlanarSectionGeometry | null; fullBounds: readonly [number, number, number, number] | null } {
  if (!scene || objectIds.length === 0) {
    return { sectionGeometry: null, fullBounds: null };
  }
  const minW: Vec3 = [Number.POSITIVE_INFINITY, Number.POSITIVE_INFINITY, Number.POSITIVE_INFINITY];
  const maxW: Vec3 = [Number.NEGATIVE_INFINITY, Number.NEGATIVE_INFINITY, Number.NEGATIVE_INFINITY];
  for (const objectId of objectIds) {
    const bounds = resolveTargetBoundsMeters(scene, { kind: "object", objectId });
    const obj = asAuthoredRecord(scene.objects?.find((entry) => entry.id === objectId));
    const transform = asAuthoredRecord(obj?.transform);
    for (let ix = 0; ix < 2; ix += 1) {
      for (let iy = 0; iy < 2; iy += 1) {
        for (let iz = 0; iz < 2; iz += 1) {
          const world = transformAuthoredCorner(
            [
              ix === 0 ? bounds.localMin[0] : bounds.localMax[0],
              iy === 0 ? bounds.localMin[1] : bounds.localMax[1],
              iz === 0 ? bounds.localMin[2] : bounds.localMax[2],
            ],
            transform,
          );
          if (world[0] < minW[0]) minW[0] = world[0];
          if (world[1] < minW[1]) minW[1] = world[1];
          if (world[2] < minW[2]) minW[2] = world[2];
          if (world[0] > maxW[0]) maxW[0] = world[0];
          if (world[1] > maxW[1]) maxW[1] = world[1];
          if (world[2] > maxW[2]) maxW[2] = world[2];
        }
      }
    }
  }
  if (!minW.every(Number.isFinite) || !maxW.every(Number.isFinite)) {
    return { sectionGeometry: null, fullBounds: null };
  }
  const axes = planarSectionAxes(plane);
  const nIdx = AUTHORED_AXIS_INDEX[axes.normal];
  const uIdx = AUTHORED_AXIS_INDEX[axes.u];
  const vIdx = AUTHORED_AXIS_INDEX[axes.v];
  const normalMin = minW[nIdx];
  const normalMax = maxW[nIdx];
  const sectionGeometry: PlanarSectionGeometry | null =
    normalMax > normalMin
      ? {
          plane,
          ...axes,
          normalMin,
          normalMax,
          normalExtent: normalMax - normalMin,
          layerCount: null,
          layerSpacing: null,
          nativeResolution: null,
        }
      : null;
  const fullBounds: readonly [number, number, number, number] | null =
    maxW[uIdx] > minW[uIdx] && maxW[vIdx] > minW[vIdx]
      ? [minW[uIdx], maxW[uIdx], minW[vIdx], maxW[vIdx]]
      : null;
  return { sectionGeometry, fullBounds };
}

function capabilityReason(capability: FieldMapCapability): string | undefined {
  if (capability.enabled) return undefined;
  switch (capability.reasonCode) {
    case "fdm_scope_not_supported":
      return "Structured FDM sampling does not support mesh-part scope.";
    case "fem_layer_scope_not_supported":
      return "Native layer scope requires an FDM multilayer carrier.";
    case "mesh_overlay_unavailable":
      return "Mesh overlay is unavailable for this sample.";
    case "occupancy_mask_unavailable":
      return "Sample points require the canonical occupancy mask.";
    case "planar_meta_unavailable":
      return "Planar sample metadata is not materialized.";
    case "mesh_overlay_codec_unsupported":
      return "Mesh overlay requires the fmcs.v4 or fmfg.v1 descriptor codec.";
    case "target_boundaries_unavailable":
      return "FDM structured-grid overlays do not publish exact target boundaries.";
    case "boundaries_not_exact":
      return "Exact boundaries are unavailable for this overlay descriptor.";
    case "quantity_not_vector":
      return "The selected scalar quantity has no vector components.";
    case "quantity_not_spatial":
      return "The selected quantity is not spatially sampleable.";
    case "airbox_carrier_unresolved":
      return "Waiting for the backend to resolve the Airbox carrier.";
    default:
      return capability.reasonCode
        ? `Unavailable for the selected planar sample: ${capability.reasonCode}`
        : "This control is unavailable for the selected planar sample.";
  }
}

/**
 * Inspector 2D tab (spec 23 §5): status line, expanded Field layers & Field
 * in <target>, expanded Section plane (single XY|XZ|YZ control), unified
 * FDM/FEM Mesh & Discretization, Wireframe, Crop and view, and Provenance.
 * Every control writes immediately.
 */
export function PlanarVisualizationSection({ selection }: { selection: Selection }) {
  const kernel = useKernel();
  const { visualizationSync } = kernel;
  const visualization = useVisualizationStateResource();
  const planar = projectPlanarPresentationState(visualization.data, visualization.optimisticData);
  const layerModel = planar?.layer_model ?? "legacy";
  const legacy = layerModel !== "layers";
  const planarTarget = resolveVisualizationTargetFromSelection(selection);
  const planarTargetReason = planarTargetPresentationReason(planarTarget, visualization.data?.targets);
  const registryTargets = visualization.data?.targets;
  // The editor shows the newest optimistic list; the canvas keeps its own
  // projection. A live legacy state is shown as the list its migration makes.
  const fieldLayers = planar
    ? effectivePlanarFieldLayers({
        ...planar,
        field_overlays: visualization.optimisticData?.planar?.field_overlays
          ?? visualization.data?.planar?.field_overlays
          ?? planar.field_overlays,
      })
    : [];
  const coverage = planarVisualizationCoverage(selection);
  const selectionKey = selection.nodeId ?? "";
  const [pickedLayer, setPickedLayer] = useState<{ key: string; id: string } | null>(null);
  const surfaceEvidence = useFieldMapSurfaceEvidenceStatus();
  const displayOptions = useFieldMapDisplayOptions();
  const meshTruncated = useFieldMapMeshTruncated();
  const monitors = usePlanarMonitorsResource({ enabled: coverage.supported });
  const publishedGeometry = useSyncExternalStore(
    fieldMapSurfaceStore.subscribe,
    currentFieldMapSectionGeometry,
    serverFieldMapSectionGeometry,
  );
  // Named object sections come from the mounted 2D surface (one owner).
  const objectLayers = useSyncExternalStore(
    fieldMapSurfaceStore.subscribe,
    currentFieldMapObjectLayers,
    serverFieldMapObjectLayers,
  );
  const fieldCatalog = useFieldCatalogResource({ enabled: coverage.supported });
  const quantityCatalog = useQuantityCatalogResource({ enabled: coverage.supported });
  const scene = useSceneResource({ enabled: coverage.supported });
  const domain = useDomainMetaResource({ enabled: coverage.supported });
  const authoredObjectIds = useMemo(() => authoredMagneticObjectIds(scene.data), [scene.data]);
  const hasAuthoredMagnetization = authoredObjectIds.length > 0;
  const discretization = useSessionStatusSelector(
    (status) => resolveSessionDiscretization(status.data),
    { enabled: coverage.supported },
  );
  const meshQualitySupported = useSessionStatusSelector(
    (status) => {
      const caps = status.data?.capabilities;
      if (!caps) return false;
      const lane = resolveSessionDiscretization(status.data);
      if (lane !== "fem") return false;
      const sharedMeshOp = resolveActiveLaneOperation(caps.active_lane ?? null, "shared_mesh_build");
      return sharedMeshOp.enabled || Boolean(caps.explicit_topology);
    },
    { enabled: coverage.supported },
  );
  const fdmMultilayer = useFdmMultilayerLayoutResource({
    enabled: coverage.supported && discretization === "fdm",
  });
  const planarSourceKey = planar?.source?.kind === "monitor" ? planar.source.monitor_id ?? "" : "default";
  /* Keep the source object stable: resource hooks use its identity in their
   * canonical query key, while the React compiler cannot prove the derived
   * presentation object is immutable. */
  /* eslint-disable react-hooks/preserve-manual-memoization */
  const defaultSliceKey = planar ? JSON.stringify(planar.default_slice) : undefined;
  const source = useMemo<PlanarFieldSource>(() => {
    if (planarSourceKey !== "default" && planarSourceKey.length > 0) {
      return { kind: "monitor", monitorId: planarSourceKey };
    }
    return { kind: "default", sliceKey: defaultSliceKey };
  }, [defaultSliceKey, planarSourceKey]);
  /* eslint-enable react-hooks/preserve-manual-memoization */
  // The base sample carries the frame, section and mesh evidence of every layer.
  const quantityId = planar?.quantity_id ?? "";
  const quantityComponent = planar?.component ?? "magnitude";
  const samplingState = usePlanarSamplingState({ enabled: coverage.supported, scene, source });
  const sampleEnabled = coverage.supported && planar !== null && samplingState === "sample";
  const meta = usePlanarFieldMetaResource(
    quantityId,
    source,
    planar
      ? {
          component: quantityComponent,
          resolution_x: planar.resolution.width,
          resolution_y: planar.resolution.height,
          scope_id: planar.view_scope.kind === "mesh_part" ? planar.view_scope.scope_id : undefined,
          scope_kind: planar.view_scope.kind,
        }
      : {},
    { enabled: sampleEnabled },
  );
  const canonicalSample = meta.data ? planarFieldQueryFromMeta(quantityId, source, meta.data) : null;
  const mask = usePlanarMaskResource(
    quantityId,
    source,
    canonicalSample?.ok ? canonicalSample.query : {},
    { enabled: sampleEnabled && canonicalSample?.ok === true },
  );

  const resetDisplay = useCallback(() => {
    visualizationSync.queuePatch({ planar: defaultPlanarDisplayPatch() });
    fieldMapDisplayStore.reset();
    void visualizationSync.flushNow?.();
  }, [visualizationSync]);
  const acceptLiveChanges = useCallback(() => true, []);
  useRegisterInspectorEditSession(
    planar ? "liveViewport" : null,
    false,
    planar ? planarDisplayDiffersFromDefault(planar) : false,
    true,
    undefined,
    acceptLiveChanges,
    resetDisplay,
  );

  if (!coverage.supported) {
    return (
      <InspectorGroup title="2D visualization">
        <FieldRow label="Availability" value="Not a spatial target" />
        <FieldRow label="Reason" value="quantity_or_target_not_spatial" />
      </InspectorGroup>
    );
  }
  if (!planar) {
    return (
      <InspectorGroup title="2D visualization">
        <FieldRow
          label="Availability"
          value={visualization.status === "error" ? "Unavailable" : "Loading planar visualization state"}
        />
      </InspectorGroup>
    );
  }

  const patch = (next: PlanarPatch) => visualizationSync.queuePatch({ planar: next });
  const writeLayers = (layers: PlanarFieldLayer[], touchedLayerId: string, options?: PlanarLayerWriteOptions) => {
    // The first edit of a legacy state converts it, as the backend migration does.
    visualizationSync.queuePlanarFieldOverlayPatch(
      { planar: { field_overlays: layers, ...(legacy ? { layer_model: "layers" as const } : {}) } },
      touchedLayerId,
    );
    if (options?.flush || legacy) void visualizationSync.flushNow?.();
  };
  const runCommand = (commandId: string) =>
    void kernel.commands.execute(commandId, createCommandContext("inspector", kernel));

  // Quantity options of the layer editor — supports 1-comp scalars, 2/3-comp vectors, and tensors (2D-08).
  const availableQuantities = (fieldCatalog.data?.quantities ?? []).filter(
    (quantity) =>
      quantity.available &&
      quantity.location?.trim().toLowerCase() !== "global" &&
      (!quantityCatalog.data ||
        Boolean(quantityCatalog.data.quantities.find((entry) => entry.id === quantity.quantity_id &&
          quantityCatalogEntrySupportsAnySpatialVisualization(entry)))),
  );
  const backendLayerQuantities = availableQuantities.flatMap<PlanarFieldQuantityOption>((quantity) => {
    const entry = quantityCatalog.data?.quantities.find((candidate) => candidate.id === quantity.quantity_id);
    const projections = quantityCatalogEntrySpatialProjections(entry);
    if (entry?.tensor != null) {
      if (projections.length === 0) return [];
      return [{
        id: quantity.quantity_id,
        label: quantity.label,
        unit: quantity.unit,
        vector: projections.some((projection) => tensorProjectionOutputKind(projection.value) === "vector"),
        components: projections.map((projection) => ({
          ...projection,
          outputKind: tensorProjectionOutputKind(projection.value) ?? "scalar",
        })),
      }];
    }
    if (quantity.components === 1) {
      return [{
        id: quantity.quantity_id,
        label: quantity.label,
        unit: quantity.unit,
        vector: false,
        components: [{ value: "magnitude", label: "Scalar value", outputKind: "scalar" as const }],
      }];
    }
    if (quantity.components !== 2 && quantity.components !== 3) return [];
    return [{
      id: quantity.quantity_id,
      label: quantity.label,
      unit: quantity.unit,
      vector: true,
      components: PLANAR_COMPONENTS.map((value) => ({ value, label: value.replaceAll("_", " ") })),
    }];
  });
  const layerQuantities: PlanarFieldQuantityOption[] =
    hasAuthoredMagnetization &&
    !backendLayerQuantities.some((quantity) => resolveCanonicalQuantityId(quantity.id) === "m")
      ? [
          {
            id: "m",
            label: "Magnetization",
            unit: "1",
            vector: true,
            components: PLANAR_COMPONENTS.map((value) => ({ value, label: value.replaceAll("_", " ") })),
          },
          ...backendLayerQuantities,
        ]
      : backendLayerQuantities;

  // Unified FDM + FEM layer targets and scope candidates gated by session capabilities (2D-08).
  const airboxLabel = registryTargets?.airbox.label ?? "Airbox";
  const objectTargets: PlanarFieldLayerCandidate[] = (registryTargets?.objects ?? []).map((entry) => ({
    group: "Objects",
    id: `object:${entry.scope_id}`,
    label: entry.label ?? entry.scope_id,
    target: { id: `object:${entry.scope_id}`, kind: "object" as const, label: entry.label ?? entry.scope_id },
  }));

  const meshPartScopeAllowed = planarScopeCapability({ discretization, scopeKind: "mesh_part" }).enabled;
  const partTargets: PlanarFieldLayerCandidate[] = meshPartScopeAllowed
    ? (registryTargets?.parts ?? [])
        .filter((entry) => entry.scope_id !== "airbox" && entry.scope_id !== "part:__air__")
        .map((entry) => ({
          group: "Mesh parts",
          id: `part:${entry.scope_id}`,
          label: entry.label ?? entry.scope_id,
          target: { id: `part:${entry.scope_id}`, kind: "part" as const, label: entry.label ?? entry.scope_id },
        }))
    : [];

  const regionScopeAllowed = planarScopeCapability({ discretization, scopeKind: "region" }).enabled;
  const regionTargets: PlanarFieldLayerCandidate[] = regionScopeAllowed
    ? (scene.data?.objects ?? []).flatMap<PlanarFieldLayerCandidate>((rawObj) => {
        const obj = asAuthoredRecord(rawObj);
        const objectId = typeof obj?.id === "string" && obj.id.trim() ? obj.id.trim() : null;
        if (!objectId || obj?.visible === false) return [];
        const objectLabel =
          objectTargets.find((entry) => entry.id === `object:${objectId}`)?.label ??
          (typeof obj?.name === "string" && obj.name.trim() ? obj.name.trim() : objectId);
        const regions = Array.isArray(obj?.regions) ? obj.regions : [];
        return regions.flatMap<PlanarFieldLayerCandidate>((rawRegion) => {
          const region = asAuthoredRecord(rawRegion);
          if (!region || region.enabled === false) return [];
          const regionId = typeof region.id === "string" && region.id.trim() ? region.id.trim() : null;
          if (!regionId) return [];
          const regionName = typeof region.name === "string" && region.name.trim() ? region.name.trim() : regionId;
          const targetId = `region:${objectId}:${encodeURIComponent(regionId)}`;
          const label = `${objectLabel} / ${regionName}`;
          return [{
            group: "Regions",
            id: targetId,
            label,
            target: { id: targetId, kind: "region" as const, label },
          }];
        });
      })
    : [];

  const fdmLayerScopeAllowed = planarScopeCapability({ discretization, scopeKind: "layer" }).enabled;
  const fdmLayerTargets: PlanarFieldLayerCandidate[] =
    fdmLayerScopeAllowed && fdmMultilayer.data?.available
      ? (fdmMultilayer.data.layers ?? []).map((layerEntry) => {
          const target = targetForFdmNativeLayer(layerEntry.layer_id, layerEntry.magnet_name || layerEntry.layer_id);
          return {
            group: "Multilayer FDM",
            id: layerIdForTarget(target),
            label: layerEntry.magnet_name || layerEntry.layer_id,
            target,
          };
        })
      : [];

  const allCandidates: PlanarFieldLayerCandidate[] = [
    { group: "Domain", id: "all", label: "All objects", target: "all" },
    { group: "Domain", id: "airbox", label: airboxLabel, target: AIRBOX_VISUALIZATION_TARGET },
    ...objectTargets,
    ...regionTargets,
    ...partTargets,
    ...fdmLayerTargets,
  ];

  const targetLabelForLayer = (layer: PlanarFieldLayer): string => {
    if (layer.id === "all") return "All objects";
    if (layer.view_scope.kind === "airbox") return airboxLabel;
    if (layer.view_scope.kind === "object") {
      const scopeId = layer.view_scope.scope_id;
      return objectTargets.find((entry) => entry.id === `object:${scopeId}`)?.label ?? scopeId;
    }
    if (layer.view_scope.kind === "mesh_part") {
      const scopeId = layer.view_scope.scope_id;
      return partTargets.find((entry) => entry.id === `part:${scopeId}`)?.label ?? scopeId;
    }
    if (layer.view_scope.kind === "region") {
      const { scope_id: objectId, region_id: regionId } = layer.view_scope;
      const canonicalId = `region:${objectId}:${encodeURIComponent(regionId)}`;
      return regionTargets.find((entry) => entry.id === canonicalId)?.label ?? `${objectId} / ${regionId}`;
    }
    if (layer.view_scope.kind === "layer") {
      const scopeId = layer.view_scope.scope_id;
      return fdmLayerTargets.find((entry) => entry.id === `layer:${scopeId}`)?.label ?? scopeId;
    }
    return "scope_id" in layer.view_scope && typeof layer.view_scope.scope_id === "string"
      ? layer.view_scope.scope_id
      : layer.id;
  };

  const layerIds = new Set(fieldLayers.map((layer) => layer.id));
  const candidates = allCandidates.filter((candidate) => !layerIds.has(candidate.id));

  // Selection: a tree target selects its layer; a row click selects any layer.
  const selectedTarget = fieldLayerTargetSupported(planarTarget) && planarTarget ? planarTarget : null;
  const selectedTargetLayerId = selectedTarget ? layerIdForTarget(selectedTarget) : null;
  const selectedLayerId = pickedLayer?.key === selectionKey
    ? pickedLayer.id
    : selectedTargetLayerId ?? fieldLayers[0]?.id ?? null;
  const selectedLayer = fieldLayers.find((layer) => layer.id === selectedLayerId) ?? null;
  const emptyTarget: PlanarFieldLayerCandidate | null = !selectedLayer && selectedTarget && selectedTargetLayerId
    ? {
        id: selectedTargetLayerId,
        label: selectedTargetLayerId === "airbox"
          ? airboxLabel
          : allCandidates.find((entry) => entry.id === selectedTargetLayerId)?.label
            ?? selectedTarget.label
            ?? visualizationStateScopeIdForTarget(selectedTarget),
        target: selectedTarget,
      }
    : null;
  const inherited = emptyTarget ? inheritedFieldLayer(fieldLayers, emptyTarget.target) : null;

  // Field-layer availability comes from planarScopeCapability (not wireframe override support).
  const selectedScopeReason = selectedTarget
    ? capabilityReason(planarScopeCapability({ discretization, scopeKind: scopeKindForTarget(selectedTarget) }))
    : undefined;
  const fieldTargetReason = selectedLayer
    ? selectedLayer.id === selectedTargetLayerId
      ? selectedScopeReason ?? (selectedTarget?.kind === "object" || selectedTarget?.kind === "part" || selectedTarget?.kind === "airbox" ? planarTargetReason : undefined)
      : capabilityReason(planarScopeCapability({ discretization, scopeKind: selectedLayer.view_scope.kind }))
    : emptyTarget
      ? selectedScopeReason ?? (selectedTarget?.kind === "object" || selectedTarget?.kind === "part" || selectedTarget?.kind === "airbox" ? planarTargetReason : undefined)
      : undefined;

  const addLayer = (candidate: PlanarFieldLayerCandidate, chosenQuantityId?: string) => {
    let layer = createFieldLayer(candidate.target);
    const options = layer.view_scope.kind === "airbox"
      ? layerQuantities.filter((quantity) => quantity.id !== "m")
      : layerQuantities;
    const chosen = chosenQuantityId ?? layer.quantity_id;
    if (options.length > 0 && (chosen !== layer.quantity_id || !options.some((quantity) => quantity.id === chosen))) {
      const quantity = options.find((option) => option.id === chosen) ?? options[0]!;
      const component = quantity.components.find((option) => option.value === "magnitude")?.value
        ?? quantity.components[0]?.value
        ?? "magnitude";
      const scalar = isScalarQuantityOption(quantity);
      layer = {
        ...layer,
        quantity_id: quantity.id,
        component: component as PlanarFieldLayer["component"],
        // Direction colours belong to magnetization; scalars and other fields start with a scalar palette.
        colormap: quantity.id === "m" && !scalar ? layer.colormap : SCALAR_COLOR_PALETTE_ITEMS[0]?.value ?? "viridis",
        ...(scalar ? { vectors_visible: false, streamlines_visible: false } : {}),
      };
    }
    const result = addFieldLayer(fieldLayers, layer);
    if ("refused" in result) return;
    writeLayers(result.layers, layer.id, { flush: true });
    setPickedLayer({ key: selectionKey, id: layer.id });
    fieldMapDisplayStore.setActiveLayerId(layer.id);
  };

  const isScalarLayer = (layer: PlanarFieldLayer): boolean =>
    isScalarQuantityOption(layerQuantities.find((quantity) => quantity.id === layer.quantity_id));

  // Base-sample capabilities (mesh descriptor, occupancy) shared by all layers.
  const selectedDescriptor = fieldCatalog.data?.quantities.find((quantity) => quantity.quantity_id === quantityId);
  const catalogQuantity = quantityCatalog.data?.quantities.find((entry) => entry.id === quantityId);
  const tensor = catalogQuantity?.tensor;
  const liveMetaAvailable = resourceHasDisplayableData(meta);
  const isMagnetizationBase = !quantityId || resolveCanonicalQuantityId(quantityId) === "m";
  const authoredMetaFallback = hasAuthoredMagnetization && isMagnetizationBase && !liveMetaAvailable;
  const effectiveDescriptor =
    selectedDescriptor?.available
      ? selectedDescriptor
      : authoredMetaFallback
        ? { available: true, components: 3, label: "Magnetization", location: "node", quantity_id: "m", unit: "1" }
        : selectedDescriptor;
  const capabilities = resolvePlanarInspectorCapabilities({
    descriptor: meta.data
      ? {
          available: meta.data.mesh_overlay_descriptor.available,
          boundaryClassification: meta.data.mesh_overlay_descriptor.boundary_classification,
          codec: meta.data.mesh_overlay_descriptor.codec,
          geometrySource: meta.data.mesh_overlay_descriptor.geometry_source,
        }
      : null,
    discretization,
    metaAvailable: liveMetaAvailable || authoredMetaFallback,
    metaErrorCode: authoredMetaFallback ? null : (meta.error instanceof ControlRoomApiError ? meta.error.code : null),
    occupancyAvailable: resourceHasDisplayableData(mask) || authoredMetaFallback,
    component: quantityComponent,
    quantity: effectiveDescriptor,
    tensor,
    catalogQuantity,
    scopeKind: planar.view_scope.kind,
  });
  const passReasons: PlanarLayerPassReasons = {
    ...(capabilities.mesh.enabled ? {} : { mesh: capabilityReason(capabilities.mesh) }),
    ...(capabilities.points.enabled ? {} : { points: capabilityReason(capabilities.points) }),
  };

  // Section geometry: enrich with FDM `domain.data.grid` nativeResolution so 1:1 / 1/2 / 1/4 presets stay live (2D-07).
  const plane = planar.default_slice.plane as PlanarSectionPlane;
  const authoredSectionFallback =
    hasAuthoredMagnetization && !liveMetaAvailable
      ? resolveAuthoredSectionFallback(scene.data, authoredObjectIds, plane)
      : null;
  const sectionGeometry =
    withDomainNativeResolution(publishedGeometry, domain.data)
    ?? resolvePlanarSectionGeometryFromMeta(meta.data?.section, plane, domain.data)
    ?? resolvePlanarSectionGeometry(domain.data, plane)
    ?? authoredSectionFallback?.sectionGeometry
    ?? null;
  const axes = planarSectionAxes(plane);
  const fullBoundsRaw = meta.data?.frame.full_bounds_uv_m ?? meta.data?.frame.bounds_uv_m;
  const liveFullBounds = fullBoundsRaw && fullBoundsRaw.length === 4 && fullBoundsRaw.every(Number.isFinite)
    ? [fullBoundsRaw[0]!, fullBoundsRaw[1]!, fullBoundsRaw[2]!, fullBoundsRaw[3]!] as const
    : null;
  const fullBounds = liveFullBounds ?? authoredSectionFallback?.fullBounds ?? null;
  const resolutionPresets = source.kind === "default" ? planarGridResolutionPresets(sectionGeometry) : [];

  const visibleLayerCount = fieldLayers.filter(layerVisible).length;
  const layerState = visibleLayerCount === 0
    ? "No visible field layer"
    : surfaceEvidence === "ready"
      ? "Live"
      : surfaceEvidence === "error"
        ? "Error"
        : surfaceEvidence === "loading"
          ? "Loading frame"
          : meta.status === "ready" || authoredMetaFallback
            ? "2D view closed"
            : meta.status === "error"
              ? "Unavailable"
              : "Loading";
  const empty = samplingState === "empty";
  const dataState = empty ? "No objects" : layerState;
  const meshState = empty ? "No mesh" : capabilities.mesh.enabled ? "Mesh ready" : "Mesh unavailable";
  const meshTone = empty ? "neutral" : capabilities.mesh.enabled ? "success" : "degraded";
  const discretizationBadge = discretization === "fem" ? "FEM" : discretization === "fdm" ? "FDM" : null;

  const planarTargetOverride = planarTarget && planarTargetReason === undefined
    ? findPlanarTargetWireframeOverride(planar.target_overrides, planarTarget)
    : undefined;
  const planarWireframeStyle = planarTarget && planarTargetReason === undefined
    ? resolvePlanarTargetWireframeStyle(planar.wireframe_style, planar.target_overrides, planarTarget)
    : planar.wireframe_style;

  const meshCodec = meta.data?.mesh_overlay_descriptor?.codec ?? null;
  const cutElementCount = meta.data?.section?.cut_element_count ?? null;

  return (
    <div className="fm-inspector-panel grid min-w-0 gap-fm-inspector-group" data-planar-layer-model={layerModel}>
      <p
        aria-label="2D view status"
        className="fm-planar-status-line"
        data-state={dataState === "Live" ? "live" : dataState === "Error" ? "error" : "idle"}
        role="status"
      >
        <span className="fm-planar-status-line__item" data-tone={dataState === "Live" ? "success" : "neutral"}>{dataState}</span>
        <span className="fm-planar-status-line__item" data-tone={meshTone}>{meshState}</span>
        {discretizationBadge ? (
          <span className="fm-planar-status-line__pill" data-lane={discretization}>
            {discretizationBadge}
          </span>
        ) : null}
      </p>

      <InspectorGroup
        collapsible
        defaultOpen
        badge={`${fieldLayers.length} / ${PLANAR_FIELD_LAYERS_MAX}`}
        description="Every object, region, mesh part, layer, or Airbox with its own setting. Top row draws first."
        icon={<Layers aria-hidden="true" size={16} strokeWidth={1.75} />}
        title="Field layers"
        variant="nav"
      >
        <PlanarFieldLayerList
          candidates={candidates}
          isScalarLayer={isScalarLayer}
          layers={fieldLayers}
          selectedLayerId={selectedLayer?.id ?? null}
          targetLabel={targetLabelForLayer}
          viewMasks={planar.layers}
          onAdd={(candidate) => addLayer(candidate)}
          onSelect={(id) => {
            setPickedLayer({ key: selectionKey, id });
            fieldMapDisplayStore.setActiveLayerId(id);
          }}
          onWrite={writeLayers}
        />
      </InspectorGroup>

      <PlanarTargetFieldSection
        contourLevels={displayOptions.contourLevels}
        emptyTarget={emptyTarget}
        inherited={inherited}
        layer={selectedLayer}
        layers={fieldLayers}
        passReasons={passReasons}
        quantities={layerQuantities}
        targetLabel={selectedLayer ? targetLabelForLayer(selectedLayer) : ""}
        targetReason={fieldTargetReason}
        vectorBudget={planar.resolution.vector_budget}
        viewMasks={planar.layers}
        onAdd={addLayer}
        onContourLevelsChange={(levels) => fieldMapDisplayStore.setContourLevels(levels)}
        onVectorBudgetChange={(budget) =>
          patch(planarResolutionPatch(planar.resolution, { vector_budget: Math.round(budget) }))
        }
        onWrite={writeLayers}
      />

      <PlanarSectionPlaneSection
        cutElementCount={cutElementCount}
        defaultSlice={planar.default_slice}
        geometry={sectionGeometry}
        monitors={monitors.data?.monitors ?? []}
        objectLayers={objectLayers}
        source={planar.source}
        onSelectPlane={(nextPlane) => runCommand(PLANE_COMMAND_IDS[nextPlane])}
        patch={patch}
      />

      <PlanarQualitySection
        boundariesCapability={capabilities.boundaries}
        canOpenMeshQuality={meshQualitySupported}
        capability={capabilities.raster}
        cellSpacing={sectionGeometry?.cellSpacing ?? null}
        cutElementCount={cutElementCount}
        discretization={discretization}
        interaction={planar.interaction}
        layers={planar.layers}
        meshCodec={meshCodec}
        meshTruncated={meshTruncated}
        quality={planar.quality}
        rasterSmoothing={displayOptions.rasterSmoothing}
        resolution={planar.resolution}
        resolutionPresets={resolutionPresets}
        onOpenMeshQuality={() => runCommand("mesh.open-quality")}
        onRasterSmoothingChange={(mode) => fieldMapDisplayStore.setRasterSmoothing(mode)}
        patch={patch}
      />

      {planar.layers.mesh || planar.layers.boundaries ? (
        <PlanarWireframeSection
          disabled={planarTarget === null || planarTargetReason !== undefined}
          hasOverride={planarTargetOverride !== undefined}
          onReset={() => {
            if (planarTarget && planarTargetReason === undefined) {
              visualizationSync.queuePlanarTargetOverride({ kind: "remove", target: planarTarget });
            }
          }}
          onStyleChange={(wireframeStyle) => {
            if (planarTarget && planarTargetReason === undefined) {
              visualizationSync.queuePlanarTargetOverride({ kind: "upsert", target: planarTarget, wireframeStyle });
            }
          }}
          reason={planarTargetReason}
          style={planarWireframeStyle}
        />
      ) : null}

      <PlanarCropViewSection
        aspectMode={displayOptions.aspectMode}
        axisLabels={axes}
        crop={planar.crop ?? null}
        fullBounds={fullBounds}
        zoom={planar.interaction.zoom}
        onAspectModeChange={(mode) => fieldMapDisplayStore.setAspectMode(mode)}
        onClear={() => visualizationSync.queuePlanarCropPatch(null)}
        onCrop={(crop: PlanarCropState) => visualizationSync.queuePlanarCropPatch(crop)}
        onFit={() => runCommand("field-map.fit")}
        onZoomChange={(zoom) => patch(planarInteractionPatch(planar.interaction, { zoom }))}
      />

      {planar.layers.points ? <PlanarPointsSection patch={patch} style={planar.point_style} /> : null}

      <PlanarProvenanceSection meta={meta} source={source} />
    </div>
  );
}

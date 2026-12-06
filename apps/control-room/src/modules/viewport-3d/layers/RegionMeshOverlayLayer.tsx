"use client";

import type { ThreeEvent } from "@react-three/fiber";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useSyncExternalStore,
} from "react";
import { BufferAttribute, BufferGeometry, type Material } from "three";

import { createViewport3DGpuUploadManager } from "../build-engine/gpu/viewport3dGpuUploadManager";
import type {
  Viewport3DGpuUploadChunk,
  Viewport3DGpuUploadManager,
} from "../build-engine/gpu/viewport3dGpuUploadTypes";
import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import type { Viewport3DDirtyReason } from "../viewport3dTypes";
import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import { useViewport3DTrimAndPeelState } from "../viewport3dStore";
import { isTargetAffectedByViewport3DTrim } from "../viewport3dTrimModel";
import { applyViewport3DTrimShaderPatch } from "../viewport3dTrimShader";
import { type RegionMeshOverlayModel } from "./regionOverlayModel";
import { materialPolicyProps, RENDER_POLICIES } from "./viewport3DRenderPolicy";
import type { RegionOverlaySelection } from "./RegionOverlayLayer";

export interface RegionMeshOverlayLayerProps {
  models: readonly RegionMeshOverlayModel[];
  onSelectRegion?: (selection: RegionOverlaySelection) => void;
  selectedObjectId?: string | null;
  targetVisualizationRevision?: string | number | null;
  topologyRevision?: string | number | null;
  tracker: Viewport3DResourceTracker;
  visible?: boolean;
}

const CSS_VARIABLE_COLOR_PATTERN = /^var\((--[-_a-zA-Z0-9]+)\)$/;
const REGION_MESH_OVERLAY_UPLOAD_FRAME_BUDGET_MS = 3;

function regionMeshOverlayIdentity(model: RegionMeshOverlayModel): string {
  return `${encodeURIComponent(model.objectId)}:${encodeURIComponent(model.regionId)}`;
}

interface RegionMeshOverlayGeometrySnapshot {
  readonly geometry: BufferGeometry | null;
  readonly version: number;
}

interface RegionMeshOverlayGeometryStore {
  readonly getSnapshot: () => RegionMeshOverlayGeometrySnapshot;
  readonly publish: (geometry: BufferGeometry | null) => void;
  readonly subscribe: (listener: () => void) => () => void;
}

const EMPTY_REGION_MESH_OVERLAY_GEOMETRY_SNAPSHOT:
  RegionMeshOverlayGeometrySnapshot = {
    geometry: null,
    version: 0,
  };

function resolveCssColorToken(color: string): string {
  const match = CSS_VARIABLE_COLOR_PATTERN.exec(color.trim());
  if (!match || typeof document === "undefined") return color;

  const resolved = getComputedStyle(document.documentElement)
    .getPropertyValue(match[1])
    .trim();
  return resolved || color;
}

export function RegionMeshOverlayLayer({
  models,
  onSelectRegion,
  selectedObjectId = null,
  targetVisualizationRevision = null,
  topologyRevision = null,
  tracker,
  visible = true,
}: RegionMeshOverlayLayerProps) {
  const uploadManager = useMemo(
    () =>
      createViewport3DGpuUploadManager({
        policy: {
          targetFrameBudgetMs: REGION_MESH_OVERLAY_UPLOAD_FRAME_BUDGET_MS,
        },
      }),
    [],
  );
  useEffect(() => () => uploadManager.dispose(), [uploadManager]);

  if (!visible || models.length === 0) return null;

  return (
    <group name="region-mesh-overlays">
      {models.map((model) => (
        <RegionMeshOverlayShape
          key={regionMeshOverlayIdentity(model)}
          model={model}
          onSelectRegion={onSelectRegion}
          selectedObjectId={selectedObjectId}
          targetVisualizationRevision={targetVisualizationRevision}
          topologyRevision={topologyRevision}
          tracker={tracker}
          uploadManager={uploadManager}
        />
      ))}
    </group>
  );
}

function RegionMeshOverlayShape({
  model,
  onSelectRegion,
  selectedObjectId = null,
  targetVisualizationRevision,
  topologyRevision,
  tracker,
  uploadManager,
}: {
  model: RegionMeshOverlayModel;
  onSelectRegion?: (selection: RegionOverlaySelection) => void;
  selectedObjectId?: string | null;
  targetVisualizationRevision?: string | number | null;
  topologyRevision?: string | number | null;
  tracker: Viewport3DResourceTracker;
  uploadManager: Viewport3DGpuUploadManager;
}) {
  const invalidate = useBatchedInvalidate();
  const { trim, dynamicCameraPeel: peel } = useViewport3DTrimAndPeelState();
  const targetTrim = useMemo(
    () =>
      isTargetAffectedByViewport3DTrim({
        objectId: model.objectId,
        peel,
        selectedObjectId,
        trim,
      }),
    [model.objectId, peel, selectedObjectId, trim],
  );
  const attachLineMaterial = useCallback(
    (material: Material | null) => {
      if (!material) return;
      applyViewport3DTrimShaderPatch(material, {
        peelApply: targetTrim.peelActive,
        trimApply: targetTrim.trimActive,
      });
    },
    [targetTrim.peelActive, targetTrim.trimActive],
  );
  const edgeGeometry = useRegionMeshOverlayGeometryUpload({
    dirtyReason: "region-mesh-overlay",
    enabled: Boolean(
      (model.surfaceEdgeIndices?.length || model.edgeIndices?.length) &&
        model.style.wireframeVisible,
    ),
    indices: model.surfaceEdgeIndices ?? model.edgeIndices,
    invalidate,
    kind: "edge",
    model,
    targetVisualizationRevision,
    topologyRevision,
    tracker,
    uploadManager,
  });

  if (!edgeGeometry) return null;

  const handlePointerDown = (event: ThreeEvent<PointerEvent>) => {
    event.stopPropagation();
    onSelectRegion?.({ objectId: model.objectId, regionId: model.regionId });
  };
  const selectRegionFromClick = (event: ThreeEvent<MouseEvent>) => {
    event.stopPropagation();
    onSelectRegion?.({ objectId: model.objectId, regionId: model.regionId });
  };
  const wireframeColor = resolveCssColorToken(
    model.style.wireframeColor ?? model.color,
  );

  return (
    <group
      name={`region-mesh-overlay:${encodeURIComponent(model.objectId)}:${encodeURIComponent(model.regionId)}`}
      onClick={selectRegionFromClick}
      onPointerDown={handlePointerDown}
    >
      {edgeGeometry ? (
        <lineSegments
          geometry={edgeGeometry}
          renderOrder={RENDER_POLICIES.featureEdges.renderOrder + 1}
        >
          <lineBasicMaterial
            color={wireframeColor}
            opacity={model.style.wireframeOpacity}
            ref={attachLineMaterial}
            {...materialPolicyProps("featureEdges")}
          />
        </lineSegments>
      ) : null}
    </group>
  );
}

function useRegionMeshOverlayGeometryUpload({
  dirtyReason,
  enabled,
  indices,
  invalidate,
  kind,
  model,
  targetVisualizationRevision,
  topologyRevision,
  tracker,
  uploadManager,
}: {
  dirtyReason: Viewport3DDirtyReason;
  enabled: boolean;
  indices: Uint32Array | null | undefined;
  invalidate: () => void;
  kind: "edge" | "surface";
  model: RegionMeshOverlayModel;
  targetVisualizationRevision?: string | number | null;
  topologyRevision?: string | number | null;
  tracker: Viewport3DResourceTracker;
  uploadManager: Viewport3DGpuUploadManager;
}): BufferGeometry | null {
  const store = useMemo(() => createRegionMeshOverlayGeometryStore(), []);
  const releasedGeometriesRef = useRef(new WeakSet<BufferGeometry>());
  const snapshot = useSyncExternalStore(
    store.subscribe,
    store.getSnapshot,
    store.getSnapshot,
  );
  const releaseGeometry = useCallback(
    (geometry: BufferGeometry | null): void => {
      if (!geometry || releasedGeometriesRef.current.has(geometry)) return;
      releasedGeometriesRef.current.add(geometry);
      tracker.release("geometry", geometry);
    },
    [tracker],
  );
  const clearCurrentGeometry = useCallback((): void => {
    const current = store.getSnapshot().geometry;
    if (!current) return;
    store.publish(null);
    releaseGeometry(current);
  }, [releaseGeometry, store]);
  const uploadKey = createRegionMeshOverlayGeometryUploadKey({
    indexBytes: indices?.byteLength ?? 0,
    kind,
    objectId: model.objectId,
    positionsBytes: model.positions.byteLength,
    regionId: model.regionId,
    targetVisualizationRevision,
    topologyRevision,
  });

  useEffect(
    () => () => {
      clearCurrentGeometry();
    },
    [clearCurrentGeometry],
  );

  useEffect(() => {
    if (!enabled || !indices?.length) {
      clearCurrentGeometry();
      return;
    }

    const abortController = new AbortController();
    let uploadedGeometry: BufferGeometry | null = null;
    let previousGeometry: BufferGeometry | null = null;
    const estimatedBytes = model.positions.byteLength + indices.byteLength;
    const chunks: Viewport3DGpuUploadChunk[] = [
      {
        estimatedBytes,
        itemCount: indices.length,
        upload: () => {
          uploadedGeometry = tracker.track(
            "geometry",
            createRegionMeshOverlayGeometry(model.positions, indices),
          );
        },
        rollback: () => {
          const visibleGeometry = store.getSnapshot().geometry;
          if (visibleGeometry !== uploadedGeometry) {
            releaseGeometry(uploadedGeometry);
            return;
          }
          try {
            store.publish(previousGeometry);
          } finally {
            releaseGeometry(uploadedGeometry);
          }
        },
      },
    ];

    uploadManager.enqueue({
      chunks,
      estimatedBytes,
      key: uploadKey,
      lane: "region-overlay",
      onVisible: () => {
        if (!uploadedGeometry) return;
        previousGeometry = store.getSnapshot().geometry;
        store.publish(uploadedGeometry);
        tracker.recordDirtyFrame(dirtyReason);
        invalidate();
        if (previousGeometry !== uploadedGeometry) {
          releaseGeometry(previousGeometry);
        }
      },
      signal: abortController.signal,
      targetRevision: uploadKey,
    });

    return () => {
      abortController.abort();
      if (store.getSnapshot().geometry !== uploadedGeometry) {
        releaseGeometry(uploadedGeometry);
      }
    };
  }, [
    clearCurrentGeometry,
    dirtyReason,
    enabled,
    indices,
    invalidate,
    model.positions,
    store,
    targetVisualizationRevision,
    topologyRevision,
    releaseGeometry,
    tracker,
    uploadKey,
    uploadManager,
  ]);

  return snapshot.geometry;
}

function createRegionMeshOverlayGeometryStore():
  RegionMeshOverlayGeometryStore {
  const listeners = new Set<() => void>();
  let snapshot = EMPTY_REGION_MESH_OVERLAY_GEOMETRY_SNAPSHOT;

  function publish(geometry: BufferGeometry | null): void {
    if (snapshot.geometry === geometry) return;
    snapshot = {
      geometry,
      version: snapshot.version + 1,
    };
    for (const listener of listeners) {
      listener();
    }
  }

  return {
    getSnapshot: () => snapshot,
    publish,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

function createRegionMeshOverlayGeometry(
  positions: Float32Array,
  indices: Uint32Array,
): BufferGeometry {
  const geometry = new BufferGeometry();
  geometry.setAttribute("position", new BufferAttribute(positions, 3));
  geometry.setIndex(new BufferAttribute(indices, 1));
  return geometry;
}

function createRegionMeshOverlayGeometryUploadKey({
  indexBytes,
  kind,
  objectId,
  positionsBytes,
  regionId,
  targetVisualizationRevision,
  topologyRevision,
}: {
  indexBytes: number;
  kind: "edge" | "surface";
  objectId: string;
  positionsBytes: number;
  regionId: string;
  targetVisualizationRevision?: string | number | null;
  topologyRevision?: string | number | null;
}): string {
  return [
    "region-overlay-geometry",
    `object=${encodeURIComponent(objectId)}`,
    `region=${regionId}`,
    `kind=${kind}`,
    `topology=${topologyRevision ?? "none"}`,
    `targets=${targetVisualizationRevision ?? "none"}`,
    `positions=${positionsBytes}`,
    `indices=${indexBytes}`,
  ].join(":");
}

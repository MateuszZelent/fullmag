"use client";

import { useFrame } from "@react-three/fiber";
import { useCallback, useContext, useEffect, useMemo, useRef, type ReactNode } from "react";
import type { BufferGeometry, LineSegments } from "three";

import { createViewport3DGpuUploadManager } from "../build-engine/gpu/viewport3dGpuUploadManager";
import { useViewport3DGeometryUpload } from "../hooks/useViewport3DGeometryUpload";
import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { sampleViewport3DWireframeEdges, updateViewport3DInteractionWireframe } from "../viewport3dInteractionWireframe";
import { buildLineIndexGeometry } from "../viewport3dSurfaceEdges";

import { Viewport3DMeshPreviewContext } from "./Viewport3DInteractionWireframe.model";

export function Viewport3DInteractionWireframe({
  children,
  geometry,
  renderOrder,
  surfaceIndices,
  tracker,
}: {
  children: ReactNode;
  geometry: BufferGeometry;
  renderOrder: number;
  surfaceIndices?: Uint32Array | null;
  tracker: Viewport3DResourceTracker;
}) {
  const preview = useContext(Viewport3DMeshPreviewContext);
  const previewEnabled = preview?.enabled === true;
  const line = useRef<LineSegments>(null);
  const invalidate = useBatchedInvalidate();
  const uploadManager = useMemo(() => createViewport3DGpuUploadManager({ policy: { targetFrameBudgetMs: 3 } }), []);
  useEffect(() => () => uploadManager.dispose(), [uploadManager]);
  const indices = useMemo(
    () => {
      if (!previewEnabled) return null;
      const full = geometry.getIndex()?.array;
      const sampled = sampleViewport3DWireframeEdges(surfaceIndices?.length ? surfaceIndices : full);
      return sampled === full ? null : sampled;
    },
    [geometry, previewEnabled, surfaceIndices],
  );
  const createGeometry = useCallback(() => {
    const positions = geometry.getAttribute("position")?.array;
    return positions instanceof Float32Array ? buildLineIndexGeometry(positions, indices) : null;
  }, [geometry, indices]);
  const interactionGeometry = useViewport3DGeometryUpload({
    createGeometry,
    dirtyReason: "mesh-part-wireframe",
    enabled: Boolean(indices?.length),
    estimatedBytes: indices?.byteLength ?? 0,
    invalidate,
    itemCount: indices?.length ?? 0,
    key: `interaction-wireframe:${geometry.uuid}`,
    lane: "topology-index",
    tracker,
    uploadManager,
  });
  useFrame(() => updateViewport3DInteractionWireframe(
    line.current, geometry, interactionGeometry, previewEnabled && preview.simplified.current,
  ));

  return <lineSegments ref={line} geometry={geometry} renderOrder={renderOrder}
    userData={{ viewportInteractionWireframe: true, fullGeometry: geometry.uuid, interactionGeometry: interactionGeometry?.uuid ?? null }}>
    {children}
  </lineSegments>;
}

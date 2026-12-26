"use client";

import { useEffect, useLayoutEffect, useMemo, type JSX } from "react";
import {
  BufferGeometry,
  Color,
  DoubleSide,
  DynamicDrawUsage,
  Float32BufferAttribute,
  Group,
  InstancedMesh,
  LineBasicMaterial,
  LineSegments,
  Matrix4,
  MeshBasicMaterial,
  Quaternion,
  RingGeometry,
  Vector3,
  type ColorRepresentation,
} from "three";

import type { TextureOverlayModel } from "@/shared/domain/analysis/textureOverlay";
import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import type { Viewport3DColors } from "../viewport3dTypes";

export type TextureTracksPaletteColors = Pick<
  Viewport3DColors,
  "accent" | "danger" | "wire"
> & {
  readonly accentStrong?: ColorRepresentation;
};

function resolveTrackPolarityColor(
  polarity: -1 | 0 | 1 | null | undefined,
  selected: boolean,
  colors: TextureTracksPaletteColors,
): Color {
  if (selected && colors.accentStrong) {
    return new Color(colors.accentStrong);
  }
  const raw: ColorRepresentation =
    polarity != null && polarity > 0
      ? colors.accent
      : polarity != null && polarity < 0
        ? (colors.danger ?? colors.accent)
        : colors.wire;
  return new Color(raw);
}

/**
 * Grow-only incremental Three.js `LineSegments` buffer pool.
 *
 * Frame ticks update existing `Float32BufferAttribute` arrays in-place (`setDrawRange`
 * + `needsUpdate = true`) without rebuilding meshes or reallocating GPU buffers unless
 * vertex count exceeds current capacity. PBC seam breaks and missing-frame gaps are
 * naturally disjoint segment pairs with zero spurious cross-seam connecting lines.
 */
export class IncrementalLineSegmentsBuffer {
  geometry: BufferGeometry;
  readonly material: LineBasicMaterial;
  readonly lineSegments: LineSegments;
  private capacityVertices: number;
  private activeVertexCount = 0;
  private reallocationCount = 0;

  constructor(initialCapacityVertices = 128, opacity = 0.92) {
    this.capacityVertices = Math.max(4, initialCapacityVertices);
    this.geometry = this.allocateGeometry(this.capacityVertices);
    this.material = new LineBasicMaterial({
      vertexColors: true,
      transparent: true,
      opacity,
      depthTest: false,
    });
    this.lineSegments = new LineSegments(this.geometry, this.material);
    this.lineSegments.frustumCulled = false;
  }

  getReallocationCount(): number {
    return this.reallocationCount;
  }

  getCapacityVertices(): number {
    return this.capacityVertices;
  }

  getActiveVertexCount(): number {
    return this.activeVertexCount;
  }

  updateSegments(
    vertexPositions: Float32Array,
    vertexColors: Float32Array,
    vertexCount: number,
    tracker?: Viewport3DResourceTracker | null,
    ownerId = "texture-tracks",
  ): void {
    const safeCount = Math.max(0, Math.floor(vertexCount / 2) * 2);
    if (safeCount > this.capacityVertices) {
      let nextCap = this.capacityVertices;
      while (nextCap < safeCount) nextCap *= 2;
      const oldGeom = this.geometry;
      const nextGeom = this.allocateGeometry(nextCap);
      if (tracker) {
        tracker.release("geometry", oldGeom, "texture-tracks-grow");
        tracker.track("geometry", nextGeom, {
          label: "Magnetic texture tracks line buffer",
          owner: ownerId,
        });
      }
      oldGeom.dispose();
      this.geometry = nextGeom;
      this.lineSegments.geometry = nextGeom;
      this.capacityVertices = nextCap;
      this.reallocationCount += 1;
    }

    const posAttr = this.geometry.getAttribute("position") as Float32BufferAttribute;
    const colAttr = this.geometry.getAttribute("color") as Float32BufferAttribute;
    const posArray = posAttr.array as Float32Array;
    const colArray = colAttr.array as Float32Array;

    if (safeCount > 0) {
      posArray.set(vertexPositions.subarray(0, safeCount * 3), 0);
      colArray.set(vertexColors.subarray(0, safeCount * 3), 0);
      posAttr.needsUpdate = true;
      colAttr.needsUpdate = true;
    }
    this.geometry.setDrawRange(0, safeCount);
    this.activeVertexCount = safeCount;
    this.lineSegments.visible = safeCount >= 2;
  }

  dispose(): void {
    this.geometry.dispose();
    this.material.dispose();
  }

  private allocateGeometry(capacityVertices: number): BufferGeometry {
    const geom = new BufferGeometry();
    const posAttr = new Float32BufferAttribute(new Float32Array(capacityVertices * 3), 3);
    const colAttr = new Float32BufferAttribute(new Float32Array(capacityVertices * 3), 3);
    posAttr.setUsage(DynamicDrawUsage);
    colAttr.setUsage(DynamicDrawUsage);
    geom.setAttribute("position", posAttr);
    geom.setAttribute("color", colAttr);
    geom.setDrawRange(0, 0);
    return geom;
  }
}

export interface TextureTracksOverlayResources {
  readonly trailLines: IncrementalLineSegmentsBuffer;
  readonly auxiliaryLines: IncrementalLineSegmentsBuffer;
  readonly markerGeometry: RingGeometry;
  readonly markerMaterial: MeshBasicMaterial;
  readonly markersGroup: Group;
  markerInstancedMesh: InstancedMesh;
  markerCapacity: number;
  update: (
    model: TextureOverlayModel,
    colors: TextureTracksPaletteColors,
    tracker?: Viewport3DResourceTracker | null,
  ) => void;
  dispose: (tracker?: Viewport3DResourceTracker | null) => void;
}

const DEFAULT_NORMAL = new Vector3(0, 0, 1);

export function createTextureTracksOverlayResources(
  initialMarkerCapacity = 32,
): TextureTracksOverlayResources {
  const trailLines = new IncrementalLineSegmentsBuffer(256, 0.92);
  const auxiliaryLines = new IncrementalLineSegmentsBuffer(256, 0.84);
  // Unit outer radius RingGeometry scaled per-instance via Matrix4 so variable core radii require 1 draw call
  const markerGeometry = new RingGeometry(0.62, 1.0, 28);
  const markerMaterial = new MeshBasicMaterial({
    color: new Color(1, 1, 1),
    transparent: true,
    opacity: 0.96,
    side: DoubleSide,
    depthTest: false,
  });

  const startCap = Math.max(4, initialMarkerCapacity);
  const initialInstanced = new InstancedMesh(markerGeometry, markerMaterial, startCap);
  initialInstanced.count = 0;
  initialInstanced.frustumCulled = false;
  const markersGroup = new Group();
  markersGroup.add(initialInstanced);

  const matrix = new Matrix4();
  const position = new Vector3();
  const scale = new Vector3();
  const quaternion = new Quaternion();
  const planeNormal = new Vector3();

  const resources: TextureTracksOverlayResources = {
    trailLines,
    auxiliaryLines,
    markerGeometry,
    markerMaterial,
    markersGroup,
    markerInstancedMesh: initialInstanced,
    markerCapacity: startCap,
    update(model, colors, tracker) {
      // 1. Pack disjoint trail segments (PBC seams & missing frames already broken in `model.trackSegments`)
      let totalTrailPairs = 0;
      for (const seg of model.trackSegments) {
        if (seg.pointsWorld.length >= 2) {
          totalTrailPairs += seg.pointsWorld.length - 1;
        }
      }
      const trailVertexCount = totalTrailPairs * 2;
      const trailPos = new Float32Array(trailVertexCount * 3);
      const trailCol = new Float32Array(trailVertexCount * 3);
      let tv = 0;
      for (const seg of model.trackSegments) {
        if (seg.pointsWorld.length < 2) continue;
        const c = resolveTrackPolarityColor(seg.polarity, seg.selected, colors);
        for (let i = 0; i < seg.pointsWorld.length - 1; i += 1) {
          const p0 = seg.pointsWorld[i]!;
          const p1 = seg.pointsWorld[i + 1]!;
          trailPos[tv * 3] = p0[0];
          trailPos[tv * 3 + 1] = p0[1];
          trailPos[tv * 3 + 2] = p0[2];
          trailCol[tv * 3] = c.r;
          trailCol[tv * 3 + 1] = c.g;
          trailCol[tv * 3 + 2] = c.b;
          tv += 1;
          trailPos[tv * 3] = p1[0];
          trailPos[tv * 3 + 1] = p1[1];
          trailPos[tv * 3 + 2] = p1[2];
          trailCol[tv * 3] = c.r;
          trailCol[tv * 3 + 1] = c.g;
          trailCol[tv * 3 + 2] = c.b;
          tv += 1;
        }
      }
      trailLines.updateSegments(trailPos, trailCol, trailVertexCount, tracker, model.overlayId);

      // 2. Pack auxiliary segments: velocity arrows + dynamic m_z=0 contours + orbit R_c(tau)
      let velocityPairs = 0;
      for (const m of model.markers) {
        if (m.velocityEndWorldM) velocityPairs += 1;
      }
      const contourPairs = model.contourSegmentsWorld.length;
      const orbitPairs = Math.max(0, model.orbitCurveUvM.length - 1);
      const auxVertexCount = (velocityPairs + contourPairs + orbitPairs) * 2;
      const auxPos = new Float32Array(auxVertexCount * 3);
      const auxCol = new Float32Array(auxVertexCount * 3);
      let av = 0;

      for (const m of model.markers) {
        if (!m.velocityEndWorldM) continue;
        const c = resolveTrackPolarityColor(m.polarity, m.selected, colors);
        auxPos[av * 3] = m.worldM[0];
        auxPos[av * 3 + 1] = m.worldM[1];
        auxPos[av * 3 + 2] = m.worldM[2];
        auxCol[av * 3] = c.r;
        auxCol[av * 3 + 1] = c.g;
        auxCol[av * 3 + 2] = c.b;
        av += 1;
        auxPos[av * 3] = m.velocityEndWorldM[0];
        auxPos[av * 3 + 1] = m.velocityEndWorldM[1];
        auxPos[av * 3 + 2] = m.velocityEndWorldM[2];
        auxCol[av * 3] = c.r;
        auxCol[av * 3 + 1] = c.g;
        auxCol[av * 3 + 2] = c.b;
        av += 1;
      }

      const contourColor = new Color(colors.wire);
      for (const [p0, p1] of model.contourSegmentsWorld) {
        auxPos[av * 3] = p0[0];
        auxPos[av * 3 + 1] = p0[1];
        auxPos[av * 3 + 2] = p0[2];
        auxCol[av * 3] = contourColor.r;
        auxCol[av * 3 + 1] = contourColor.g;
        auxCol[av * 3 + 2] = contourColor.b;
        av += 1;
        auxPos[av * 3] = p1[0];
        auxPos[av * 3 + 1] = p1[1];
        auxPos[av * 3 + 2] = p1[2];
        auxCol[av * 3] = contourColor.r;
        auxCol[av * 3 + 1] = contourColor.g;
        auxCol[av * 3 + 2] = contourColor.b;
        av += 1;
      }

      if (orbitPairs > 0) {
        const orbitColor = new Color(colors.accentStrong ?? colors.accent);
        const { originM, uAxis, vAxis, normal, sliceOffsetM, worldCoordScale } = model.support;
        const toW = (uv: readonly [number, number]): readonly [number, number, number] => [
          (originM[0] + uv[0] * uAxis[0] + uv[1] * vAxis[0] + sliceOffsetM * normal[0]) * worldCoordScale,
          (originM[1] + uv[0] * uAxis[1] + uv[1] * vAxis[1] + sliceOffsetM * normal[1]) * worldCoordScale,
          (originM[2] + uv[0] * uAxis[2] + uv[1] * vAxis[2] + sliceOffsetM * normal[2]) * worldCoordScale,
        ];
        for (let i = 0; i < orbitPairs; i += 1) {
          const p0 = toW(model.orbitCurveUvM[i]!);
          const p1 = toW(model.orbitCurveUvM[i + 1]!);
          auxPos[av * 3] = p0[0];
          auxPos[av * 3 + 1] = p0[1];
          auxPos[av * 3 + 2] = p0[2];
          auxCol[av * 3] = orbitColor.r;
          auxCol[av * 3 + 1] = orbitColor.g;
          auxCol[av * 3 + 2] = orbitColor.b;
          av += 1;
          auxPos[av * 3] = p1[0];
          auxPos[av * 3 + 1] = p1[1];
          auxPos[av * 3 + 2] = p1[2];
          auxCol[av * 3] = orbitColor.r;
          auxCol[av * 3 + 1] = orbitColor.g;
          auxCol[av * 3 + 2] = orbitColor.b;
          av += 1;
        }
      }
      auxiliaryLines.updateSegments(auxPos, auxCol, auxVertexCount, tracker, model.overlayId);

      // 3. Instanced core markers oriented on `model.support.normal`
      const markerCount = model.markers.length;
      if (markerCount > resources.markerCapacity) {
        let nextCap = resources.markerCapacity;
        while (nextCap < markerCount) nextCap *= 2;
        const prevMesh = resources.markerInstancedMesh;
        markersGroup.remove(prevMesh);
        prevMesh.dispose();
        const nextMesh = new InstancedMesh(markerGeometry, markerMaterial, nextCap);
        nextMesh.frustumCulled = false;
        markersGroup.add(nextMesh);
        resources.markerInstancedMesh = nextMesh;
        resources.markerCapacity = nextCap;
      }

      planeNormal.set(
        model.support.normal[0],
        model.support.normal[1],
        model.support.normal[2],
      ).normalize();
      quaternion.setFromUnitVectors(DEFAULT_NORMAL, planeNormal);

      const instanced = resources.markerInstancedMesh;
      const hadInstanceColor = instanced.instanceColor != null;
      const coordScale = model.support.worldCoordScale;

      for (let i = 0; i < markerCount; i += 1) {
        const marker = model.markers[i]!;
        const rWorld = Math.max(
          1e-10 * coordScale,
          marker.radiusM * coordScale * (marker.selected ? 1.3 : 1.05),
        );
        position.set(marker.worldM[0], marker.worldM[1], marker.worldM[2]);
        scale.set(rWorld, rWorld, 1);
        matrix.compose(position, quaternion, scale);
        instanced.setMatrixAt(i, matrix);
        instanced.setColorAt(
          i,
          resolveTrackPolarityColor(marker.polarity, marker.selected, colors),
        );
      }

      instanced.count = markerCount;
      instanced.visible = markerCount > 0;
      instanced.instanceMatrix.needsUpdate = true;
      if (instanced.instanceColor) {
        instanced.instanceColor.needsUpdate = true;
        if (!hadInstanceColor) {
          markerMaterial.needsUpdate = true;
        }
      }
    },
    dispose(tracker) {
      if (tracker) {
        tracker.release("geometry", trailLines.geometry, "texture-tracks-cleanup");
        tracker.release("material", trailLines.material, "texture-tracks-cleanup");
        tracker.release("geometry", auxiliaryLines.geometry, "texture-tracks-cleanup");
        tracker.release("material", auxiliaryLines.material, "texture-tracks-cleanup");
        tracker.release("geometry", markerGeometry, "texture-tracks-cleanup");
        tracker.release("material", markerMaterial, "texture-tracks-cleanup");
      }
      markersGroup.remove(resources.markerInstancedMesh);
      resources.markerInstancedMesh.dispose();
      trailLines.dispose();
      auxiliaryLines.dispose();
      markerGeometry.dispose();
      markerMaterial.dispose();
    },
  };

  return resources;
}

export function TextureTracksLayer({
  colors,
  model,
  tracker,
  onSelectTrack,
}: {
  readonly colors: TextureTracksPaletteColors;
  readonly model: TextureOverlayModel;
  readonly tracker?: Viewport3DResourceTracker | null;
  readonly onSelectTrack?: (trackId: string, additive: boolean) => void;
}): JSX.Element {
  const resources = useMemo(() => createTextureTracksOverlayResources(32), []);

  useEffect(() => {
    if (tracker) {
      tracker.track("geometry", resources.trailLines.geometry, {
        label: "Magnetic texture tracks line buffer",
        owner: "texture-tracks",
      });
      tracker.track("material", resources.trailLines.material, {
        label: "Magnetic texture tracks line material",
        owner: "texture-tracks",
      });
      tracker.track("geometry", resources.auxiliaryLines.geometry, {
        label: "Magnetic texture auxiliary overlay buffer",
        owner: "texture-tracks",
      });
      tracker.track("material", resources.auxiliaryLines.material, {
        label: "Magnetic texture auxiliary overlay material",
        owner: "texture-tracks",
      });
      tracker.track("geometry", resources.markerGeometry, {
        label: "Magnetic texture instanced marker geometry",
        owner: "texture-tracks",
      });
      tracker.track("material", resources.markerMaterial, {
        label: "Magnetic texture instanced marker material",
        owner: "texture-tracks",
      });
    }
    return () => {
      resources.dispose(tracker);
    };
  }, [resources, tracker]);

  useLayoutEffect(() => {
    resources.update(model, colors, tracker);
  }, [colors, model, resources, tracker]);

  return (
    <group
      userData={{
        overlayKind: "magnetic-texture-tracks",
        overlayId: model.overlayId,
        markerCount: model.markers.length,
        segmentCount: model.trackSegments.length,
        hasPbcBreaks: model.hasPbcBreaks,
      }}
    >
      <primitive object={resources.trailLines.lineSegments} renderOrder={127} />
      <primitive object={resources.auxiliaryLines.lineSegments} renderOrder={128} />
      <primitive
        object={resources.markersGroup}
        onClick={(event: {
          instanceId?: number;
          stopPropagation?: () => void;
          nativeEvent?: MouseEvent;
        }) => {
          if (!onSelectTrack || typeof event.instanceId !== "number") return;
          const marker = model.markers[event.instanceId];
          if (!marker) return;
          event.stopPropagation?.();
          const additive = Boolean(event.nativeEvent?.shiftKey || event.nativeEvent?.ctrlKey || event.nativeEvent?.metaKey);
          onSelectTrack(marker.trackId, additive);
        }}
        renderOrder={129}
      />
    </group>
  );
}

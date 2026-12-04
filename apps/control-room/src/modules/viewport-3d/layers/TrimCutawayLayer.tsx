"use client";

import { type ThreeEvent, useFrame, useThree } from "@react-three/fiber";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useSyncExternalStore } from "react";
import {
  BufferAttribute,
  BufferGeometry,
  DoubleSide,
  LineBasicMaterial,
  MeshBasicMaterial,
  MeshStandardMaterial,
  Plane,
  Raycaster,
  Vector2,
  Vector3,
} from "three";

import type { DecodedTopology } from "@/kernel/api/codecs";
import type { VisualizationTargetSettings } from "@/kernel/visualization/ObjectVisualizationController";
import {
  createPrimitiveSurfaceColorAssignments,
  isFerromagneticPrimitiveRole,
} from "@/kernel/visualization/primitiveSurfaceColor";
import {
  getTextureDraftBridgeSnapshot,
  subscribeTextureDraftBridge,
  type TextureInspectorDraftBinding,
} from "@/shared/domain/magnetization-texture/textureDraftBridge";

import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import type { Viewport3DMeshPart } from "../viewport3dDomainAdapter";
import type { ScalarColorBuffer } from "../viewport3dFieldMapping";
import type {
  Viewport3DPrimitiveObject,
  Viewport3DPrimitiveRenderModel,
} from "../viewport3dPrimitiveModel";
import type {
  Viewport3DBounds,
  Viewport3DFieldRenderModel,
  Viewport3DTopologyPartRenderModel,
  Viewport3DTopologyRenderModel,
} from "../viewport3dRenderModel";
import {
  createScalarSurfaceShaderMaterial,
  updateScalarSurfaceShaderMaterial,
  VIEWPORT_3D_COMPLEX_IMAG_VALUE_ATTRIBUTE,
  VIEWPORT_3D_COMPLEX_REAL_VALUE_ATTRIBUTE,
  VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE,
  VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE,
} from "../viewport3dScalarSurfaceShader";
import { useViewport3DCommandState, viewport3dStore } from "../viewport3dStore";
import {
  isTargetAffectedByViewport3DTrim,
  resolveViewport3DTrimBounds,
  resolveViewport3DTrimBoxWorld,
  resolveViewport3DTrimCornerWorld,
  resolveViewport3DTrimPlane,
  type Viewport3DDynamicCameraPeelState,
  type Viewport3DTrimState,
} from "../viewport3dTrimModel";
import {
  applyViewport3DTrimShaderPatch,
  sharedViewport3DTrimUniforms,
  syncViewport3DMaterialTrimGate,
  syncViewport3DSharedTrimUniforms,
} from "../viewport3dTrimShader";
import type { Viewport3DColors } from "../viewport3dTypes";
import type { Viewport3DTextureTransformModel } from "../TextureTransformGizmo";
import { resolveMeshPartScalarColors } from "./MeshPartLayer.model";
import { primitiveObjectSurfaceColor } from "./PrimitiveObjectLayerModel";
import {
  resolveMeshPartPresentationColor,
  surfaceScalarColorModeFromSettings,
} from "./viewport3DLayerSettings";
import type { Viewport3DMaterialProfile } from "./viewport3DMaterialProfile";
import { RENDER_POLICIES } from "./viewport3DRenderPolicy";
import {
  buildPrimitiveCutCapData,
  sliceFemVolumeByTrim,
} from "./viewport3dVolumeCutCap";

export interface TrimCutawayLayerProps {
  readonly bounds: Viewport3DBounds | null;
  readonly colors: Viewport3DColors;
  readonly fieldModel: Viewport3DFieldRenderModel | null;
  readonly getObjectSettings: (
    object: Viewport3DPrimitiveObject,
  ) => VisualizationTargetSettings;
  readonly getPartSettings: (part: Viewport3DMeshPart) => VisualizationTargetSettings;
  readonly materialProfile: Viewport3DMaterialProfile;
  readonly onGestureActiveChange?: (active: boolean) => void;
  readonly primitiveModel: Viewport3DPrimitiveRenderModel | null;
  readonly realizedObjectIds?: ReadonlySet<string>;
  readonly savedViewportActive?: boolean;
  readonly selectedObjectId: string | null;
  readonly textureTransformModel: Viewport3DTextureTransformModel;
  readonly topology?: DecodedTopology | null;
  readonly topologyModel: Viewport3DTopologyRenderModel<Viewport3DMeshPart> | null;
  readonly tracker: Viewport3DResourceTracker;
}

function resolveSelectedObjectBounds(
  selectedObjectId: string | null,
  primitiveModel: Viewport3DPrimitiveRenderModel | null,
): Viewport3DBounds | null {
  if (!selectedObjectId || !primitiveModel?.objects.length) return null;
  const match = primitiveModel.objects.find(
    (obj) => obj.objectId === selectedObjectId,
  );
  return match?.bounds ?? null;
}

function resolveLiveBindingForObject(
  binding: TextureInspectorDraftBinding | null,
  objectId: string,
): TextureInspectorDraftBinding | null {
  if (!binding) return null;
  if (binding.target.kind === "object" && binding.target.objectId === objectId) {
    return binding;
  }
  return null;
}

const PrimitiveTrimCutCap = memo(function PrimitiveTrimCutCap({
  colors,
  liveBinding,
  materialProfile,
  object,
  peel,
  peelApplies,
  primitiveColorAssignments,
  settings,
  textureTransformModel,
  tracker,
  trim,
  trimBounds,
}: {
  readonly colors: Viewport3DColors;
  readonly liveBinding: TextureInspectorDraftBinding | null;
  readonly materialProfile: Viewport3DMaterialProfile;
  readonly object: Viewport3DPrimitiveObject;
  readonly peel: Viewport3DDynamicCameraPeelState;
  readonly peelApplies: boolean;
  readonly primitiveColorAssignments: ReadonlyMap<string, number>;
  readonly settings: VisualizationTargetSettings;
  readonly textureTransformModel: Viewport3DTextureTransformModel;
  readonly tracker: Viewport3DResourceTracker;
  readonly trim: Viewport3DTrimState;
  readonly trimBounds: Viewport3DBounds;
}) {
  const invalidate = useBatchedInvalidate();
  const capData = useMemo(
    () => buildPrimitiveCutCapData(object, trim, trimBounds),
    [object, trim, trimBounds],
  );

  const hasAuthoredTexture = Boolean(
    liveBinding ||
      (settings.surfaceColorSource !== "solid" &&
        textureTransformModel.hasAuthoredMagnetization(object.objectId)),
  );

  const sampledColors = useMemo(() => {
    if (!capData || !hasAuthoredTexture) return null;
    try {
      return textureTransformModel.sampleSurfaceColors({
        liveBinding,
        objectId: object.objectId,
        positionsWorld: capData.positionsWorld,
      });
    } catch {
      return null;
    }
  }, [capData, hasAuthoredTexture, liveBinding, object.objectId, textureTransformModel]);

  const geometry = useMemo(() => {
    if (!capData) return null;
    const geom = new BufferGeometry();
    geom.setAttribute("position", new BufferAttribute(capData.positionsWorld, 3));
    geom.setAttribute("normal", new BufferAttribute(capData.normalsWorld, 3));
    if (sampledColors && sampledColors.length === capData.positionsWorld.length) {
      geom.setAttribute("color", new BufferAttribute(sampledColors, 3));
    }
    geom.setIndex(new BufferAttribute(capData.indices, 1));
    return tracker.track("geometry", geom);
  }, [capData, sampledColors, tracker]);

  useEffect(() => {
    if (!geometry) return undefined;
    invalidate();
    return () => {
      tracker.release("geometry", geometry);
    };
  }, [geometry, invalidate, tracker]);

  const useVertexColors = Boolean(
    sampledColors && capData && sampledColors.length === capData.positionsWorld.length,
  );
  const usePbr = materialProfile.uniformGeometry.pbr &&
    (!useVertexColors || Boolean(materialProfile.magneticSurface.presentation));
  const opacity = Math.min(1, Math.max(0, settings.surfaceOpacityPercent / 100));
  const transparent = opacity < 1 || (peelApplies && peel.enabled && peel.style === "alpha");
  const fallbackColor = primitiveObjectSurfaceColor(
    object,
    settings,
    colors,
    primitiveColorAssignments,
  );

  const material = useMemo(() => {
    const common = {
      depthTest: true,
      depthWrite: !transparent,
      opacity,
      polygonOffset: true,
      polygonOffsetFactor: 1,
      polygonOffsetUnits: 1,
      side: DoubleSide,
      toneMapped: usePbr ? materialProfile.uniformGeometry.toneMapped : false,
      transparent,
      vertexColors: useVertexColors,
    };
    const next = usePbr
      ? new MeshStandardMaterial({
          ...common,
          ...(useVertexColors ? {} : { color: fallbackColor }),
          metalness: materialProfile.uniformGeometry.metalness,
          roughness: materialProfile.uniformGeometry.roughness,
        })
      : new MeshBasicMaterial({
          ...common,
          ...(useVertexColors ? {} : { color: fallbackColor }),
        });
    applyViewport3DTrimShaderPatch(next, {
      isCutCap: true,
      peelApply: peelApplies,
      trimApply: false,
    });
    return tracker.track("material", next);
  }, [
    fallbackColor,
    materialProfile.uniformGeometry.metalness,
    materialProfile.uniformGeometry.roughness,
    materialProfile.uniformGeometry.toneMapped,
    opacity,
    peelApplies,
    tracker,
    transparent,
    usePbr,
    useVertexColors,
  ]);

  useLayoutEffect(() => {
    syncViewport3DMaterialTrimGate(material, {
      isCutCap: true,
      peelApply: peelApplies,
      trimApply: false,
    });
    invalidate();
  }, [invalidate, material, peelApplies]);

  useEffect(
    () => () => tracker.release("material", material),
    [material, tracker],
  );

  if (!geometry) return null;

  return (
    <mesh
      geometry={geometry}
      material={material}
      renderOrder={
        transparent
          ? RENDER_POLICIES.contextSurfaceFront.renderOrder
          : RENDER_POLICIES.solidSurface.renderOrder
      }
      userData={{
        layer: "trim-cut-cap-primitive",
        objectId: object.objectId,
      }}
    />
  );
});

const FemPartTrimCutCap = memo(function FemPartTrimCutCap({
  colors,
  fieldModel,
  materialProfile,
  partModel,
  peel,
  peelApplies,
  primitiveObjects,
  settings,
  topology,
  topologyPositions,
  tracker,
  trim,
  trimBounds,
}: {
  readonly colors: Viewport3DColors;
  readonly fieldModel: Viewport3DFieldRenderModel | null;
  readonly materialProfile: Viewport3DMaterialProfile;
  readonly partModel: Viewport3DTopologyPartRenderModel<Viewport3DMeshPart>;
  readonly peel: Viewport3DDynamicCameraPeelState;
  readonly peelApplies: boolean;
  readonly primitiveObjects: readonly Viewport3DPrimitiveObject[];
  readonly settings: VisualizationTargetSettings;
  readonly topology: DecodedTopology;
  readonly topologyPositions: Float32Array;
  readonly tracker: Viewport3DResourceTracker;
  readonly trim: Viewport3DTrimState;
  readonly trimBounds: Viewport3DBounds;
}) {
  const invalidate = useBatchedInvalidate();
  const scalarColorMode = surfaceScalarColorModeFromSettings(settings);
  const scalarBuffer = useMemo(
    () =>
      resolveMeshPartScalarColors({
        fieldModel,
        partId: partModel.part.id,
        scalarColorMode,
        settings,
      }),
    [fieldModel, partModel.part.id, scalarColorMode, settings],
  );

  const elementRange = useMemo(() => {
    const start = partModel.part.element_start;
    const count = partModel.part.element_count;
    if (
      typeof start === "number" &&
      typeof count === "number" &&
      count > 0
    ) {
      return { count, start };
    }
    return null;
  }, [partModel.part.element_count, partModel.part.element_start]);

  const sliced = useMemo(() => {
    const useScalar = Boolean(
      scalarBuffer?.scalarValues &&
        scalarBuffer.scalarValues.length === topology.nodeCount,
    );
    const useVector = Boolean(
      scalarBuffer?.vectorValues &&
        scalarBuffer.vectorValues.length === topology.nodeCount * 3,
    );
    const useComplex = Boolean(
      scalarBuffer?.complexRealValues &&
        scalarBuffer?.complexImagValues &&
        scalarBuffer.complexRealValues.length === topology.nodeCount * 3 &&
        scalarBuffer.complexImagValues.length === topology.nodeCount * 3,
    );
    return sliceFemVolumeByTrim({
      bounds: trimBounds,
      complexImagValues: useComplex ? scalarBuffer!.complexImagValues : null,
      complexRealValues: useComplex ? scalarBuffer!.complexRealValues : null,
      elementRange,
      positions: topologyPositions,
      scalarValues: useScalar ? scalarBuffer!.scalarValues : null,
      topology,
      trim,
      vectorValues: useVector ? scalarBuffer!.vectorValues : null,
    });
  }, [elementRange, scalarBuffer, topology, topologyPositions, trim, trimBounds]);

  const geometry = useMemo(() => {
    if (!sliced) return null;
    const geom = new BufferGeometry();
    geom.setAttribute("position", new BufferAttribute(sliced.positions, 3));
    geom.setAttribute("normal", new BufferAttribute(sliced.normals, 3));
    if (sliced.scalarValues) {
      geom.setAttribute(
        VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE,
        new BufferAttribute(sliced.scalarValues, 1),
      );
    }
    if (sliced.vectorValues) {
      geom.setAttribute(
        VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE,
        new BufferAttribute(sliced.vectorValues, 3),
      );
    }
    if (sliced.complexRealValues && sliced.complexImagValues) {
      geom.setAttribute(
        VIEWPORT_3D_COMPLEX_REAL_VALUE_ATTRIBUTE,
        new BufferAttribute(sliced.complexRealValues, 3),
      );
      geom.setAttribute(
        VIEWPORT_3D_COMPLEX_IMAG_VALUE_ATTRIBUTE,
        new BufferAttribute(sliced.complexImagValues, 3),
      );
    }
    return tracker.track("geometry", geom);
  }, [sliced, tracker]);

  useEffect(() => {
    if (!geometry) return undefined;
    invalidate();
    return () => {
      tracker.release("geometry", geometry);
    };
  }, [geometry, invalidate, tracker]);

  const opacity = Math.min(1, Math.max(0, settings.surfaceOpacityPercent / 100));
  const transparent = opacity < 1 || (peelApplies && peel.enabled && peel.style === "alpha");
  const hasFieldCap = Boolean(
    sliced &&
      scalarBuffer &&
      (sliced.scalarValues ||
        sliced.vectorValues ||
        (sliced.complexRealValues && sliced.complexImagValues)),
  );
  const capBuffer = useMemo<ScalarColorBuffer | null>(() => {
    if (!hasFieldCap || !scalarBuffer || !sliced) return null;
    return {
      ...scalarBuffer,
      colors: new Float32Array(0),
      ...(sliced.scalarValues ? { scalarValues: sliced.scalarValues } : {}),
      ...(sliced.vectorValues ? { vectorValues: sliced.vectorValues } : {}),
      ...(sliced.complexRealValues && sliced.complexImagValues
        ? {
            complexImagValues: sliced.complexImagValues,
            complexRealValues: sliced.complexRealValues,
          }
        : {}),
    };
  }, [hasFieldCap, scalarBuffer, sliced]);

  const fallbackColor = resolveMeshPartPresentationColor(
    partModel.part.object_id,
    primitiveObjects,
    colors,
  );

  const material = useMemo(() => {
    if (capBuffer) {
      const mat = createScalarSurfaceShaderMaterial(capBuffer, {
        depthTest: true,
        depthWrite: !transparent,
        opacity,
        polygonOffset: true,
        polygonOffsetFactor: 1,
        polygonOffsetUnits: 1,
        presentation: materialProfile.magneticSurface.presentation,
        shadeStrength: materialProfile.magneticSurface.shadeStrength,
        side: DoubleSide,
        toneMapped: materialProfile.magneticSurface.toneMapped,
        transparent,
      });
      syncViewport3DMaterialTrimGate(mat, {
        isCutCap: true,
        peelApply: peelApplies,
        trimApply: false,
      });
      return tracker.track("material", mat);
    }
    const next = materialProfile.uniformGeometry.pbr
      ? new MeshStandardMaterial({
          color: fallbackColor,
          depthTest: true,
          depthWrite: !transparent,
          metalness: materialProfile.uniformGeometry.metalness,
          opacity,
          polygonOffset: true,
          polygonOffsetFactor: 1,
          polygonOffsetUnits: 1,
          roughness: materialProfile.uniformGeometry.roughness,
          side: DoubleSide,
          toneMapped: materialProfile.uniformGeometry.toneMapped,
          transparent,
        })
      : new MeshBasicMaterial({
          color: fallbackColor,
          depthTest: true,
          depthWrite: !transparent,
          opacity,
          polygonOffset: true,
          polygonOffsetFactor: 1,
          polygonOffsetUnits: 1,
          side: DoubleSide,
          toneMapped: false,
          transparent,
        });
    applyViewport3DTrimShaderPatch(next, {
      isCutCap: true,
      peelApply: peelApplies,
      trimApply: false,
    });
    return tracker.track("material", next);
  }, [
    capBuffer,
    fallbackColor,
    materialProfile.magneticSurface.presentation,
    materialProfile.magneticSurface.shadeStrength,
    materialProfile.magneticSurface.toneMapped,
    materialProfile.uniformGeometry.metalness,
    materialProfile.uniformGeometry.pbr,
    materialProfile.uniformGeometry.roughness,
    materialProfile.uniformGeometry.toneMapped,
    opacity,
    peelApplies,
    tracker,
    transparent,
  ]);

  useLayoutEffect(() => {
    if (capBuffer && "uniforms" in material) {
      updateScalarSurfaceShaderMaterial(
        material,
        capBuffer,
        opacity,
        materialProfile.magneticSurface.shadeStrength,
        materialProfile.magneticSurface.presentation,
      );
    }
    syncViewport3DMaterialTrimGate(material, {
      isCutCap: true,
      peelApply: peelApplies,
      trimApply: false,
    });
    invalidate();
  }, [
    capBuffer,
    invalidate,
    material,
    materialProfile.magneticSurface.presentation,
    materialProfile.magneticSurface.shadeStrength,
    opacity,
    peelApplies,
  ]);

  useEffect(
    () => () => tracker.release("material", material),
    [material, tracker],
  );

  if (!geometry) return null;

  return (
    <mesh
      geometry={geometry}
      material={material}
      renderOrder={
        transparent
          ? RENDER_POLICIES.contextSurfaceFront.renderOrder
          : RENDER_POLICIES.solidSurface.renderOrder
      }
      userData={{
        layer: "trim-cut-cap-fem",
        partId: partModel.part.id,
      }}
    />
  );
});

const TrimGuideOverlay = memo(function TrimGuideOverlay({
  bounds,
  colors,
  onGestureActiveChange,
  tracker,
  trim,
}: {
  readonly bounds: Viewport3DBounds;
  readonly colors: Viewport3DColors;
  readonly onGestureActiveChange?: (active: boolean) => void;
  readonly tracker: Viewport3DResourceTracker;
  readonly trim: Viewport3DTrimState;
}) {
  const { camera, gl } = useThree();
  const invalidate = useBatchedInvalidate();
  const draggingRef = useRef(false);
  const dragCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
    };
  }, []);

  const lineGeometry = useMemo(() => {
    const segments: number[] = [];
    if (trim.mode === "plane") {
      const plane = resolveViewport3DTrimPlane(trim, bounds);
      const hu = plane.spanU * 0.56;
      const hv = plane.spanV * 0.56;
      const corner = (su: number, sv: number): [number, number, number] => [
        plane.point[0] + plane.basisU[0] * su * hu + plane.basisV[0] * sv * hv,
        plane.point[1] + plane.basisU[1] * su * hu + plane.basisV[1] * sv * hv,
        plane.point[2] + plane.basisU[2] * su * hu + plane.basisV[2] * sv * hv,
      ];
      const c0 = corner(-1, -1);
      const c1 = corner(1, -1);
      const c2 = corner(1, 1);
      const c3 = corner(-1, 1);
      segments.push(...c0, ...c1, ...c1, ...c2, ...c2, ...c3, ...c3, ...c0);
    } else if (trim.mode === "box") {
      const { min, max } = resolveViewport3DTrimBoxWorld(trim, bounds);
      const corners: [number, number, number][] = [
        [min[0], min[1], min[2]],
        [max[0], min[1], min[2]],
        [max[0], max[1], min[2]],
        [min[0], max[1], min[2]],
        [min[0], min[1], max[2]],
        [max[0], min[1], max[2]],
        [max[0], max[1], max[2]],
        [min[0], max[1], max[2]],
      ];
      const pairs: readonly [number, number][] = [
        [0, 1], [1, 2], [2, 3], [3, 0],
        [4, 5], [5, 6], [6, 7], [7, 4],
        [0, 4], [1, 5], [2, 6], [3, 7],
      ];
      for (const [a, b] of pairs) {
        segments.push(...corners[a]!, ...corners[b]!);
      }
    } else if (trim.mode === "corner") {
      const corner = resolveViewport3DTrimCornerWorld(trim, bounds);
      const [ox, oy, oz] = corner.origin;
      const [sx, sy, sz] = corner.sign;
      const [bx, by, bz] = bounds.size;
      const lenX = Math.max(bx, bounds.radius) * 0.55 * sx;
      const lenY = Math.max(by, bounds.radius) * 0.55 * sy;
      const lenZ = Math.max(bz, bounds.radius) * 0.55 * sz;
      segments.push(
        ox, oy, oz, ox + lenX, oy, oz,
        ox, oy, oz, ox, oy + lenY, oz,
        ox, oy, oz, ox, oy, oz + lenZ,
      );
    }
    if (segments.length === 0) return null;
    const geom = new BufferGeometry();
    geom.setAttribute("position", new BufferAttribute(Float32Array.from(segments), 3));
    return tracker.track("geometry", geom);
  }, [bounds, tracker, trim]);

  const lineMaterial = useMemo(
    () =>
      tracker.track(
        "material",
        new LineBasicMaterial({
          color: colors.accent,
          depthTest: true,
          depthWrite: false,
          opacity: 0.72,
          toneMapped: false,
          transparent: true,
        }),
      ),
    [colors.accent, tracker],
  );

  useEffect(() => {
    invalidate();
    return () => {
      tracker.release("geometry", lineGeometry);
    };
  }, [invalidate, lineGeometry, tracker]);

  useEffect(
    () => () => tracker.release("material", lineMaterial),
    [lineMaterial, tracker],
  );

  const handlePlaneInfo = useMemo(
    () => (trim.mode === "plane" ? resolveViewport3DTrimPlane(trim, bounds) : null),
    [bounds, trim],
  );

  const handlePointerDown = useCallback(
    (event: ThreeEvent<PointerEvent>) => {
      if (!handlePlaneInfo || trim.mode !== "plane") return;
      event.stopPropagation();
      draggingRef.current = true;
      onGestureActiveChange?.(true);

      const canvas = gl.domElement;
      const raycaster = new Raycaster();
      const pointer = new Vector2();
      const axisDir = new Vector3(
        -handlePlaneInfo.normal[0],
        -handlePlaneInfo.normal[1],
        -handlePlaneInfo.normal[2],
      ).normalize();
      if (trim.invert) axisDir.negate();
      const camDir = new Vector3();
      camera.getWorldDirection(camDir);
      const planeNormal = new Vector3()
        .crossVectors(axisDir, new Vector3().crossVectors(camDir, axisDir))
        .normalize();
      if (planeNormal.lengthSq() < 1e-6) {
        planeNormal.copy(camDir).negate();
      }
      const dragPlane = new Plane().setFromNormalAndCoplanarPoint(
        planeNormal,
        new Vector3(...handlePlaneInfo.point),
      );
      const startHit = new Vector3();
      const currentHit = new Vector3();
      const startPos = trim.position;
      const startPoint = new Vector3(...handlePlaneInfo.point);
      const span =
        Math.abs(axisDir.x) * bounds.size[0] +
        Math.abs(axisDir.y) * bounds.size[1] +
        Math.abs(axisDir.z) * bounds.size[2];
      const safeSpan = Math.max(span, bounds.radius * 0.2, 1e-12);

      const project = (clientX: number, clientY: number, out: Vector3): boolean => {
        const rect = canvas.getBoundingClientRect();
        if (rect.width <= 0 || rect.height <= 0) return false;
        pointer.x = ((clientX - rect.left) / rect.width) * 2 - 1;
        pointer.y = -((clientY - rect.top) / rect.height) * 2 + 1;
        raycaster.setFromCamera(pointer, camera);
        return raycaster.ray.intersectPlane(dragPlane, out) !== null;
      };
      if (!project(event.nativeEvent.clientX, event.nativeEvent.clientY, startHit)) {
        startHit.copy(startPoint);
      }

      const handleMove = (moveEvent: PointerEvent) => {
        if (!draggingRef.current) return;
        if (!project(moveEvent.clientX, moveEvent.clientY, currentHit)) return;
        const delta = currentHit.clone().sub(startHit).dot(axisDir);
        const nextPosition = Math.max(0, Math.min(1, startPos + delta / safeSpan));
        viewport3dStore.setTrim({ position: nextPosition });
      };
      const handleUp = () => {
        if (!draggingRef.current) return;
        draggingRef.current = false;
        onGestureActiveChange?.(false);
        dragCleanupRef.current?.();
        dragCleanupRef.current = null;
      };

      window.addEventListener("pointermove", handleMove, { passive: true });
      window.addEventListener("pointerup", handleUp, { passive: true });
      window.addEventListener("pointercancel", handleUp, { passive: true });
      dragCleanupRef.current = () => {
        window.removeEventListener("pointermove", handleMove);
        window.removeEventListener("pointerup", handleUp);
        window.removeEventListener("pointercancel", handleUp);
      };
    },
    [bounds.radius, bounds.size, camera, gl.domElement, handlePlaneInfo, onGestureActiveChange, trim.invert, trim.mode, trim.position],
  );

  const handleRadius = Math.max(bounds.radius * 0.045, 1e-11);

  return (
    <group userData={{ layer: "trim-guide-overlay" }}>
      {lineGeometry ? (
        <lineSegments
          geometry={lineGeometry}
          material={lineMaterial}
          renderOrder={RENDER_POLICIES.selectionShell.renderOrder}
        />
      ) : null}
      {handlePlaneInfo ? (
        <mesh
          onPointerDown={handlePointerDown}
          position={handlePlaneInfo.point}
          renderOrder={RENDER_POLICIES.selectionShell.renderOrder + 1}
          userData={{ gizmo: "trim-plane-handle" }}
        >
          <sphereGeometry args={[handleRadius, 16, 12]} />
          <meshBasicMaterial
            color={colors.accent}
            depthTest={false}
            opacity={0.85}
            toneMapped={false}
            transparent
          />
        </mesh>
      ) : null}
    </group>
  );
});

export const TrimCutawayLayer = memo(function TrimCutawayLayer({
  bounds,
  colors,
  fieldModel,
  getObjectSettings,
  getPartSettings,
  materialProfile,
  onGestureActiveChange,
  primitiveModel,
  realizedObjectIds,
  savedViewportActive = false,
  selectedObjectId,
  textureTransformModel,
  topology,
  topologyModel,
  tracker,
}: TrimCutawayLayerProps) {
  const invalidate = useBatchedInvalidate();
  const { camera } = useThree();
  const commandState = useViewport3DCommandState();
  const trim = commandState.widgets.trim;
  const peel = commandState.widgets.dynamicCameraPeel;

  const textureBinding = useSyncExternalStore(
    subscribeTextureDraftBridge,
    () => getTextureDraftBridgeSnapshot().activeBinding,
    () => null,
  );

  const selectedBounds = useMemo(
    () => resolveSelectedObjectBounds(selectedObjectId, primitiveModel),
    [primitiveModel, selectedObjectId],
  );

  const trimBounds = useMemo(
    () =>
      resolveViewport3DTrimBounds({
        sceneBounds: bounds,
        scope: trim.scope,
        selectedBounds,
      }),
    [bounds, selectedBounds, trim.scope],
  );

  const peelBounds = useMemo(
    () =>
      resolveViewport3DTrimBounds({
        sceneBounds: bounds,
        scope: peel.scope,
        selectedBounds,
      }),
    [bounds, peel.scope, selectedBounds],
  );

  const forwardScratchRef = useRef(new Vector3(0, 0, -1));

  // Sync shared uniforms synchronously whenever trim/peel state or bounds change,
  // and schedule exactly one demand-driven redraw.
  useLayoutEffect(() => {
    camera.getWorldDirection(forwardScratchRef.current);
    const fwd = forwardScratchRef.current;
    syncViewport3DSharedTrimUniforms({
      bounds: trimBounds,
      cameraForward: [fwd.x, fwd.y, fwd.z],
      cameraPosition: [camera.position.x, camera.position.y, camera.position.z],
      peel,
      peelBounds,
      rimColor: colors.accent,
      trim,
      uniforms: sharedViewport3DTrimUniforms,
    });
    invalidate();
  }, [bounds, camera, colors.accent, invalidate, peel, peelBounds, trim, trimBounds]);

  // Reset shared uniforms cleanly on unmount so subsequent scenes start uncut.
  useEffect(() => {
    return () => {
      sharedViewport3DTrimUniforms.uFmTrimMode.value = 0;
      sharedViewport3DTrimUniforms.uFmPeelEnabled.value = 0;
    };
  }, []);

  // Update camera-dependent Dynamic Peel uniforms during interactive camera frames
  // without triggering React renders or scheduling extra idle redraws.
  useFrame(() => {
    if (!peel.enabled || !peelBounds) return;
    camera.getWorldDirection(forwardScratchRef.current);
    const fwd = forwardScratchRef.current;
    syncViewport3DSharedTrimUniforms({
      bounds: trimBounds,
      cameraForward: [fwd.x, fwd.y, fwd.z],
      cameraPosition: [camera.position.x, camera.position.y, camera.position.z],
      peel,
      peelBounds,
      rimColor: colors.accent,
      trim,
      uniforms: sharedViewport3DTrimUniforms,
    });
  });

  const primitiveColorAssignments = useMemo(() => {
    const ferromagneticIds: string[] = [];
    for (const object of primitiveModel?.objects ?? []) {
      if (isFerromagneticPrimitiveRole(object.role)) {
        ferromagneticIds.push(object.objectId);
      }
    }
    return createPrimitiveSurfaceColorAssignments(ferromagneticIds);
  }, [primitiveModel?.objects]);

  const trimActive = trim.mode !== "off" && Boolean(trimBounds);
  const showCaps = trimActive && trim.showCap && !savedViewportActive;

  const primitiveCapTargets = useMemo(() => {
    if (!showCaps || !primitiveModel?.objects.length) return [];
    return primitiveModel.objects.filter((obj) => {
      const target = isTargetAffectedByViewport3DTrim({
        objectId: obj.objectId,
        peel,
        selectedObjectId,
        trim,
      });
      if (!target.trimActive) return false;
      const settings = getObjectSettings(obj);
      if (!settings.visible || (!settings.shaderVisible && !settings.primitiveVisible)) {
        return false;
      }
      const hasLiveOrAuthoredTexture =
        Boolean(resolveLiveBindingForObject(textureBinding, obj.objectId)) ||
        (settings.surfaceColorSource !== "solid" &&
          textureTransformModel.hasAuthoredMagnetization(obj.objectId));
      // Render analytical primitive cut cap when object isn't owned by a realized
      // FEM/FDM volume, OR when it carries an authored magnetic texture preview.
      return !realizedObjectIds?.has(obj.objectId) || hasLiveOrAuthoredTexture;
    });
  }, [
    getObjectSettings,
    peel,
    primitiveModel?.objects,
    realizedObjectIds,
    selectedObjectId,
    showCaps,
    textureBinding,
    textureTransformModel,
    trim,
  ]);

  const femCapParts = useMemo(() => {
    if (!showCaps || !topology || !topologyModel?.magneticParts.length) return [];
    return topologyModel.magneticParts.filter((partModel) => {
      const objectId = partModel.part.object_id ?? partModel.part.geometry_id ?? null;
      const target = isTargetAffectedByViewport3DTrim({
        objectId,
        peel,
        selectedObjectId,
        trim,
      });
      if (!target.trimActive) return false;
      const settings = getPartSettings(partModel.part);
      return settings.visible && settings.shaderVisible;
    });
  }, [
    getPartSettings,
    peel,
    selectedObjectId,
    showCaps,
    topology,
    topologyModel?.magneticParts,
    trim,
  ]);

  if (!trimActive) return null;

  return (
    <group userData={{ layer: "trim-cutaway" }}>
      {trimBounds
        ? primitiveCapTargets.map((object) => {
            const target = isTargetAffectedByViewport3DTrim({
              objectId: object.objectId,
              peel,
              selectedObjectId,
              trim,
            });
            return (
              <PrimitiveTrimCutCap
                colors={colors}
                key={`trim-cap-prim:${object.geometryKey}`}
                liveBinding={resolveLiveBindingForObject(
                  textureBinding,
                  object.objectId,
                )}
                materialProfile={materialProfile}
                object={object}
                peel={peel}
                peelApplies={target.peelActive}
                primitiveColorAssignments={primitiveColorAssignments}
                settings={getObjectSettings(object)}
                textureTransformModel={textureTransformModel}
                tracker={tracker}
                trim={trim}
                trimBounds={trimBounds}
              />
            );
          })
        : null}
      {trimBounds && topology && topologyModel
        ? femCapParts.map((partModel) => {
            const objectId =
              partModel.part.object_id ?? partModel.part.geometry_id ?? null;
            const target = isTargetAffectedByViewport3DTrim({
              objectId,
              peel,
              selectedObjectId,
              trim,
            });
            return (
              <FemPartTrimCutCap
                colors={colors}
                fieldModel={fieldModel}
                key={`trim-cap-fem:${partModel.part.id}`}
                materialProfile={materialProfile}
                partModel={partModel}
                peel={peel}
                peelApplies={target.peelActive}
                primitiveObjects={primitiveModel?.objects ?? []}
                settings={getPartSettings(partModel.part)}
                topology={topology}
                topologyPositions={topologyModel.positions}
                tracker={tracker}
                trim={trim}
                trimBounds={trimBounds}
              />
            );
          })
        : null}
      {trim.showGuide && trimBounds ? (
        <TrimGuideOverlay
          bounds={trimBounds}
          colors={colors}
          onGestureActiveChange={onGestureActiveChange}
          tracker={tracker}
          trim={trim}
        />
      ) : null}
    </group>
  );
});

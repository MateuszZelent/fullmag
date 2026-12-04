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

import type { DecodedFieldVector, DecodedTopology } from "@/kernel/api/codecs";
import type { VisualizationTargetSettings } from "@/kernel/visualization/ObjectVisualizationController";
import {
  createPrimitiveSurfaceColorAssignments,
  isFerromagneticPrimitiveRole,
} from "@/kernel/visualization/primitiveSurfaceColor";
import { resolveCanonicalQuantityId } from "@/kernel/api/quantityIds";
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
  applyScalarSurfaceMaterialPolicy,
  createScalarSurfaceShaderMaterial,
  updateScalarSurfaceShaderMaterial,
  VIEWPORT_3D_COMPLEX_IMAG_VALUE_ATTRIBUTE,
  VIEWPORT_3D_COMPLEX_REAL_VALUE_ATTRIBUTE,
  VIEWPORT_3D_SCALAR_VALUE_ATTRIBUTE,
  VIEWPORT_3D_VECTOR_VALUE_ATTRIBUTE,
} from "../viewport3dScalarSurfaceShader";
import {
  useViewport3DTrimAndPeelState,
  viewport3dStore,
} from "../viewport3dStore";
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
  syncViewport3DMaterialProgramFlags,
  syncViewport3DMaterialTrimGate,
  syncViewport3DSharedTrimUniforms,
} from "../viewport3dTrimShader";
import type { Viewport3DColors } from "../viewport3dTypes";
import type { Viewport3DTextureTransformModel } from "../TextureTransformGizmo";
import {
  applyMechanicalDisplacementWarp,
  resolveMeshPartScalarColors,
} from "./MeshPartLayer.model";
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
  readonly authoredTextureSurfaceObjectIds?: ReadonlySet<string>;
  readonly bounds: Viewport3DBounds | null;
  readonly colors: Viewport3DColors;
  readonly fieldModel: Viewport3DFieldRenderModel | null;
  readonly getObjectSettings: (
    object: Viewport3DPrimitiveObject,
  ) => VisualizationTargetSettings;
  readonly getPartSettings: (part: Viewport3DMeshPart) => VisualizationTargetSettings;
  readonly materialProfile: Viewport3DMaterialProfile;
  readonly mechanicalDisplacementField?: DecodedFieldVector | null;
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

const EMPTY_FLOAT32_ARRAY = new Float32Array(0);
const EMPTY_PRIMITIVE_OBJECTS: readonly Viewport3DPrimitiveObject[] = [];
const FORWARD_SCRATCH = new Vector3(0, 0, -1);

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
      depthWrite: true,
      opacity: 1,
      polygonOffset: true,
      polygonOffsetFactor: 1,
      polygonOffsetUnits: 1,
      side: DoubleSide,
      toneMapped: usePbr ? materialProfile.uniformGeometry.toneMapped : false,
      transparent: false,
      vertexColors: useVertexColors,
    };
    const next = usePbr
      ? new MeshStandardMaterial({
          ...common,
          metalness: materialProfile.uniformGeometry.metalness,
          roughness: materialProfile.uniformGeometry.roughness,
        })
      : new MeshBasicMaterial(common);
    applyViewport3DTrimShaderPatch(next, {
      isCutCap: true,
      peelApply: false,
      trimApply: false,
    });
    return tracker.track("material", next);
  }, [
    materialProfile.uniformGeometry.metalness,
    materialProfile.uniformGeometry.roughness,
    materialProfile.uniformGeometry.toneMapped,
    tracker,
    usePbr,
    useVertexColors,
  ]);

  useLayoutEffect(() => {
    material.opacity = opacity;
    material.transparent = transparent;
    material.depthWrite = !transparent;
    if (!useVertexColors) {
      material.color.set(fallbackColor);
    }
    syncViewport3DMaterialProgramFlags(material);
    syncViewport3DMaterialTrimGate(material, {
      isCutCap: true,
      peelApply: peelApplies,
      trimApply: false,
    });
    invalidate();
  }, [
    fallbackColor,
    invalidate,
    material,
    opacity,
    peelApplies,
    transparent,
    useVertexColors,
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
      colors: EMPTY_FLOAT32_ARRAY,
      // Strip tensorRows so createScalarSurfaceShaderMaterial never binds
      // missing fmTensorRow0/1/2 attributes on interpolated cut-cap geometry.
      tensorRows: undefined,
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

  // Derive a slider-stable template buffer from scalarBuffer so interactive
  // trim drags reuse the compiled GPU shader program in place without churn.
  const materialTemplateBuffer = useMemo<ScalarColorBuffer | null>(() => {
    if (!scalarBuffer) return null;
    const hasNodalField =
      scalarBuffer.scalarValues?.length === topology.nodeCount ||
      scalarBuffer.vectorValues?.length === topology.nodeCount * 3 ||
      (scalarBuffer.complexRealValues?.length === topology.nodeCount * 3 &&
        scalarBuffer.complexImagValues?.length === topology.nodeCount * 3);
    if (!hasNodalField) return null;
    return {
      ...scalarBuffer,
      colors: EMPTY_FLOAT32_ARRAY,
      tensorRows: undefined,
    };
  }, [scalarBuffer, topology.nodeCount]);

  const material = useMemo(() => {
    if (materialTemplateBuffer) {
      const mat = createScalarSurfaceShaderMaterial(materialTemplateBuffer, {
        depthTest: true,
        depthWrite: true,
        opacity: 1,
        polygonOffset: true,
        polygonOffsetFactor: 1,
        polygonOffsetUnits: 1,
        presentation: materialProfile.magneticSurface.presentation,
        shadeStrength: materialProfile.magneticSurface.shadeStrength,
        side: DoubleSide,
        toneMapped: materialProfile.magneticSurface.toneMapped,
        transparent: false,
      });
      syncViewport3DMaterialTrimGate(mat, {
        isCutCap: true,
        peelApply: false,
        trimApply: false,
      });
      return tracker.track("material", mat);
    }
    const next = materialProfile.uniformGeometry.pbr
      ? new MeshStandardMaterial({
          depthTest: true,
          depthWrite: true,
          metalness: materialProfile.uniformGeometry.metalness,
          opacity: 1,
          polygonOffset: true,
          polygonOffsetFactor: 1,
          polygonOffsetUnits: 1,
          roughness: materialProfile.uniformGeometry.roughness,
          side: DoubleSide,
          toneMapped: materialProfile.uniformGeometry.toneMapped,
          transparent: false,
        })
      : new MeshBasicMaterial({
          depthTest: true,
          depthWrite: true,
          opacity: 1,
          polygonOffset: true,
          polygonOffsetFactor: 1,
          polygonOffsetUnits: 1,
          side: DoubleSide,
          toneMapped: false,
          transparent: false,
        });
    applyViewport3DTrimShaderPatch(next, {
      isCutCap: true,
      peelApply: false,
      trimApply: false,
    });
    return tracker.track("material", next);
  }, [
    materialTemplateBuffer,
    materialProfile.magneticSurface.presentation,
    materialProfile.magneticSurface.shadeStrength,
    materialProfile.magneticSurface.toneMapped,
    materialProfile.uniformGeometry.metalness,
    materialProfile.uniformGeometry.pbr,
    materialProfile.uniformGeometry.roughness,
    materialProfile.uniformGeometry.toneMapped,
    tracker,
  ]);

  useLayoutEffect(() => {
    if (capBuffer && "uniforms" in material) {
      applyScalarSurfaceMaterialPolicy(material, {
        depthTest: true,
        depthWrite: !transparent,
        polygonOffset: true,
        polygonOffsetFactor: 1,
        polygonOffsetUnits: 1,
        side: DoubleSide,
        transparent,
      });
      updateScalarSurfaceShaderMaterial(
        material,
        capBuffer,
        opacity,
        materialProfile.magneticSurface.shadeStrength,
        materialProfile.magneticSurface.presentation,
      );
    } else if ("color" in material) {
      material.color.set(fallbackColor);
      material.opacity = opacity;
      material.transparent = transparent;
      material.depthWrite = !transparent;
      syncViewport3DMaterialProgramFlags(material);
    }
    syncViewport3DMaterialTrimGate(material, {
      isCutCap: true,
      peelApply: peelApplies,
      trimApply: false,
    });
    invalidate();
  }, [
    capBuffer,
    fallbackColor,
    invalidate,
    material,
    materialProfile.magneticSurface.presentation,
    materialProfile.magneticSurface.shadeStrength,
    opacity,
    peelApplies,
    transparent,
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
  const onGestureActiveChangeRef = useRef(onGestureActiveChange);

  useLayoutEffect(() => {
    onGestureActiveChangeRef.current = onGestureActiveChange;
  }, [onGestureActiveChange]);

  useEffect(() => {
    return () => {
      if (draggingRef.current) {
        draggingRef.current = false;
        onGestureActiveChangeRef.current?.(false);
      }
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
        handlePlaneInfo.sweepAxis[0],
        handlePlaneInfo.sweepAxis[1],
        handlePlaneInfo.sweepAxis[2],
      ).normalize();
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
    [bounds.radius, bounds.size, camera, gl.domElement, handlePlaneInfo, onGestureActiveChange, trim.mode, trim.position],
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
  authoredTextureSurfaceObjectIds,
  bounds,
  colors,
  fieldModel,
  getObjectSettings,
  getPartSettings,
  materialProfile,
  mechanicalDisplacementField = null,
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
  const { trim, dynamicCameraPeel: peel } = useViewport3DTrimAndPeelState();
  const mechanicalWarpScale = useSyncExternalStore(
    (listener) => viewport3dStore.subscribe(listener),
    () => viewport3dStore.getSnapshot().widgets.mechanicalWarpScale,
    () => 0,
  );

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

  // Sync shared uniforms synchronously whenever trim/peel state or bounds change,
  // and schedule exactly one demand-driven redraw.
  useLayoutEffect(() => {
    camera.getWorldDirection(FORWARD_SCRATCH);
    syncViewport3DSharedTrimUniforms({
      bounds: trimBounds,
      cameraForward: [FORWARD_SCRATCH.x, FORWARD_SCRATCH.y, FORWARD_SCRATCH.z],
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
    camera.getWorldDirection(FORWARD_SCRATCH);
    syncViewport3DSharedTrimUniforms({
      bounds: trimBounds,
      cameraForward: [FORWARD_SCRATCH.x, FORWARD_SCRATCH.y, FORWARD_SCRATCH.z],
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

  const effectiveTopologyPositions = useMemo(() => {
    if (!topologyModel) return null;
    if (!mechanicalDisplacementField || !(mechanicalWarpScale > 0)) {
      return topologyModel.positions;
    }
    return applyMechanicalDisplacementWarp({
      basePositions: topologyModel.positions,
      displacementField: mechanicalDisplacementField,
      isAirboxPart: false,
      warpScale: mechanicalWarpScale,
    });
  }, [mechanicalDisplacementField, mechanicalWarpScale, topologyModel]);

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
      // If `authoredTextureSurfaceObjectIds` is supplied, obey exact surface ownership
      // so solved live FEM/FDM fields never Z-fight with stale authored initial textures.
      const authoredTextureOwns = authoredTextureSurfaceObjectIds
        ? authoredTextureSurfaceObjectIds.has(obj.objectId)
        : Boolean(resolveLiveBindingForObject(textureBinding, obj.objectId)) ||
          (settings.surfaceColorSource !== "solid" &&
            textureTransformModel.hasAuthoredMagnetization(obj.objectId));
      return !realizedObjectIds?.has(obj.objectId) || authoredTextureOwns;
    });
  }, [
    authoredTextureSurfaceObjectIds,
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
      if (!settings.visible || !settings.shaderVisible) return false;
      // Avoid coplanar double-cap when an authored texture owns this part's surface.
      if (
        authoredTextureSurfaceObjectIds &&
        settings.surfaceColorSource !== "solid" &&
        resolveCanonicalQuantityId(settings.activeQuantityId) === "m"
      ) {
        const matchedObject = primitiveModel?.objects.find((object) =>
          [
            object.objectId,
            object.objectId.endsWith("_geom")
              ? object.objectId.slice(0, -5)
              : `${object.objectId}_geom`,
          ].some(
            (id) => id === partModel.part.object_id || id === partModel.part.geometry_id,
          ),
        );
        if (matchedObject && authoredTextureSurfaceObjectIds.has(matchedObject.objectId)) {
          return false;
        }
      }
      return true;
    });
  }, [
    authoredTextureSurfaceObjectIds,
    getPartSettings,
    peel,
    primitiveModel?.objects,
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
      {trimBounds && topology && topologyModel && effectiveTopologyPositions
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
                primitiveObjects={primitiveModel?.objects ?? EMPTY_PRIMITIVE_OBJECTS}
                settings={getPartSettings(partModel.part)}
                topology={topology}
                topologyPositions={effectiveTopologyPositions}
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

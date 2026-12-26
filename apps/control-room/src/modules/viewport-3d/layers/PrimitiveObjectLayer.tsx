"use client";


import type { ThreeEvent } from "@react-three/fiber";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef } from "react";
import { BufferAttribute, BufferGeometry, type Material } from "three";
import { useViewport3DTrimAndPeelState } from "../viewport3dStore";
import {
  isTargetAffectedByViewport3DTrim,
  type Viewport3DDynamicCameraPeelState,
  type Viewport3DTrimState,
} from "../viewport3dTrimModel";
import {
  applyViewport3DTrimShaderPatch,
  syncViewport3DMaterialProgramFlags,
} from "../viewport3dTrimShader";
import {
  RENDER_POLICIES,
  materialPolicyProps,
  surfaceMaterialPolicyProps,
  surfaceMaterialPolicyPropsFront,
} from "./viewport3DRenderPolicy";

import {
  createPrimitiveSurfaceColorAssignments,
  isFerromagneticPrimitiveRole,
} from "@/kernel/visualization/primitiveSurfaceColor";
import {
  DEFAULT_OBJECT_VISUALIZATION,
  type VisualizationTargetSettings,
} from "@/kernel/visualization/ObjectVisualizationController";

import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import { buildViewport3DPrimitiveFrameKey } from "../viewport3dPrimitiveModel";
import type {
  Viewport3DPrimitiveObject,
  Viewport3DPrimitiveRenderModel,
} from "../viewport3dPrimitiveModel";
import type { Viewport3DColors } from "../viewport3dTypes";
import type { Viewport3DMaterialProfile } from "./viewport3DMaterialProfile";
import { resolvePrimitiveObjectSurfaceMaterialPlan } from "./viewport3DSurfaceMaterialPlans";
import {
  wireframeColorFromSettings,
  pointColorFromSettings,
} from "./viewport3DLayerSettings";
import { resolveViewport3DTargetRenderPlan } from "./viewport3DTargetRenderPlan";
import { buildPrimitiveWireframeGeometry } from "./primitiveWireframeGeometry";
import {
  buildPrimitiveTransformGizmoSegments,
  releasePrimitiveObjectGeometry,
  primitiveObjectSurfaceColor,
  primitiveObjectWireframeRenderSemantic,
  resolvePrimitiveGroupTransform,
  resolvePrimitiveObjectRenderSettings,
  shouldRenderPrimitiveObject,
  shouldRenderPrimitiveTransformGizmo,
  trackPrimitiveObjectGeometry,
} from "./PrimitiveObjectLayerModel";
import { createAntennaPrimitiveTextures } from "./antennaPrimitiveTextures";
import { eventIntersectsRegionOverlay } from "./regionOverlayPicking";

export interface Viewport3DPickModifiers {
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
}

export function PrimitiveObjectLayer({
  colors,
  cutOpenAll = false,
  cutOpenObjectIds,
  getObjectSettings,
  materialProfile,
  onSelectObject,
  primitiveModel,
  meshReadyFallbackObjectIds,
  realizedObjectIds,
  selectedObjectId = null,
  suppressedSolidObjectIds,
  tracker,
}: {
  colors: Viewport3DColors;
  cutOpenAll?: boolean;
  cutOpenObjectIds?: ReadonlySet<string>;
  getObjectSettings: (object: Viewport3DPrimitiveObject) => VisualizationTargetSettings;
  materialProfile: Viewport3DMaterialProfile;
  onSelectObject: (
    object: Viewport3DPrimitiveObject,
    modifiers?: Viewport3DPickModifiers,
  ) => void;
  meshReadyFallbackObjectIds?: ReadonlySet<string>;
  primitiveModel: Viewport3DPrimitiveRenderModel | null;
  realizedObjectIds?: ReadonlySet<string>;
  selectedObjectId?: string | null;
  suppressedSolidObjectIds?: ReadonlySet<string>;
  tracker: Viewport3DResourceTracker;
}) {
  const invalidate = useBatchedInvalidate();
  const { trim, dynamicCameraPeel: peel } = useViewport3DTrimAndPeelState();
  const primitiveFrameKey = buildViewport3DPrimitiveFrameKey(primitiveModel);
  const primitiveColorAssignments = useMemo(() => {
    const ferromagneticObjectIds: string[] = [];
    for (const object of primitiveModel?.objects ?? []) {
      if (isFerromagneticPrimitiveRole(object.role)) {
        ferromagneticObjectIds.push(object.objectId);
      }
    }
    return createPrimitiveSurfaceColorAssignments(ferromagneticObjectIds);
  }, [primitiveModel?.objects]);

  useEffect(() => {
    tracker.recordDirtyFrame("primitive-geometry");
    invalidate();
    return () => {
      tracker.recordDirtyFrame("primitive-geometry");
      invalidate();
    };
  }, [invalidate, primitiveFrameKey, tracker]);

  if (!primitiveModel?.objects.length && !primitiveModel?.draftOverlay) return null;

  return (
    <>
      {primitiveModel.draftOverlay ? (
        <group
          key={primitiveModel.draftOverlay.geometryKey}
          userData={{ layer: "primitive-draft-overlay" }}
        >
          <RenderablePrimitiveObject
            colors={colors}
            materialProfile={materialProfile}
            object={primitiveModel.draftOverlay}
            onSelectObject={() => undefined}
            primitiveColorAssignments={primitiveColorAssignments}
            settings={{
              ...DEFAULT_OBJECT_VISUALIZATION,
              primitiveOpacityPercent: 42,
              primitiveVisible: true,
              shaderVisible: true,
              wireframeVisible: true,
            }}
            tracker={tracker}
          />
        </group>
      ) : null}
      {primitiveModel.objects.map((object) => {
        // P1-FE-12: hide committed base mesh while a draft overlay for the same
        // object is active to eliminate coplanar z-fighting.
        const hiddenByDraftOverlay = Boolean(
          primitiveModel.draftOverlay &&
            primitiveModel.draftOverlay.objectId === object.objectId,
        );
        return (
          <group key={object.geometryKey} visible={!hiddenByDraftOverlay}>
            <PrimitiveObject
              colors={colors}
              cutOpen={cutOpenAll || (cutOpenObjectIds?.has(object.objectId) ?? false)}
              object={object}
              onSelectObject={onSelectObject}
              peel={peel}
              primitiveColorAssignments={primitiveColorAssignments}
              materialProfile={materialProfile}
              hasRealizedObjectGeometry={realizedObjectIds?.has(object.objectId) ?? false}
              allowMeshReadyPreview={
                object.kind === "imported-surface" ||
                object.role === "antenna" ||
                (isFerromagneticPrimitiveRole(object.role) &&
                  (meshReadyFallbackObjectIds?.has(object.objectId) ?? false))
              }
              selectedObjectId={selectedObjectId}
              settings={getObjectSettings(object)}
              surfaceFillSuppressed={suppressedSolidObjectIds?.has(object.objectId) ?? false}
              tracker={tracker}
              trim={trim}
            />
          </group>
        );
      })}
    </>
  );
}

function PrimitiveObject({
  colors,
  cutOpen = false,
  object,
  materialProfile,
  hasRealizedObjectGeometry,
  allowMeshReadyPreview,
  onSelectObject,
  peel,
  primitiveColorAssignments,
  selectedObjectId = null,
  settings,
  surfaceFillSuppressed = false,
  tracker,
  trim,
}: {
  colors: Viewport3DColors;
  cutOpen?: boolean;
  hasRealizedObjectGeometry: boolean;
  allowMeshReadyPreview: boolean;
  materialProfile: Viewport3DMaterialProfile;
  object: Viewport3DPrimitiveObject;
  onSelectObject: (
    object: Viewport3DPrimitiveObject,
    modifiers?: Viewport3DPickModifiers,
  ) => void;
  peel?: Viewport3DDynamicCameraPeelState;
  primitiveColorAssignments: ReadonlyMap<string, number>;
  selectedObjectId?: string | null;
  settings: VisualizationTargetSettings;
  surfaceFillSuppressed?: boolean;
  tracker: Viewport3DResourceTracker;
  trim?: Viewport3DTrimState;
}) {
  if (!shouldRenderPrimitiveObject(
    object,
    settings,
    hasRealizedObjectGeometry,
    allowMeshReadyPreview,
  )) {
    return null;
  }

  return (
    <RenderablePrimitiveObject
      colors={colors}
      cutOpen={cutOpen}
      materialProfile={materialProfile}
      object={object}
      allowMeshReadyPreview={allowMeshReadyPreview}
      onSelectObject={onSelectObject}
      peel={peel}
      primitiveColorAssignments={primitiveColorAssignments}
      selectedObjectId={selectedObjectId}
      settings={settings}
      surfaceFillSuppressed={surfaceFillSuppressed}
      tracker={tracker}
      trim={trim}
    />
  );
}

function RenderablePrimitiveObject({
  colors,
  cutOpen = false,
  object,
  allowMeshReadyPreview = false,
  materialProfile,
  onSelectObject,
  peel,
  primitiveColorAssignments,
  selectedObjectId = null,
  settings,
  surfaceFillSuppressed = false,
  tracker,
  trim,
}: {
  colors: Viewport3DColors;
  cutOpen?: boolean;
  materialProfile: Viewport3DMaterialProfile;
  object: Viewport3DPrimitiveObject;
  allowMeshReadyPreview?: boolean;
  onSelectObject: (
    object: Viewport3DPrimitiveObject,
    modifiers?: Viewport3DPickModifiers,
  ) => void;
  peel?: Viewport3DDynamicCameraPeelState;
  primitiveColorAssignments: ReadonlyMap<string, number>;
  selectedObjectId?: string | null;
  settings: VisualizationTargetSettings;
  surfaceFillSuppressed?: boolean;
  tracker: Viewport3DResourceTracker;
  trim?: Viewport3DTrimState;
}) {
  const antennaTextures = useMemo(() => {
    if (object.role !== "antenna") return null;
    const textures = createAntennaPrimitiveTextures();
    tracker.track("texture", textures.matcap);
    tracker.track("texture", textures.brush);
    return textures;
  }, [object.role, tracker]);
  useEffect(() => () => {
    if (!antennaTextures) return;
    tracker.release("texture", antennaTextures.matcap);
    tracker.release("texture", antennaTextures.brush);
  }, [antennaTextures, tracker]);
  const surfaceMaterialPlan = resolvePrimitiveObjectSurfaceMaterialPlan({
    hasAntennaMatcap: Boolean(antennaTextures),
    materialProfile,
  });
  const renderSettings = resolvePrimitiveObjectRenderSettings(
    object,
    settings,
    allowMeshReadyPreview,
  );
  const geometry = useMemo(
    () => trackPrimitiveObjectGeometry(tracker, object),
    [object, tracker],
  );

  useLayoutEffect(() => {
    if (
      (!materialProfile.uniformGeometry.lit && !materialProfile.uniformGeometry.pbr) ||
      geometry.getAttribute("normal")
    ) {
      return;
    }
    geometry.computeVertexNormals();
  }, [
    geometry,
    materialProfile.uniformGeometry.lit,
    materialProfile.uniformGeometry.pbr,
  ]);

  useEffect(
    () => () => releasePrimitiveObjectGeometry(tracker, geometry),
    [geometry, tracker],
  );
  const edgeGeometry = useMemo(() => {
    const next = buildPrimitiveWireframeGeometry(object, geometry);
    return next ? tracker.track("geometry", next) : null;
  }, [geometry, object, tracker]);

  useEffect(
    () => () => tracker.release("geometry", edgeGeometry),
    [edgeGeometry, tracker],
  );

  const handlePointerDown = (event: ThreeEvent<PointerEvent>) => {
    if (eventIntersectsRegionOverlay(event)) return;
    event.stopPropagation();
    const native = event.nativeEvent;
    const modifiers: Viewport3DPickModifiers = {
      ctrlKey: Boolean(native?.ctrlKey ?? event.ctrlKey),
      metaKey: Boolean(native?.metaKey ?? event.metaKey),
      shiftKey: Boolean(native?.shiftKey ?? event.shiftKey),
    };
    onSelectObject(object, modifiers);
  };
  const renderPlan = resolveViewport3DTargetRenderPlan(
    renderSettings,
    materialProfile,
  );
  const wireframeSemantic = primitiveObjectWireframeRenderSemantic(object);
  const opacity = renderPlan.primitive.opacity;
  // A primitive-only object uses this field-free preview when no realized
  // FDM/FEM surface is available.  The inspector's Solid surface control
  // edits `shaderMonoColor`, so prefer that value for the preview whenever
  // Solid is selected instead of retaining the stale primitive preference.
  const shaderColor = primitiveObjectSurfaceColor(
    object,
    renderSettings,
    colors,
    primitiveColorAssignments,
  );

  const groupTransform = useMemo(
    () => resolvePrimitiveGroupTransform(object),
    [object],
  );
  const boundsBoxSize = object.localSize ?? object.bounds.size;
  const hasVertexData = (geometry.getAttribute("position")?.count ?? 0) > 0;
  const isInstancedArrayRoot = object.kind === "array3d";
  const boundsLocalCenter: [number, number, number] =
    object.kind === "composite" || object.kind === "array3d"
      ? [
          object.bounds.center[0] - groupTransform.position[0],
          object.bounds.center[1] - groupTransform.position[1],
          object.bounds.center[2] - groupTransform.position[2],
        ]
      : [0, 0, 0];

  const targetTrim = useMemo(
    () =>
      trim && peel
        ? isTargetAffectedByViewport3DTrim({
            objectId: object.objectId,
            peel,
            selectedObjectId,
            trim,
          })
        : { cutOpen: false, peelActive: false, trimActive: false },
    [object.objectId, peel, selectedObjectId, trim],
  );
  const backMaterialRef = useRef<Material | null>(null);
  const frontMaterialRef = useRef<Material | null>(null);
  const attachBackTrimMaterial = useCallback(
    (material: Material | null) => {
      backMaterialRef.current = material;
      if (!material) return;
      applyViewport3DTrimShaderPatch(material, {
        peelApply: targetTrim.peelActive,
        trimApply: targetTrim.trimActive,
      });
    },
    [targetTrim.peelActive, targetTrim.trimActive],
  );
  const attachFrontTrimMaterial = useCallback(
    (material: Material | null) => {
      frontMaterialRef.current = material;
      if (!material) return;
      applyViewport3DTrimShaderPatch(material, {
        peelApply: targetTrim.peelActive,
        trimApply: targetTrim.trimActive,
      });
    },
    [targetTrim.peelActive, targetTrim.trimActive],
  );
  const attachOverlayTrimMaterial = useCallback(
    (material: Material | null) => {
      if (!material) return;
      applyViewport3DTrimShaderPatch(material, {
        peelApply: targetTrim.peelActive,
        trimApply: targetTrim.trimActive,
      });
    },
    [targetTrim.peelActive, targetTrim.trimActive],
  );
  const primitiveHasAnalyticalCutCap =
    object.kind === "box" ||
    object.kind === "sphere" ||
    object.kind === "cylinder" ||
    object.kind === "cylinder-cylinder-difference" ||
    object.kind === "box-cylinder-difference";
  const sealedByAnalyticalCap = Boolean(
    targetTrim.trimActive &&
      trim?.showCap &&
      primitiveHasAnalyticalCutCap &&
      !targetTrim.peelActive,
  );
  const effectiveCutOpen =
    cutOpen ||
    targetTrim.peelActive ||
    (targetTrim.trimActive && !sealedByAnalyticalCap);
  const peelAlphaActive = Boolean(
    peel && targetTrim.peelActive && peel.style === "alpha",
  );
  const effectivePolicyOpacity = peelAlphaActive
    ? Math.min(opacity, 0.999)
    : opacity;
  const surfacePolicy = surfaceMaterialPolicyProps(effectivePolicyOpacity, {
    closedSolid: object.kind !== "imported-surface",
    cutOpen: effectiveCutOpen,
  });
  const surfacePolicyFront = peelAlphaActive
    ? surfaceMaterialPolicyPropsFront(effectivePolicyOpacity)
    : surfaceMaterialPolicyPropsFront(opacity);

  useLayoutEffect(() => {
    syncViewport3DMaterialProgramFlags(backMaterialRef.current);
    syncViewport3DMaterialProgramFlags(frontMaterialRef.current);
  }, [
    surfacePolicy.side,
    surfacePolicy.transparent,
    surfacePolicyFront?.side,
    surfacePolicyFront?.transparent,
  ]);

  return (
    <group
      onPointerDown={handlePointerDown}
      position={groupTransform.position}
      quaternion={groupTransform.quaternion}
      scale={groupTransform.scale}
      userData={{
        fallbackLabel: object.fallbackLabel,
        objectId: object.objectId,
        primitive: true,
      }}
    >
      {renderPlan.primitive.visible && !surfaceFillSuppressed && !isInstancedArrayRoot && hasVertexData ? (
        <>
          <mesh
            castShadow={surfaceMaterialPlan.castShadow}
            onPointerDown={handlePointerDown}
            receiveShadow={surfaceMaterialPlan.receiveShadow}
            renderOrder={
              surfacePolicy.transparent
                ? RENDER_POLICIES.contextSurface.renderOrder
                : RENDER_POLICIES.solidSurface.renderOrder
            }
            userData={{
              fallbackLabel: object.fallbackLabel,
              objectId: object.objectId,
              meshRuleSurfaceOwner: object.objectId,
              primitive: true,
            }}
          >
            <primitive attach="geometry" object={geometry} />
            {antennaTextures ? (
              <meshMatcapMaterial
                ref={attachBackTrimMaterial}
                color={shaderColor}
                map={antennaTextures.brush}
                matcap={antennaTextures.matcap}
                opacity={opacity}
                {...materialProfile.primitivePreview}
                {...surfacePolicy}
              />
            ) : surfaceMaterialPlan.kind === "standard" ? (
              <meshStandardMaterial
                ref={attachBackTrimMaterial}
                color={shaderColor}
                metalness={surfaceMaterialPlan.metalness}
                opacity={opacity}
                roughness={surfaceMaterialPlan.roughness}
                toneMapped={surfaceMaterialPlan.toneMapped}
                {...surfacePolicy}
              />
            ) : surfaceMaterialPlan.kind === "lambert" ? (
              <meshLambertMaterial
                ref={attachBackTrimMaterial}
                color={shaderColor}
                opacity={opacity}
                toneMapped={surfaceMaterialPlan.toneMapped}
                {...surfacePolicy}
              />
            ) : surfaceMaterialPlan.kind === "basic" ? (
              <meshBasicMaterial
                ref={attachBackTrimMaterial}
                color={shaderColor}
                opacity={opacity}
                toneMapped={surfaceMaterialPlan.toneMapped}
                {...surfacePolicy}
              />
            ) : null}
          </mesh>
          {surfacePolicyFront ? (
            <mesh
              castShadow={surfaceMaterialPlan.castShadow}
              onPointerDown={handlePointerDown}
              receiveShadow={surfaceMaterialPlan.receiveShadow}
              renderOrder={RENDER_POLICIES.contextSurfaceFront.renderOrder}
              userData={{
                fallbackLabel: object.fallbackLabel,
                objectId: object.objectId,
                meshRuleSurfaceOwner: object.objectId,
                primitive: true,
              }}
            >
              <primitive attach="geometry" object={geometry} />
              {antennaTextures ? (
                <meshMatcapMaterial
                  ref={attachFrontTrimMaterial}
                  color={shaderColor}
                  map={antennaTextures.brush}
                  matcap={antennaTextures.matcap}
                  opacity={opacity}
                  {...materialProfile.primitivePreview}
                  {...surfacePolicyFront}
                />
              ) : surfaceMaterialPlan.kind === "standard" ? (
                <meshStandardMaterial
                  ref={attachFrontTrimMaterial}
                  color={shaderColor}
                  metalness={surfaceMaterialPlan.metalness}
                  opacity={opacity}
                  roughness={surfaceMaterialPlan.roughness}
                  toneMapped={surfaceMaterialPlan.toneMapped}
                  {...surfacePolicyFront}
                />
              ) : surfaceMaterialPlan.kind === "lambert" ? (
                <meshLambertMaterial
                  ref={attachFrontTrimMaterial}
                  color={shaderColor}
                  opacity={opacity}
                  toneMapped={surfaceMaterialPlan.toneMapped}
                  {...surfacePolicyFront}
                />
              ) : surfaceMaterialPlan.kind === "basic" ? (
                <meshBasicMaterial
                  ref={attachFrontTrimMaterial}
                  color={shaderColor}
                  opacity={opacity}
                  toneMapped={surfaceMaterialPlan.toneMapped}
                  {...surfacePolicyFront}
                />
              ) : null}
            </mesh>
          ) : null}
        </>
      ) : null}
      {renderPlan.wireframe.visible && !isInstancedArrayRoot && edgeGeometry && hasVertexData ? (
        <lineSegments
          geometry={edgeGeometry}
          onPointerDown={handlePointerDown}
          renderOrder={RENDER_POLICIES[wireframeSemantic].renderOrder}
          userData={{
            fallbackLabel: object.fallbackLabel,
            objectId: object.objectId,
            primitive: true,
          }}
        >
          <lineBasicMaterial
            ref={attachOverlayTrimMaterial}
            color={wireframeColorFromSettings(renderSettings, colors.wire)}
            opacity={renderPlan.wireframe.opacity}
            {...materialPolicyProps(wireframeSemantic)}
          />
        </lineSegments>
      ) : null}
      {renderPlan.points.visible && !isInstancedArrayRoot && hasVertexData ? (
        <points
          geometry={geometry}
          renderOrder={RENDER_POLICIES.points.renderOrder}
        >
          <pointsMaterial
            ref={attachOverlayTrimMaterial}
            color={pointColorFromSettings(renderSettings, colors.wire)}
            opacity={renderPlan.points.opacity}
            sizeAttenuation={false}
            size={3}
            {...materialPolicyProps("points")}
          />
        </points>
      ) : null}
      {renderPlan.bounds.visible ? (
        <mesh
          onPointerDown={handlePointerDown}
          position={boundsLocalCenter}
          userData={{
            fallbackLabel: object.fallbackLabel,
            objectId: object.objectId,
            primitive: true,
          }}
        >
          <boxGeometry
            args={[
              Math.max(boundsBoxSize[0], 1e-9),
              Math.max(boundsBoxSize[1], 1e-9),
              Math.max(boundsBoxSize[2], 1e-9),
            ]}
          />
          <meshBasicMaterial
            color={colors.accent}
            opacity={renderPlan.bounds.opacity}
            transparent
            wireframe
          />
        </mesh>
      ) : null}
      {shouldRenderPrimitiveTransformGizmo(settings) ? (
        <PrimitiveObjectGizmo
          colors={colors}
          materialProfile={materialProfile}
          object={object}
          tracker={tracker}
        />
      ) : null}
    </group>
  );
}

function PrimitiveObjectGizmo({
  colors,
  materialProfile,
  object,
  tracker,
}: {
  colors: Viewport3DColors;
  materialProfile: Viewport3DMaterialProfile;
  object: Viewport3DPrimitiveObject;
  tracker: Viewport3DResourceTracker;
}) {
  const axisGeometry = useMemo(() => {
    const next = tracker.track("geometry", new BufferGeometry());
    next.setAttribute(
      "position",
      new BufferAttribute(buildPrimitiveTransformGizmoSegments(object), 3),
    );
    return next;
  }, [object, tracker]);

  useEffect(
    () => () => tracker.release("geometry", axisGeometry),
    [axisGeometry, tracker],
  );

  return (
    <lineSegments
      geometry={axisGeometry}
      renderOrder={RENDER_POLICIES.selectionShell.renderOrder}
      userData={{ gizmo: "transform", objectId: object.objectId }}
    >
      <lineBasicMaterial
        color={colors.accent}
        depthTest={materialProfile.axes.depthTest}
        depthWrite={materialProfile.axes.depthWrite}
        opacity={materialProfile.axes.opacity}
        toneMapped={materialProfile.axes.toneMapped}
        transparent={materialProfile.axes.opacity < 1}
      />
    </lineSegments>
  );
}

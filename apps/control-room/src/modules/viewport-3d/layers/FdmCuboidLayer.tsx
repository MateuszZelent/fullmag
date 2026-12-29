"use client";

import type { DecodedFieldVector } from "@/kernel/api/codecs";
import { isVisualizationAirboxId } from "@/kernel/selection/selectionTypes";
import { viewport3DVectorLayersEnabledFromBrowserConfig } from "@/kernel/browserFullmagConfig";
import { resolveMechanicalDisplacementRevisionToken, type MechanicalDisplacementCarrier } from "./MeshPartLayer.model";
import { memoryBudgetRegistry } from "@/kernel/performance/MemoryBudgetRegistry";

import type { VisualizationTargetSettings } from "@/kernel/visualization/ObjectVisualizationController";
import type { SessionResourceIdentity } from "@/kernel/resources/sessionResourceIdentity";
import { type ThreeEvent, useFrame, useThree } from "@react-three/fiber";
import {
  useCallback,
  useContext,
  useEffect,
  useEffectEvent,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useSyncExternalStore,
  memo,
  type RefObject,
} from "react";
import { BoxGeometry, BufferAttribute, BufferGeometry, type Camera, InstancedBufferAttribute, InstancedMesh, type Material, MeshBasicMaterial, MeshLambertMaterial, MeshStandardMaterial, Raycaster, Vector2, Vector3 } from "three";
import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import {
  sampleViewport3DWireframeMatrices,
  VIEWPORT_3D_INTERACTION_WIREFRAME_CELLS,
} from "../viewport3dInteractionWireframe";
import { Viewport3DMeshPreviewContext } from "./Viewport3DInteractionWireframe.model";
import { useViewport3DCommandState } from "../viewport3dStore";
import {
  applyViewport3DTrimShaderPatch,
  syncViewport3DMaterialTrimGate,
} from "../viewport3dTrimShader";

import {
  RENDER_POLICIES,
  materialPolicyProps,
  resolveSurfacePolicy,
  surfaceMaterialPolicyProps,
  surfaceMaterialPolicyPropsFront,
} from "./viewport3DRenderPolicy";

import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { type ScalarColorBuffer } from "../viewport3dFieldMapping";
import type { Viewport3DColors } from "../viewport3dTypes";
import type { Viewport3DMaterialProfile } from "./viewport3DMaterialProfile";
import { resolveFdmCuboidSurfaceMaterialPlan } from "./viewport3DSurfaceMaterialPlans";
import {
  buildViewport3DFdmInspectSample,
  type Viewport3DInspectSample,
  type Viewport3DInspectScreenPosition,
} from "../viewport3dInspect";
import {
  pointColorFromSettings,
  surfaceMaterialColorFromSettings,
  vectorColorModeFromSettings,
  vectorStyleFromSettings,
  wireframeColorFromSettings,
} from "./viewport3DLayerSettings";
import {
  resolveViewport3DTargetRenderPlan,
  type Viewport3DTargetRenderPlan,
} from "./viewport3DTargetRenderPlan";
import { VectorFieldLayer } from "./VectorFieldLayer";
import { type VectorFieldLayerVectorStyle } from "./VectorFieldLayer.model";
import type { Viewport3DRenderAdoptionRegistry } from "../model/viewport3DRenderAdoptionRegistry";

import type { Viewport3DVectorBuildReference } from "../viewport3dRenderModel";
import {
  eventIntersectsRegionOverlay,
  pickRegionOverlayFromRay,
} from "./regionOverlayPicking";
import {
  buildRegionOverlayModels,
  type RegionOverlayInput,
} from "./regionOverlayModel";
import type { RegionOverlaySelection } from "./RegionOverlayLayer";
import { type FdmCuboidBuildRequest, type FdmCuboidInstanceModel } from "./fdmCuboidBuildModel";
import { createFdmCuboidGridPicker } from "./fdmCuboidGridPicking";
import { buildViewport3DFdmCuboidOffMainThread } from "./fdmCuboidBuildScheduler";
import { createFdmCuboidBuildStateController, EMPTY_FDM_CUBOID_BUILD_SNAPSHOT, resolveFdmCuboidBuildState, type FdmCuboidBuildState } from "./fdmCuboidBuildState";
import { resolveFdmCuboidPassPlan } from "./fdmCuboidPasses";
import { buildWarpedFdmPointPositions, fdmVectorSegmentCacheCounter, FDM_VECTOR_SEGMENT_CACHE_MAX_BYTES_PER_FIELD, resolveFdmCuboidSourceInstanceOrdinal, type FdmCuboidAsyncBuildEntry, createFdmCuboidBatchBuildController, EMPTY_FDM_CUBOID_BUILD_RESULTS, type FdmCuboidAsyncBuildInput, type FdmCuboidPreparedInstances, fdmCuboidUsesInstanceColors, recordFdmCuboidSurfaceAdoption, fdmCuboidSurfaceAdoptionIdentity, uploadFdmCuboidAttribute, disposeFdmCuboidInstanceColorBeforeReplace, resolveFdmCuboidColorUploadRevision, handleFdmCuboidContextLost, resolveFdmCuboidGeometryScopeInstanceOrdinals, prepareFdmCuboidInstanceMatrices, shouldAttachFdmCuboidInspectListener, visibleFdmCuboidInspectTargets, resolveFdmCuboidPreparedSourceOrdinal, fdmCuboidVectorPassCanRenderWithoutCellModel, createFdmCuboidInspectHoverDebouncer, shouldAttachFdmCuboidNativeInspectHover, shouldUseStationaryFdmCuboidInspectHover } from "./FdmCuboidLayer.model";

export {
  buildFdmCuboidInstanceModel,
  buildFdmDenseNativeLayerInstanceModel,
  buildFdmPointPositions,
  createFdmVectorOnlyBuildInput,
  buildFdmVectorSampledCellIndices,
  resolveFdmCuboidMembershipRevision,
  resolveFdmVectorGlyphScale,
  resolveFdmVectorGlyphScaleForCellSize,
  resolveFdmVectorGlyphSamplingSpacingScale,
  type FdmCuboidInstanceModel,
  type FdmCuboidInstanceModelOptions,
  type FdmVoxelTopographyOptions,
} from "./fdmCuboidBuildModel";

export { resolveFdmCuboidPassPlan } from "./fdmCuboidPasses";

const FDM_INSPECT_PROJECTION_FALLBACK_LIMIT = 5000;
const FDM_INSPECT_PROJECTION_HIT_RADIUS_PX = 36;
const FDM_VECTOR_SEGMENT_CACHE_MEMORY_BUDGET_ID =
  "viewport3d.render.fdmVectorSegmentCache";

memoryBudgetRegistry.register(FDM_VECTOR_SEGMENT_CACHE_MEMORY_BUDGET_ID, () => ({
  byteLength: fdmVectorSegmentCacheCounter.byteLength,
  category: "render-buffer",
  entryCount: fdmVectorSegmentCacheCounter.entryCount,
  id: FDM_VECTOR_SEGMENT_CACHE_MEMORY_BUDGET_ID,
  label: "FDM vector segment cache",
  maxBytes: FDM_VECTOR_SEGMENT_CACHE_MAX_BYTES_PER_FIELD,
}));

function markFdmCuboidUpload(name: string): string | null {
  const target = globalThis.performance;
  if (!target?.mark || !target?.measure) return null;

  const startMark = `${name}:start:${Date.now()}:${Math.random()}`;
  target.mark(startMark);
  return startMark;
}

function measureFdmCuboidUpload(name: string, startMark: string | null): void {
  const target = globalThis.performance;
  if (!startMark || !target?.mark || !target?.measure) return;

  const endMark = `${name}:end:${Date.now()}:${Math.random()}`;
  target.mark(endMark);
  try {
    target.measure(name, startMark, endMark);
  } catch {
    // Gracefully ignore measurement errors
  }
}

interface FdmInspectProjectionFallbackInput {
  camera: Camera;
  instanceOrdinals?: Uint32Array | null;
  model: FdmCuboidInstanceModel;
  pointerX: number;
  pointerY: number;
  projected: Vector3;
  rectHeight: number;
  rectWidth: number;
}

function resolveProjectedFdmInspectHit({
  camera,
  model,
  pointerX,
  pointerY,
  projected,
  rectHeight,
  rectWidth,
  instanceOrdinals,
}: FdmInspectProjectionFallbackInput): {
  instanceId: number;
  worldPosition: [number, number, number];
} | null {
  const renderCount = instanceOrdinals?.length ?? model.count;
  if (renderCount > FDM_INSPECT_PROJECTION_FALLBACK_LIMIT) return null;

  const maxDistanceSq =
    FDM_INSPECT_PROJECTION_HIT_RADIUS_PX *
    FDM_INSPECT_PROJECTION_HIT_RADIUS_PX;
  let bestDistanceSq = maxDistanceSq;
  let bestInstanceId = -1;

  for (let instanceId = 0; instanceId < renderCount; instanceId += 1) {
    const sourceInstance = resolveFdmCuboidSourceInstanceOrdinal(
      instanceId,
      instanceOrdinals,
      model.count,
    );
    if (sourceInstance === null) continue;
    const offset = sourceInstance * 3;
    const worldX = model.centers[offset] ?? 0;
    const worldY = model.centers[offset + 1] ?? 0;
    const worldZ = model.centers[offset + 2] ?? 0;

    projected.set(worldX, worldY, worldZ).project(camera);
    if (projected.z < -1 || projected.z > 1) continue;

    const screenX = (projected.x * 0.5 + 0.5) * rectWidth;
    const screenY = (-projected.y * 0.5 + 0.5) * rectHeight;
    const dx = screenX - pointerX;
    const dy = screenY - pointerY;
    const distanceSq = dx * dx + dy * dy;
    if (distanceSq >= bestDistanceSq) continue;

    bestDistanceSq = distanceSq;
    bestInstanceId = instanceId;
  }

  if (bestInstanceId < 0) return null;

  const sourceInstance = resolveFdmCuboidSourceInstanceOrdinal(
    bestInstanceId,
    instanceOrdinals,
    model.count,
  );
  if (sourceInstance === null) return null;
  const offset = sourceInstance * 3;
  return {
    instanceId: bestInstanceId,
    worldPosition: [
      model.centers[offset] ?? 0,
      model.centers[offset + 1] ?? 0,
      model.centers[offset + 2] ?? 0,
    ],
  };
}

export function useFdmCuboidBuildResults(
  entries: readonly FdmCuboidAsyncBuildEntry[],
): ReadonlyMap<string, FdmCuboidBuildState> {
  const controller = useMemo(() => createFdmCuboidBatchBuildController(), []);
  const snapshot = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    () => EMPTY_FDM_CUBOID_BUILD_RESULTS,
  );

  useEffect(() => {
    controller.reconcile(entries);
  }, [controller, entries]);

  useEffect(() => {
    return () => controller.dispose();
  }, [controller]);

  return snapshot;
}

export function useFdmCuboidBuildResult({
  buildKey,
  cellSelection,
  domain,
  enabled,
  groupKey,
  maxVectorGlyphs,
  modelFieldVector,
  realizedRegionIds,
  revisionSummary,
  topologyKey,
  vectorAnchorMode,
  vectorField,
  vectorGeometryScope,
  liftThinSheetAboveSurface,
  vectorOnly,
  vectorScale,
  vectorSurfaceOffsetEnabled,
  vectorSurfaceOffsetScale,
  voxelFillRatio,
  voxelMagnitudeThreshold,
  voxelTopography,
}: FdmCuboidAsyncBuildInput): FdmCuboidBuildState | undefined {
  const store = useMemo(() => createFdmCuboidBuildStateController(), []);
  const request = useMemo<FdmCuboidBuildRequest | null>(
    () =>
      enabled && domain
        ? {
            cellSelection,
            domain,
            maxVectorGlyphs,
            modelFieldVector,
            realizedRegionIds: realizedRegionIds ?? null,
            vectorAnchorMode,
            vectorField,
            vectorGeometryScope: vectorGeometryScope ?? "full",
            liftThinSheetAboveSurface: liftThinSheetAboveSurface ?? false,
            vectorOnly: vectorOnly ?? null,
            vectorScale,
            vectorSurfaceOffsetEnabled: vectorSurfaceOffsetEnabled ?? false,
            vectorSurfaceOffsetScale: vectorSurfaceOffsetScale ?? 0,
            voxelFillRatio,
            voxelMagnitudeThreshold,
            voxelTopography,
          }
        : null,
    [
      cellSelection,
      domain,
      enabled,
      liftThinSheetAboveSurface,
      maxVectorGlyphs,
      modelFieldVector,
      realizedRegionIds,
      vectorAnchorMode,
      vectorField,
      vectorGeometryScope,
      vectorOnly,
      vectorScale,
      vectorSurfaceOffsetEnabled,
      vectorSurfaceOffsetScale,
      voxelFillRatio,
      voxelMagnitudeThreshold,
      voxelTopography,
    ],
  );
  const snapshot = useSyncExternalStore(
    store.subscribe,
    store.getSnapshot,
    () => EMPTY_FDM_CUBOID_BUILD_SNAPSHOT,
  );

  useEffect(() => {
    if (!request || !buildKey) {
      return;
    }

    if (topologyKey) {
      store.begin(buildKey, topologyKey);
    } else {
      store.begin(buildKey);
    }
    const abortController = new AbortController();
    void buildViewport3DFdmCuboidOffMainThread(request, {
      buildKey,
      groupKey: groupKey ?? undefined,
      latestWins: true,
      revisionSummary,
      signal: abortController.signal,
    })
      .then((result) => {
        if (abortController.signal.aborted) return;
        store.resolve(buildKey, result);
      })
      .catch((error: unknown) => {
        if (abortController.signal.aborted) return;
        store.reject(buildKey, error);
      });

    return () => {
      abortController.abort();
    };
  }, [buildKey, groupKey, request, revisionSummary, store, topologyKey]);

  if (!request) return undefined;
  return resolveFdmCuboidBuildState({
    currentBuildKey: buildKey,
    currentTopologyKey: topologyKey ?? null,
    snapshot,
  });
}

const FdmCuboidSurfacePass = memo(function FdmCuboidSurfacePass({
  adoptionRegistry,
  carrierId,
  colors,
  cutOpen = false,
  interactionPreviewAllowed,
  materialProfile,
  peelAlphaActive = false,
  peelApply = true,
  preparedInstances,
  fieldBufferId,
  onPointerMove,
  onPointerOut,
  nativeInspectHoverEnabled,
  renderSettings,
  renderPlan,
  sessionIdentity,
  surfaceColors,
  surfaceRef,
  tracker,
  trimApply = true,
  wireframeRef,
}: {
  adoptionRegistry?: Viewport3DRenderAdoptionRegistry;
  carrierId: string;
  colors: Viewport3DColors;
  cutOpen?: boolean;
  interactionPreviewAllowed: boolean;
  materialProfile: Viewport3DMaterialProfile;
  peelAlphaActive?: boolean;
  peelApply?: boolean;
  preparedInstances: FdmCuboidPreparedInstances;
  fieldBufferId: string | null;
  onPointerMove: (event: ThreeEvent<PointerEvent>) => void;
  onPointerOut: () => void;
  nativeInspectHoverEnabled: boolean;
  renderSettings: VisualizationTargetSettings;
  renderPlan: Viewport3DTargetRenderPlan;
  sessionIdentity?: SessionResourceIdentity | null;
  surfaceColors: ScalarColorBuffer | null;
  surfaceRef: RefObject<InstancedMesh | null>;
  tracker: Viewport3DResourceTracker;
  trimApply?: boolean;
  wireframeRef: RefObject<InstancedMesh | null>;
}) {
  const invalidate = useBatchedInvalidate();
  const { gl } = useThree();
  const geometry = useMemo(
    () => {
      const next = new BoxGeometry(1, 1, 1);
      // Keep the regular vertex-color channel neutral because instance colors
      // share the material's color path and must not gain an extra multiplier.
      const color = new Float32Array(next.getAttribute("position").count * 3);
      color.fill(1);
      next.setAttribute("color", new BufferAttribute(color, 3));
      return tracker.track("geometry", next);
    },
    [tracker],
  );
  const surfaceOpacity = renderPlan.surface.opacity;
  const effectivePolicyOpacity = peelAlphaActive
    ? Math.min(surfaceOpacity, 0.999)
    : surfaceOpacity;
  const surfacePolicy = resolveSurfacePolicy(effectivePolicyOpacity, {
    closedSolid: true,
    cutOpen,
  });
  const surfacePolicyFront = peelAlphaActive
    ? surfaceMaterialPolicyPropsFront(effectivePolicyOpacity)
    : surfaceMaterialPolicyPropsFront(surfaceOpacity);
  const renderCount = preparedInstances.count;
  const usesInstanceColors = fdmCuboidUsesInstanceColors(
    renderSettings,
    surfaceColors,
    renderCount,
  );
  const lastAdoptedSurfaceRef = useRef<{
    fieldBufferId: string | null;
    sessionIdentity: SessionResourceIdentity | null | undefined;
    scalarBuffer: ScalarColorBuffer;
  } | null>(null);
  const adoptionOwnerId = `fdm-cuboid-surface:${useId()}`;
  const recordSurfaceAdoption = useCallback(() => {
    if (!adoptionRegistry || !surfaceColors) return;
    const adoption = recordFdmCuboidSurfaceAdoption({
      carrierId,
      fieldBufferId,
      ownerId: adoptionOwnerId,
      registry: adoptionRegistry,
      sessionIdentity,
      scalarBuffer: surfaceColors,
    });
    lastAdoptedSurfaceRef.current =
      adoption.fieldBufferId && sessionIdentity &&
        adoptionRegistry.hasActiveAdoption({
          fieldBufferId: adoption.fieldBufferId,
          resourceKey: adoption.resourceKey,
          sessionEpoch: sessionIdentity.sessionEpoch,
          sessionId: sessionIdentity.sessionId,
        })
        ? {
            fieldBufferId,
            sessionIdentity,
            scalarBuffer: surfaceColors,
          }
        : null;
  }, [
    adoptionOwnerId,
    adoptionRegistry,
    carrierId,
    fieldBufferId,
    sessionIdentity,
    surfaceColors,
  ]);
  useEffect(() => {
    if (!adoptionRegistry) return;
    const unregister = adoptionRegistry.registerCarrierAdoptionReplay(carrierId, () => {
      const adopted = lastAdoptedSurfaceRef.current;
      if (!adopted) return;
      recordFdmCuboidSurfaceAdoption({
        carrierId,
        fieldBufferId: adopted.fieldBufferId,
        ownerId: adoptionOwnerId,
        registry: adoptionRegistry,
        sessionIdentity: adopted.sessionIdentity,
        scalarBuffer: adopted.scalarBuffer,
      });
    });
    return () => {
      unregister();
      const adopted = lastAdoptedSurfaceRef.current;
      if (!adopted) return;
      adoptionRegistry.clearAdoption(
        adoptionOwnerId,
        fdmCuboidSurfaceAdoptionIdentity({ ...adopted, carrierId }),
      );
    };
  }, [adoptionOwnerId, adoptionRegistry, carrierId]);
  useEffect(() => {
    if (usesInstanceColors || !adoptionRegistry) return;
    const adopted = lastAdoptedSurfaceRef.current;
    if (!adopted) return;
    adoptionRegistry.clearAdoption(
      adoptionOwnerId,
      fdmCuboidSurfaceAdoptionIdentity({ ...adopted, carrierId }),
    );
    lastAdoptedSurfaceRef.current = null;
  }, [adoptionOwnerId, adoptionRegistry, carrierId, usesInstanceColors]);
  const surfaceMaterialColor = surfaceMaterialColorFromSettings(
    renderSettings,
    colors.mesh,
    usesInstanceColors,
  );
  const surfaceMaterialPlan = resolveFdmCuboidSurfaceMaterialPlan(
    materialProfile,
    usesInstanceColors,
  );
  const materialMetalness = surfaceMaterialPlan.kind === "standard" ? surfaceMaterialPlan.metalness : undefined;
  const materialRoughness = surfaceMaterialPlan.kind === "standard" ? surfaceMaterialPlan.roughness : undefined;
  // Only parameters that change the shader program (material kind, vertex
  // colours, transparency/depth policy) create a new material. Colour,
  // opacity and PBR scalars are applied in place below, so dragging an
  // opacity slider no longer disposes the material and recompiles the
  // program on every tick (audit 2026-11-19).
  const surfacePolicyKey = JSON.stringify(
    surfaceMaterialPolicyProps(effectivePolicyOpacity, {
      closedSolid: true,
      cutOpen,
    }),
  );
  const surfacePolicyFrontKey = surfacePolicyFront
    ? JSON.stringify(surfacePolicyFront)
    : null;
  // The layout effect below writes colour, opacity and PBR scalars before
  // the first frame of a new material is drawn.
  const surfaceMaterial = useMemo(
    () => {
      const materialParameters = {
        toneMapped: surfaceMaterialPlan.toneMapped,
        vertexColors: surfaceMaterialPlan.vertexColors,
        ...(JSON.parse(surfacePolicyKey) as ReturnType<
          typeof surfaceMaterialPolicyProps
        >),
      };
      let next: MeshBasicMaterial | MeshLambertMaterial | MeshStandardMaterial;
      if (surfaceMaterialPlan.kind === "standard") {
        next = new MeshStandardMaterial(materialParameters);
      } else if (surfaceMaterialPlan.kind === "lambert") {
        next = new MeshLambertMaterial(materialParameters);
      } else {
        next = new MeshBasicMaterial(materialParameters);
      }
      applyViewport3DTrimShaderPatch(next);
      return tracker.track("material", next);
    },
    [
      surfaceMaterialPlan.kind,
      surfaceMaterialPlan.toneMapped,
      surfaceMaterialPlan.vertexColors,
      surfacePolicyKey,
      tracker,
    ],
  );
  const surfaceMaterialFront = useMemo(
    () => {
      if (!surfacePolicyFrontKey) return null;
      const materialParameters = {
        toneMapped: surfaceMaterialPlan.toneMapped,
        vertexColors: surfaceMaterialPlan.vertexColors,
        ...(JSON.parse(surfacePolicyFrontKey) as ReturnType<
          typeof surfaceMaterialPolicyProps
        >),
      };
      let next: MeshBasicMaterial | MeshLambertMaterial | MeshStandardMaterial;
      if (surfaceMaterialPlan.kind === "standard") {
        next = new MeshStandardMaterial(materialParameters);
      } else if (surfaceMaterialPlan.kind === "lambert") {
        next = new MeshLambertMaterial(materialParameters);
      } else {
        next = new MeshBasicMaterial(materialParameters);
      }
      applyViewport3DTrimShaderPatch(next);
      return tracker.track("material", next);
    },
    [
      surfaceMaterialPlan.kind,
      surfaceMaterialPlan.toneMapped,
      surfaceMaterialPlan.vertexColors,
      surfacePolicyFrontKey,
      tracker,
    ],
  );
  const surfaceFrontRef = useRef<InstancedMesh>(null);
  const surfaceMaterialRef = useRef<
    MeshBasicMaterial | MeshLambertMaterial | MeshStandardMaterial
  >(null);
  const surfaceMaterialFrontRef = useRef<
    MeshBasicMaterial | MeshLambertMaterial | MeshStandardMaterial
  >(null);
  // Runs after the <primitive> ref is attached and before the frame is drawn.
  useLayoutEffect(() => {
    const syncMaterial = (
      material: MeshBasicMaterial | MeshLambertMaterial | MeshStandardMaterial | null,
    ) => {
      if (!material) return;
      material.color.set(surfaceMaterialColor);
      material.opacity = surfaceOpacity;
      if (material instanceof MeshStandardMaterial) {
        if (materialMetalness !== undefined) material.metalness = materialMetalness;
        if (materialRoughness !== undefined) material.roughness = materialRoughness;
      }
      syncViewport3DMaterialTrimGate(material, { peelApply, trimApply });
    };
    syncMaterial(surfaceMaterialRef.current);
    syncMaterial(surfaceMaterialFrontRef.current);
    invalidate();
  }, [
    invalidate,
    materialMetalness,
    materialRoughness,
    peelApply,
    renderPlan.surface.visible,
    surfaceMaterial,
    surfaceMaterialFront,
    surfaceMaterialColor,
    surfaceOpacity,
    trimApply,
  ]);
  const wireframePolicy = RENDER_POLICIES.featureEdges;
  const wireframeColor = wireframeColorFromSettings(renderSettings, colors.wire);
  const wireframeOpacity = renderPlan.wireframe.opacity;
  const wireframeMaterial = useMemo(
    () => {
      const next = new MeshBasicMaterial({
        transparent: wireframePolicy.transparent,
        depthWrite: wireframePolicy.depthWrite,
        depthTest: wireframePolicy.depthTest,
        polygonOffset: true,
        polygonOffsetFactor: -2,
        polygonOffsetUnits: -2,
        side: wireframePolicy.side,
        wireframe: true,
      });
      applyViewport3DTrimShaderPatch(next);
      return tracker.track("material", next);
    },
    [tracker, wireframePolicy],
  );
  const wireframeMaterialRef = useRef<MeshBasicMaterial>(null);
  useLayoutEffect(() => {
    const material = wireframeMaterialRef.current;
    if (!material) return;
    material.color.set(wireframeColor);
    material.opacity = wireframeOpacity;
    syncViewport3DMaterialTrimGate(material, { peelApply, trimApply });
    invalidate();
  }, [
    invalidate,
    peelApply,
    renderPlan.wireframe.visible,
    trimApply,
    wireframeColor,
    wireframeMaterial,
    wireframeOpacity,
  ]);
  useEffect(() => () => tracker.release("geometry", geometry), [geometry, tracker]);
  useEffect(
    () => () => tracker.release("material", surfaceMaterial),
    [surfaceMaterial, tracker],
  );
  useEffect(
    () => () => tracker.release("material", surfaceMaterialFront),
    [surfaceMaterialFront, tracker],
  );
  useEffect(
    () => () => tracker.release("material", wireframeMaterial),
    [wireframeMaterial, tracker],
  );

  const uploadedSurfaceMeshRef = useRef<InstancedMesh | null>(null);
  const uploadedSurfaceFrontMeshRef = useRef<InstancedMesh | null>(null);
  const uploadedWireframeMeshRef = useRef<InstancedMesh | null>(null);
  const surfaceMatrixRevisionRef = useRef<string | null>(null);
  const surfaceFrontMatrixRevisionRef = useRef<string | null>(null);
  const wireframeMatrixRevisionRef = useRef<string | null>(null);
  const colorRevisionRef = useRef<string | null>(null);
  const frontColorRevisionRef = useRef<string | null>(null);
  const uploadPreparedCarriers = useCallback(() => {
    const surface = surfaceRef.current;
    const surfaceFront = surfaceFrontRef.current;
    const wireframe = wireframeRef.current;
    if (!surface || !wireframe) return;
    if (uploadedSurfaceMeshRef.current !== surface) {
      uploadedSurfaceMeshRef.current = surface;
      surfaceMatrixRevisionRef.current = null;
      colorRevisionRef.current = null;
    }
    if (uploadedSurfaceFrontMeshRef.current !== surfaceFront) {
      uploadedSurfaceFrontMeshRef.current = surfaceFront;
      surfaceFrontMatrixRevisionRef.current = null;
      frontColorRevisionRef.current = null;
    }
    if (uploadedWireframeMeshRef.current !== wireframe) {
      uploadedWireframeMeshRef.current = wireframe;
      wireframeMatrixRevisionRef.current = null;
    }
    const matrixChanged =
      surfaceMatrixRevisionRef.current !== preparedInstances.contentRevision ||
      (surfaceFront !== null &&
        surfaceFrontMatrixRevisionRef.current !== preparedInstances.contentRevision) ||
      wireframeMatrixRevisionRef.current !== preparedInstances.contentRevision;
    const startMark = matrixChanged
      ? markFdmCuboidUpload("fullmag.viewport3d.uploadFdmCuboidMatrices")
      : null;
    surfaceMatrixRevisionRef.current = uploadFdmCuboidAttribute(
      surface.instanceMatrix,
      preparedInstances.matrices,
      preparedInstances.contentRevision,
      surfaceMatrixRevisionRef.current,
    );
    if (surfaceFront) {
      surfaceFrontMatrixRevisionRef.current = uploadFdmCuboidAttribute(
        surfaceFront.instanceMatrix,
        preparedInstances.matrices,
        preparedInstances.contentRevision,
        surfaceFrontMatrixRevisionRef.current,
      );
      surfaceFront.count = preparedInstances.count;
    }
    wireframeMatrixRevisionRef.current = uploadFdmCuboidAttribute(
      wireframe.instanceMatrix,
      preparedInstances.matrices,
      preparedInstances.contentRevision,
      wireframeMatrixRevisionRef.current,
    );
    surface.count = preparedInstances.count;
    wireframe.count = preparedInstances.count;
    if (matrixChanged) {
      measureFdmCuboidUpload(
        "fullmag.viewport3d.uploadFdmCuboidMatrices",
        startMark,
      );
    }

    let colorChanged = false;
    // Instance colors are enabled by Three.js independently of vertexColors.
    // Drop the previous quantity's attribute when no compatible buffer exists.
    if (!usesInstanceColors && surface.instanceColor !== null) {
      disposeFdmCuboidInstanceColorBeforeReplace(surface, null);
      surface.instanceColor = null;
      colorRevisionRef.current = null;
      const mountedSurfaceMaterial = surface.material;
      if (
        mountedSurfaceMaterial === surfaceMaterial &&
        (mountedSurfaceMaterial instanceof MeshBasicMaterial ||
          mountedSurfaceMaterial instanceof MeshLambertMaterial ||
          mountedSurfaceMaterial instanceof MeshStandardMaterial)
      ) {
        mountedSurfaceMaterial.needsUpdate = true;
      }
      colorChanged = true;
    }
    if (!usesInstanceColors && surfaceFront && surfaceFront.instanceColor !== null) {
      disposeFdmCuboidInstanceColorBeforeReplace(surfaceFront, null);
      surfaceFront.instanceColor = null;
      frontColorRevisionRef.current = null;
      const mountedFrontMaterial = surfaceFront.material;
      if (
        mountedFrontMaterial === surfaceMaterialFront &&
        (mountedFrontMaterial instanceof MeshBasicMaterial ||
          mountedFrontMaterial instanceof MeshLambertMaterial ||
          mountedFrontMaterial instanceof MeshStandardMaterial)
      ) {
        mountedFrontMaterial.needsUpdate = true;
      }
      colorChanged = true;
    }
    if (usesInstanceColors && surfaceColors) {
      const colorRevision = resolveFdmCuboidColorUploadRevision(
        preparedInstances,
        surfaceColors,
      );
      if (
        !surface.instanceColor ||
        surface.instanceColor.array.length !== surfaceColors.colors.length
      ) {
        const nextInstanceColor = new InstancedBufferAttribute(
          new Float32Array(surfaceColors.colors.length),
          3,
        );
        disposeFdmCuboidInstanceColorBeforeReplace(
          surface,
          nextInstanceColor,
        );
        surface.instanceColor = nextInstanceColor;
        colorRevisionRef.current = null;
      }
      colorChanged = colorRevisionRef.current !== colorRevision;
      const colorStartMark = colorChanged
        ? markFdmCuboidUpload("fullmag.viewport3d.uploadFdmCuboidColors")
        : null;
      colorRevisionRef.current = uploadFdmCuboidAttribute(
        surface.instanceColor,
        surfaceColors.colors,
        colorRevision,
        colorRevisionRef.current,
      );
      if (surfaceFront) {
        if (
          !surfaceFront.instanceColor ||
          surfaceFront.instanceColor.array.length !== surfaceColors.colors.length
        ) {
          const nextFrontColor = new InstancedBufferAttribute(
            new Float32Array(surfaceColors.colors.length),
            3,
          );
          disposeFdmCuboidInstanceColorBeforeReplace(
            surfaceFront,
            nextFrontColor,
          );
          surfaceFront.instanceColor = nextFrontColor;
          frontColorRevisionRef.current = null;
        }
        frontColorRevisionRef.current = uploadFdmCuboidAttribute(
          surfaceFront.instanceColor,
          surfaceColors.colors,
          colorRevision,
          frontColorRevisionRef.current,
        );
      }
      if (colorChanged) {
        measureFdmCuboidUpload(
          "fullmag.viewport3d.uploadFdmCuboidColors",
          colorStartMark,
        );
      }
      const previousAdoption = lastAdoptedSurfaceRef.current;
      const adoptionIdentityChanged =
        previousAdoption?.fieldBufferId !== fieldBufferId ||
        previousAdoption?.scalarBuffer !== surfaceColors ||
        previousAdoption?.sessionIdentity?.sessionEpoch !==
          sessionIdentity?.sessionEpoch ||
        previousAdoption?.sessionIdentity?.requestScopeEpoch !==
          sessionIdentity?.requestScopeEpoch ||
        previousAdoption?.sessionIdentity?.sessionId !== sessionIdentity?.sessionId;
      if (colorChanged || adoptionIdentityChanged) {
        recordSurfaceAdoption();
      }
    }
    if (matrixChanged || colorChanged) {
      tracker.recordDirtyFrame("fdm-cuboids");
      invalidate();
    }
  }, [
    invalidate,
    preparedInstances,
    recordSurfaceAdoption,
    surfaceMaterial,
    surfaceMaterialFront,
    fieldBufferId,
    sessionIdentity,
    surfaceColors,
    surfaceRef,
    tracker,
    usesInstanceColors,
    wireframeRef,
  ]);
  const uploadPreparedCarriersAfterContextRestore = useEffectEvent(() => {
    uploadPreparedCarriers();
  });
  useEffect(() => {
    uploadPreparedCarriers();
  }, [uploadPreparedCarriers]);
  useEffect(() => {
    const canvas = gl.domElement;
    const invalidateUploadedRevisions = () => {
      surfaceMatrixRevisionRef.current = null;
      surfaceFrontMatrixRevisionRef.current = null;
      wireframeMatrixRevisionRef.current = null;
      colorRevisionRef.current = null;
      frontColorRevisionRef.current = null;
    };
    const handleContextLost = (event: Event) => {
      handleFdmCuboidContextLost(event, invalidateUploadedRevisions);
    };
    const restore = () => {
      surfaceMatrixRevisionRef.current = null;
      surfaceFrontMatrixRevisionRef.current = null;
      wireframeMatrixRevisionRef.current = null;
      colorRevisionRef.current = null;
      frontColorRevisionRef.current = null;
      uploadPreparedCarriersAfterContextRestore();
    };
    canvas.addEventListener("webglcontextlost", handleContextLost);
    canvas.addEventListener("webglcontextrestored", restore);
    return () => {
      canvas.removeEventListener("webglcontextlost", handleContextLost);
      canvas.removeEventListener("webglcontextrestored", restore);
    };
  }, [gl]);

  return (
    <>
      <instancedMesh
        args={[geometry, undefined, renderCount]}
        castShadow={surfaceMaterialPlan.castShadow}
        frustumCulled={false}
        onPointerMove={nativeInspectHoverEnabled && renderPlan.surface.visible ? onPointerMove : undefined}
        onPointerOut={nativeInspectHoverEnabled && renderPlan.surface.visible ? onPointerOut : undefined}
        receiveShadow={surfaceMaterialPlan.receiveShadow}
        ref={surfaceRef}
        renderOrder={surfacePolicy.renderOrder}
        visible={renderPlan.surface.visible}
      >
        <primitive
          ref={surfaceMaterialRef}
          attach="material"
          object={surfaceMaterial}
        />
      </instancedMesh>
      {surfaceMaterialFront ? (
        <instancedMesh
          args={[geometry, undefined, renderCount]}
          castShadow={surfaceMaterialPlan.castShadow}
          frustumCulled={false}
          receiveShadow={surfaceMaterialPlan.receiveShadow}
          ref={surfaceFrontRef}
          renderOrder={RENDER_POLICIES.contextSurfaceFront.renderOrder}
          visible={renderPlan.surface.visible}
        >
          <primitive
            ref={surfaceMaterialFrontRef}
            attach="material"
            object={surfaceMaterialFront}
          />
        </instancedMesh>
      ) : null}
      <instancedMesh
        args={[geometry, undefined, renderCount]}
        frustumCulled={false}
        onPointerMove={nativeInspectHoverEnabled && renderPlan.wireframe.visible ? onPointerMove : undefined}
        onPointerOut={nativeInspectHoverEnabled && renderPlan.wireframe.visible ? onPointerOut : undefined}
        ref={wireframeRef}
        renderOrder={wireframePolicy.renderOrder}
        visible={renderPlan.wireframe.visible}
      >
        <primitive
          ref={wireframeMaterialRef}
          attach="material"
          object={wireframeMaterial}
        />
      </instancedMesh>
      <FdmCuboidWireframePreview
        allowed={interactionPreviewAllowed}
        fullRef={wireframeRef}
        geometry={geometry}
        material={wireframeMaterial}
        matrices={preparedInstances.matrices}
        renderCount={renderCount}
        renderOrder={wireframePolicy.renderOrder}
        visible={renderPlan.wireframe.visible}
      />
    </>
  );
});

const FdmCuboidPointsPass = memo(function FdmCuboidPointsPass({
  colors,
  instanceOrdinals,
  mechanicalDisplacementField,
  mechanicalWarpScale = 0,
  model,
  peelApply = true,
  renderSettings,
  opacity,
  tracker,
  trimApply = true,
}: {
  colors: Viewport3DColors;
  instanceOrdinals?: Uint32Array | null;
  mechanicalDisplacementField?: MechanicalDisplacementCarrier | DecodedFieldVector | null;
  mechanicalWarpScale?: number;
  model: FdmCuboidInstanceModel;
  peelApply?: boolean;
  renderSettings: VisualizationTargetSettings;
  opacity: number;
  tracker: Viewport3DResourceTracker;
  trimApply?: boolean;
}) {
  const attachPointsTrimMaterial = useCallback(
    (material: Material | null) => {
      if (!material) return;
      applyViewport3DTrimShaderPatch(material, { peelApply, trimApply });
    },
    [peelApply, trimApply],
  );
  const displacementRevision =
    mechanicalWarpScale > 0 && mechanicalDisplacementField
      ? resolveMechanicalDisplacementRevisionToken(mechanicalDisplacementField)
      : "none";
  const geometry = useMemo(() => {
    void displacementRevision;
    const positions = buildWarpedFdmPointPositions({
      model,
      geometryScope: renderSettings.geometryScope,
      instanceOrdinals,
      displacementField: mechanicalDisplacementField,
      warpScale: mechanicalWarpScale,
    });
    if (!positions) return null;
    return tracker.track(
      "geometry",
      new BufferGeometry().setAttribute(
        "position",
        new BufferAttribute(positions, 3),
      ),
    );
  }, [
    displacementRevision,
    instanceOrdinals,
    mechanicalDisplacementField,
    mechanicalWarpScale,
    model,
    renderSettings.geometryScope,
    tracker,
  ]);
  useEffect(
    () => () => tracker.release("geometry", geometry),
    [geometry, tracker],
  );
  if (!geometry) return null;
  return (
    <points
      geometry={geometry}
      renderOrder={RENDER_POLICIES.points.renderOrder}
    >
      <pointsMaterial
        ref={attachPointsTrimMaterial}
        color={pointColorFromSettings(renderSettings, colors.wire)}
        opacity={opacity}
        sizeAttenuation={false}
        size={3}
        {...materialPolicyProps("points")}
      />
    </points>
  );
});

function FdmCuboidWireframePreview({
  allowed,
  fullRef,
  geometry,
  material,
  matrices,
  renderCount,
  renderOrder,
  visible,
}: {
  allowed: boolean;
  fullRef: RefObject<InstancedMesh | null>;
  geometry: BufferGeometry;
  material: MeshBasicMaterial;
  matrices: Float32Array;
  renderCount: number;
  renderOrder: number;
  visible: boolean;
}) {
  const preview = useContext(Viewport3DMeshPreviewContext);
  const previewRef = useRef<InstancedMesh>(null);
  const invalidate = useBatchedInvalidate("fdm-cuboids");
  const hasPreview = allowed && preview?.enabled === true &&
    visible && renderCount > VIEWPORT_3D_INTERACTION_WIREFRAME_CELLS;

  useLayoutEffect(() => {
    const mesh = previewRef.current;
    if (!mesh || !hasPreview) return;
    sampleViewport3DWireframeMatrices(matrices, mesh.instanceMatrix.array as Float32Array);
    mesh.instanceMatrix.needsUpdate = true;
    invalidate();
  }, [hasPreview, invalidate, matrices]);

  useFrame(() => {
    const full = fullRef.current;
    const sampled = previewRef.current;
    const simplified = sampled !== null && preview?.simplified.current === true;
    if (full) full.visible = visible && !simplified;
    if (sampled) sampled.visible = simplified;
  });

  return hasPreview ? (
    <instancedMesh
      args={[undefined, undefined, VIEWPORT_3D_INTERACTION_WIREFRAME_CELLS]}
      frustumCulled={false}
      geometry={geometry}
      material={material}
      raycast={() => undefined}
      ref={previewRef}
      renderOrder={renderOrder}
      visible={false}
    />
  ) : null;
}

export const FdmCuboidLayer = memo(function FdmCuboidLayer({
  adoptionRegistry,
  carrierId = "fdm-domain",
  colors,
  cutOpen = false,
  materialProfile,
  peelAlphaActive = false,
  peelApply = true,
  onSelectDomain,
  onSelectTarget,
  onSelectFdmCell,
  onSelectRegion,
  regionOverlays,
  settings,
  sessionIdentity,
  selectedObjectId,
  selectedRegionId,
  surfaceColors,
  tracker,
  vectorColorMode,
  vectorStyle,
  fieldVector,
  mechanicalDisplacementField,
  geometryScopeInstanceOrdinals,
  vectorGlyphColors,
  vectorBuildReference,
  instanceModel,
  instanceOrdinals,
  inspectEnabled,
  inspectQuantityId,
  onInspectClear,
  onInspectSample,
  trimApply = true,
  vectorSegments,
}: {
  adoptionRegistry?: Viewport3DRenderAdoptionRegistry;
  carrierId?: string;
  colors: Viewport3DColors;
  cutOpen?: boolean;
  peelAlphaActive?: boolean;
  peelApply?: boolean;
  trimApply?: boolean;
  fieldVector: DecodedFieldVector | null | undefined;
  mechanicalDisplacementField?: MechanicalDisplacementCarrier | DecodedFieldVector | null;
  geometryScopeInstanceOrdinals?: Uint32Array | null;
  vectorGlyphColors?: Float32Array | null;
  vectorBuildReference?: Viewport3DVectorBuildReference | null;
  instanceModel?: FdmCuboidInstanceModel | null;
  instanceOrdinals?: Uint32Array | null;
  inspectEnabled: boolean;
  inspectQuantityId: string;
  materialProfile: Viewport3DMaterialProfile;
  onInspectClear?: () => void;
  onInspectSample?: (
    sample: Viewport3DInspectSample,
    screenPosition: Viewport3DInspectScreenPosition,
  ) => void;
  onSelectDomain: () => void;
  /** Target-aware selection for a target-partitioned FDM render view. */
  onSelectTarget?: () => void;
  /** Optional identity-gated cell selection; absent means fail closed. */
  onSelectFdmCell?: (instanceId: number) => void;
  onSelectRegion?: (selection: RegionOverlaySelection) => void;
  regionOverlays?: readonly RegionOverlayInput[];
  selectedObjectId?: string | null;
  selectedRegionId?: string | null;
  settings: VisualizationTargetSettings;
  sessionIdentity?: SessionResourceIdentity | null;
  surfaceColors: ScalarColorBuffer | null;
  tracker: Viewport3DResourceTracker;
  vectorColorMode: string;
  vectorSegments: Float32Array | null;
  vectorStyle: VectorFieldLayerVectorStyle;
}) {
  const surfaceRef = useRef<InstancedMesh>(null);
  const wireframeRef = useRef<InstancedMesh>(null);
  const inspectTargetId = carrierId?.startsWith("object:") || carrierId?.startsWith("region:")
    ? carrierId
    : undefined;
  const { camera, gl } = useThree();
  const inspectRaycastState = useMemo(
    () => ({
      pointer: new Vector2(),
      projected: new Vector3(),
      raycaster: new Raycaster(),
    }),
    [],
  );
  const inspectFrameRef = useRef(0);
  const r3fInspectHitFrameRef = useRef(0);
  const renderSettings = settings;
  const geometryScopeOrdinals = resolveFdmCuboidGeometryScopeInstanceOrdinals(
    renderSettings.geometryScope,
    instanceOrdinals,
    geometryScopeInstanceOrdinals,
  );
  const targetRenderPlan = resolveViewport3DTargetRenderPlan(
    renderSettings,
    materialProfile,
  );
  const passPlan = resolveFdmCuboidPassPlan(renderSettings);
  const regionPickModels = useMemo(
    () =>
      buildRegionOverlayModels(regionOverlays ?? [], {
        selectedObjectId,
        selectedRegionId,
      }),
    [regionOverlays, selectedObjectId, selectedRegionId],
  );
  const model = instanceModel ?? null;
  const mechanicalWarpScale = useViewport3DCommandState().widgets.mechanicalWarpScale;
  const isAirboxCarrier =
    isVisualizationAirboxId(carrierId) ||
    carrierId === "fdm-universe-outside-support" ||
    fieldVector?.scopeKind === "airbox";
  const resolvedMechanicalDisplacementField =
    !isAirboxCarrier && mechanicalWarpScale > 0
      ? mechanicalDisplacementField && mechanicalDisplacementField.nComp === 3
        ? mechanicalDisplacementField
        : fieldVector?.quantityId === "u" && fieldVector.nComp === 3
          ? fieldVector
          : null
      : null;
  const preparedInstances = useMemo(
    () =>
      model
        ? prepareFdmCuboidInstanceMatrices(
            model,
            geometryScopeOrdinals,
            carrierId,
            resolvedMechanicalDisplacementField
              ? {
                  displacementField: resolvedMechanicalDisplacementField,
                  warpScale: mechanicalWarpScale,
                }
              : undefined,
          )
        : null,
    [
      carrierId,
      geometryScopeOrdinals,
      mechanicalWarpScale,
      model,
      resolvedMechanicalDisplacementField,
    ],
  );
  const stationaryInspectHoverEnabled =
    inspectEnabled &&
    shouldUseStationaryFdmCuboidInspectHover(preparedInstances?.count ?? 0);
  const pickInspectGrid = useMemo(
    () => stationaryInspectHoverEnabled && model?.pickingGrid && preparedInstances
      ? createFdmCuboidGridPicker(model.pickingGrid, model.gridShape, preparedInstances.cellIndices)
      : null,
    [model, preparedInstances, stationaryInspectHoverEnabled],
  );
  const nativeInspectHoverEnabled = shouldAttachFdmCuboidNativeInspectHover({
    inspectEnabled,
    instanceCount: preparedInstances?.count ?? 0,
  });
  const rawInspectListenerEnabled = shouldAttachFdmCuboidInspectListener({
    inspectEnabled,
    prepared: Boolean(preparedInstances),
    surfaceVisible: targetRenderPlan.surface.visible,
    targetVisible: renderSettings.visible,
    wireframeVisible: targetRenderPlan.wireframe.visible,
  });
  const clearInspectPointerSample = useEffectEvent(() => {
    onInspectClear?.();
  });
  const processInspectPointerMove = useEffectEvent(
    (event: PointerEvent, rect: DOMRect) => {
      if (!model || !preparedInstances || rect.width <= 0 || rect.height <= 0) {
        return;
      }

      inspectRaycastState.pointer.set(
        ((event.clientX - rect.left) / rect.width) * 2 - 1,
        -((event.clientY - rect.top) / rect.height) * 2 + 1,
      );
      inspectRaycastState.raycaster.setFromCamera(
        inspectRaycastState.pointer,
        camera,
      );

      const targets = visibleFdmCuboidInspectTargets([
        surfaceRef.current,
        wireframeRef.current,
      ]);
      const pointerX = event.clientX - rect.left;
      const pointerY = event.clientY - rect.top;
      const hit = pickInspectGrid
        ? pickInspectGrid(inspectRaycastState.raycaster, targets)
        : inspectRaycastState.raycaster
            .intersectObjects(targets, false)
            .find((intersection) => typeof intersection.instanceId === "number");

      const fallbackHit = hit
        ? null
        : resolveProjectedFdmInspectHit({
            camera,
            model,
            instanceOrdinals: preparedInstances.ordinals,
            pointerX,
            pointerY,
            projected: inspectRaycastState.projected,
            rectHeight: rect.height,
            rectWidth: rect.width,
          });
      const instanceId = hit?.instanceId ?? fallbackHit?.instanceId;
      const worldPosition: [number, number, number] | null = hit
        ? [hit.point.x, hit.point.y, hit.point.z]
        : (fallbackHit?.worldPosition ?? null);

      if (typeof instanceId !== "number" || !worldPosition) {
        onInspectClear?.();
        return;
      }
      const sourceInstance = resolveFdmCuboidPreparedSourceOrdinal(
        preparedInstances,
        instanceId,
      );
      if (sourceInstance === null) {
        onInspectClear?.();
        return;
      }

      onInspectSample?.(
        buildViewport3DFdmInspectSample({
          fieldVector,
          instanceId: sourceInstance,
          model,
          quantityId: inspectQuantityId,
          targetId: inspectTargetId,
          worldPosition,
        }),
        {
          x: pointerX,
          y: pointerY,
        },
      );
    },
  );
  useEffect(() => {
    if (!rawInspectListenerEnabled || !model || !preparedInstances) {
      return undefined;
    }

    const canvas = gl.domElement;
    let cachedRect = canvas.getBoundingClientRect();
    let pendingEvent: PointerEvent | null = null;
    let pendingFrame = 0;
    let rafId: number | null = null;
    const resizeObserver = new ResizeObserver(() => {
      cachedRect = canvas.getBoundingClientRect();
    });

    let stationaryHoverNeedsClear = false;
    const stationaryHover = stationaryInspectHoverEnabled
      ? createFdmCuboidInspectHoverDebouncer<PointerEvent>((event) => {
          processInspectPointerMove(event, cachedRect);
          stationaryHoverNeedsClear = false;
        })
      : null;
    const clearForStationaryMotion = () => {
      if (stationaryHoverNeedsClear) return;
      stationaryHoverNeedsClear = true;
      clearInspectPointerSample();
    };
    const cancelPendingInspectWork = () => {
      pendingEvent = null;
      stationaryHover?.cancel();
      if (rafId !== null) {
        cancelAnimationFrame(rafId);
        rafId = null;
      }
    };
    const handleInspectPointerDown = () => {
      cancelPendingInspectWork();
    };
    const handleInspectPointerMove = (event: PointerEvent) => {
      if (event.buttons !== 0) {
        cancelPendingInspectWork();
        if (stationaryHover) clearForStationaryMotion();
        return;
      }
      if (stationaryHover) {
        clearForStationaryMotion();
        stationaryHover.schedule(event);
        return;
      }

      pendingEvent = event;
      inspectFrameRef.current += 1;
      pendingFrame = inspectFrameRef.current;
      if (rafId !== null) return;

      rafId = requestAnimationFrame(() => {
        rafId = null;
        const eventToProcess = pendingEvent;
        const eventFrame = pendingFrame;
        pendingEvent = null;
        if (!eventToProcess) return;
        if (r3fInspectHitFrameRef.current === eventFrame) return;
        processInspectPointerMove(eventToProcess, cachedRect);
      });
    };
    const handleInspectPointerLeave = () => {
      cancelPendingInspectWork();
      stationaryHoverNeedsClear = false;
      clearInspectPointerSample();
    };

    resizeObserver.observe(canvas);
    canvas.addEventListener("pointermove", handleInspectPointerMove, {
      passive: true,
    });
    canvas.addEventListener("pointerdown", handleInspectPointerDown, {
      passive: true,
    });
    canvas.addEventListener("pointerleave", handleInspectPointerLeave, {
      passive: true,
    });
    return () => {
      canvas.removeEventListener("pointermove", handleInspectPointerMove);
      canvas.removeEventListener("pointerdown", handleInspectPointerDown);
      canvas.removeEventListener("pointerleave", handleInspectPointerLeave);
      resizeObserver.disconnect();
      cancelPendingInspectWork();
    };
  }, [
    camera,
    gl,
    inspectQuantityId,
    inspectRaycastState,
    model,
    preparedInstances,
    rawInspectListenerEnabled,
    stationaryInspectHoverEnabled,
  ]);

  const handlePointerMove = useCallback((event: ThreeEvent<PointerEvent>) => {
    if (!inspectEnabled || !model || !preparedInstances) return;
    event.stopPropagation();
    r3fInspectHitFrameRef.current = inspectFrameRef.current;
    onInspectSample?.(
      buildViewport3DFdmInspectSample({
        fieldVector,
        instanceId:
          typeof event.instanceId === "number"
            ? resolveFdmCuboidPreparedSourceOrdinal(
                preparedInstances,
                event.instanceId,
              )
            : null,
        model,
        quantityId: inspectQuantityId,
        targetId: inspectTargetId,
        worldPosition: [event.point.x, event.point.y, event.point.z],
      }),
      {
        x: event.nativeEvent.offsetX,
        y: event.nativeEvent.offsetY,
      },
    );
  }, [fieldVector, inspectEnabled, inspectQuantityId, inspectTargetId, model, onInspectSample, preparedInstances]);
  const handlePointerOut = useCallback(() => {
    if (!inspectEnabled) return;
    onInspectClear?.();
  }, [inspectEnabled, onInspectClear]);

  if (!renderSettings.visible || !passPlan.needsCellModel) {
    return null;
  }

  const vectorsEnabled = viewport3DVectorLayersEnabledFromBrowserConfig();
  const vectorPass =
    vectorsEnabled && passPlan.needsVectors ? (
      <VectorFieldLayer
        adoptionRegistry={adoptionRegistry}
        buildReference={vectorBuildReference}
        carrierId={carrierId}
        colors={colors}
        colorMode={vectorColorModeFromSettings(renderSettings, vectorColorMode)}
        glyphColorsOverride={vectorGlyphColors}
        materialProfile={materialProfile.glyphs}
        opacity={targetRenderPlan.vectors.opacity}
        peelAlphaActive={peelAlphaActive}
        peelApply={peelApply}
        sessionIdentity={sessionIdentity}
        renderOnTop={false}
        fieldBufferId={
          fieldVector
            ? `decoded:${fieldVector.quantityId}:${fieldVector.pointCount}:${fieldVector.values.byteLength}`
            : null
        }
        segments={vectorSegments}
        style={vectorStyleFromSettings(renderSettings, vectorStyle)}
        tracker={tracker}
        trimApply={trimApply}
      />
    ) : null;

  if (!model || !preparedInstances) {
    return fdmCuboidVectorPassCanRenderWithoutCellModel({
      targetVisible: renderSettings.visible,
      vectorsEnabled,
      vectorsVisible: passPlan.needsVectors,
      vectorSegments,
    })
      ? vectorPass
      : null;
  }

  const handlePointerDown = (event: ThreeEvent<PointerEvent>) => {
    if (eventIntersectsRegionOverlay(event)) return;
    const pickedRegion = pickRegionOverlayFromRay(event.ray, regionPickModels);
    if (pickedRegion) {
      event.stopPropagation();
      onSelectRegion?.(pickedRegion);
      return;
    }
    if (Number.isInteger(event.instanceId) && onSelectFdmCell) {
      const sourceInstance = resolveFdmCuboidPreparedSourceOrdinal(
        preparedInstances,
        event.instanceId as number,
      );
      if (sourceInstance === null) return;
      event.stopPropagation();
      onSelectFdmCell(sourceInstance);
      return;
    }
    if (onSelectTarget) {
      event.stopPropagation();
      onSelectTarget();
      return;
    }
    onSelectDomain();
  };
  return (
    <group onPointerDown={handlePointerDown}>
      {passPlan.needsSurfaceInstances ? (
        <FdmCuboidSurfacePass
          adoptionRegistry={adoptionRegistry}
          carrierId={carrierId}
          colors={colors}
          cutOpen={cutOpen}
          interactionPreviewAllowed={!isAirboxCarrier}
          materialProfile={materialProfile}
          peelAlphaActive={peelAlphaActive}
          peelApply={peelApply}
          fieldBufferId={
            fieldVector
              ? `decoded:${fieldVector.quantityId}:${fieldVector.pointCount}:${fieldVector.values.byteLength}`
              : null
          }
          preparedInstances={preparedInstances}
          onPointerMove={handlePointerMove}
          onPointerOut={handlePointerOut}
          nativeInspectHoverEnabled={nativeInspectHoverEnabled}
          renderSettings={renderSettings}
          renderPlan={targetRenderPlan}
          sessionIdentity={sessionIdentity}
          surfaceColors={surfaceColors}
          surfaceRef={surfaceRef}
          tracker={tracker}
          trimApply={trimApply}
          wireframeRef={wireframeRef}
        />
      ) : null}
      {passPlan.needsPointGeometry ? (
        <FdmCuboidPointsPass
          colors={colors}
          instanceOrdinals={geometryScopeOrdinals}
          mechanicalDisplacementField={resolvedMechanicalDisplacementField}
          mechanicalWarpScale={mechanicalWarpScale}
          model={model}
          opacity={targetRenderPlan.points.opacity}
          peelApply={peelApply}
          renderSettings={renderSettings}
          tracker={tracker}
          trimApply={trimApply}
        />
      ) : null}
      {vectorPass}
    </group>
  );
});

import { readFileSync } from "node:fs";

import { describe, expect, it, vi } from "vitest";
import { OrthographicCamera, PerspectiveCamera, Vector3 } from "three";
import { DEFAULT_OBJECT_VISUALIZATION } from "@/kernel/visualization/ObjectVisualizationController";
import type { TextureInspectorDraftBinding } from "@/shared/domain/magnetization-texture/textureDraftBridge";
import type { Viewport3DTextureTransformModel } from "../TextureTransformGizmo";
import type { FdmCuboidInstanceModel } from "./FdmCuboidLayer";

import {
  applyViewport3DPerspectiveCameraPose,
  applyViewport3DOrthographicCameraPose,
  hasActiveViewport3DFemFieldData,
  resolveViewport3DFdmSurfaceObjectIds,
  resolveViewport3DFdmTextureColors,
  resolveViewport3DFemSurfaceObjectIds,
  resolveViewport3DLiveFieldCoveredObjectIds,
  resolveViewport3DProjectionCameraClip,
  shouldApplyViewport3DProjectionCameraClip,
  resolveViewport3DEffectiveCameraState,
  resolveViewport3DOrthographicCameraFrame,
  resolveViewport3DOrthographicZoom,
  resolveNextViewport3DModelLayerStage,
  resolveNextViewport3DModelLayerStageState,
  resolveAuthoredRegionOverlayVisibility,
  resolveViewport3DAirboxFrameState,
  resolveViewport3DModelLayerStageKey,
  resolveViewport3DModelLayerStageVisibility,
  resolveViewport3DRealizedFdmObjectIds,
  resolveViewport3DRealizedTopologyObjectIds,
  scheduleViewport3DProjectionRenderFrames,
  suppressVisualizationSettingsForLiveTextureEdit,
  VIEWPORT_3D_MODEL_LAYER_FINAL_STAGE,
} from "./Viewport3DScene";

function invokeFrameCallback(
  callback: FrameRequestCallback | null,
  time: DOMHighResTimeStamp,
): void {
  if (!callback) {
    throw new Error("Expected requestAnimationFrame callback to be scheduled.");
  }

  callback(time);
}

describe("Viewport3DScene scale helpers", () => {
  it("releases the scene-owned gesture on effect cleanup without disposing the replayable ref", () => {
    const source = readFileSync(new URL("./Viewport3DScene.tsx", import.meta.url), "utf8");
    const start = source.indexOf("const cameraGestureRef = useMemo");
    const cleanup = source.slice(start, source.indexOf("const [moveGestureActive", start));
    expect(cleanup).toContain("useEffect(() => () => {");
    expect(cleanup).toContain("cancelViewport3DCameraGesture(cameraGestureRef, epoch)");
    expect(cleanup).toContain("onCameraInteractionEnd?.(epoch)");
    expect(cleanup).not.toContain("disposeViewport3DCameraGesture(");
  });

  it("requires current, loaded, complete object surfaces before replacing the primitive preview", () => {
    const primitiveModel = { objects: [
      { objectId: "antenna", meshState: "mesh-ready" },
      { objectId: "draft", meshState: "primitive-only" },
    ] } as never;
    const surface = { part: { object_id: "antenna_geom" }, surfaceIndices: new Uint32Array([0, 1, 2]) };
    const topologyModel = {
      positions: new Float32Array(9),
      magneticParts: [surface],
    } as never;
    const input = { enabled: true, committedParts: new Set([surface]) as never, primitiveModel, topologyModel, topologyFreshness: "current" as const };
    expect(resolveViewport3DRealizedTopologyObjectIds({ ...input, topologyModel: null }).size).toBe(0);
    expect(resolveViewport3DRealizedTopologyObjectIds({ ...input, enabled: false }).size).toBe(0);
    expect(resolveViewport3DRealizedTopologyObjectIds({ ...input, topologyFreshness: "stale" }).size).toBe(0);
    expect(resolveViewport3DRealizedTopologyObjectIds(input)).toEqual(new Set(["antenna"]));
    expect(resolveViewport3DRealizedTopologyObjectIds({ ...input, committedParts: new Set() }).size).toBe(0);
    for (const magneticParts of [
      [],
      [{ ...surface, surfaceIndices: null }],
      [surface, { ...surface, surfaceIndices: null }],
      [{ ...surface, part: { object_id: "another" } }],
    ]) {
      expect(resolveViewport3DRealizedTopologyObjectIds({
        ...input, topologyModel: { positions: new Float32Array(9), magneticParts } as never,
      }).size).toBe(0);
    }
    const aliasPart = { ...surface, part: { geometry_id: "antenna_geom" } };
    expect(resolveViewport3DRealizedTopologyObjectIds({
      ...input, committedParts: new Set([aliasPart]) as never,
      topologyModel: { positions: new Float32Array(9), magneticParts: [aliasPart] } as never,
    })).toEqual(new Set(["antenna"]));
  });

  it("treats native multilayer grids as realized only after their model is ready", () => {
    expect(
      resolveViewport3DRealizedFdmObjectIds({
        fdmNativeLayerViews: [
          { domain: { objectId: "layer_bottom" }, model: { count: 12 } },
          { domain: { objectId: "layer_top" }, model: { count: 8 } },
        ] as never,
        fdmTargetViews: [
          { ownerTarget: { id: "object:single_grid", kind: "object" } },
        ] as never,
      }),
    ).toEqual(new Set(["single_grid", "layer_bottom", "layer_top"]));
  });

  it("keeps primitive previews while native multilayer models are pending or empty", () => {
    expect(
      resolveViewport3DRealizedFdmObjectIds({
        fdmNativeLayerViews: [
          { domain: { objectId: "pending_layer" }, model: null },
          { domain: { objectId: "empty_layer" }, model: { count: 0 } },
        ] as never,
        fdmTargetViews: [],
      }),
    ).toEqual(new Set());
  });

  it("keeps vectors-only or surface-hidden native multilayer layers realized and live-field covered without popping primitives back", () => {
    const vectorsOnlyView = {
      domain: { objectId: "layer_top" },
      model: null,
      settings: {
        visible: true,
        shaderVisible: false,
        wireframeVisible: false,
        pointsVisible: false,
        vectorsVisible: true,
      },
      surfaceColors: null,
      vectorSegments: new Float32Array([0, 0, 0, 1, 0, 0, 1]),
    };
    const fullyHiddenView = {
      domain: { objectId: "layer_bottom" },
      model: null,
      settings: {
        visible: false,
        shaderVisible: true,
        wireframeVisible: false,
        pointsVisible: false,
        vectorsVisible: false,
      },
      surfaceColors: null,
      vectorSegments: null,
    };
    expect(
      resolveViewport3DRealizedFdmObjectIds({
        fdmNativeLayerViews: [vectorsOnlyView, fullyHiddenView] as never,
        fdmTargetViews: [],
      }),
    ).toEqual(new Set(["layer_top", "layer_bottom"]));
    expect(
      resolveViewport3DLiveFieldCoveredObjectIds({
        fdmCuboidLayerEnabled: true,
        fdmNativeLayerViews: [vectorsOnlyView, fullyHiddenView] as never,
        fdmTargetViews: [],
        fieldModel: null,
        primitiveModel: null,
        savedViewportActive: false,
      }),
    ).toEqual(new Set(["layer_top"]));
  });

  it("replaces the analytic surface as soon as the visible FDM surface is available", () => {
    const disk = {
      ownerTarget: { id: "object:disk", kind: "object" },
      settings: DEFAULT_OBJECT_VISUALIZATION,
      instanceOrdinals: new Uint32Array([0, 1, 2]),
      surfaceInstanceOrdinals: new Uint32Array([0, 2]),
      surfaceColors: null,
    };
    expect(resolveViewport3DFdmSurfaceObjectIds([], [disk] as never)).toEqual(new Set(["disk"]));
    expect(resolveViewport3DFdmSurfaceObjectIds([], [{
      ...disk, surfaceInstanceOrdinals: new Uint32Array(),
    }] as never)).toEqual(new Set());
    expect(resolveViewport3DFdmSurfaceObjectIds([], [{
      ...disk, settings: { ...disk.settings, shaderVisible: false, wireframeVisible: true },
    }] as never)).toEqual(new Set());
  });

  it("samples authored and draft texture at the newly displayed cell centers in render order", () => {
    const model = {
      count: 3,
      centers: new Float32Array([0, 0, 0, 2, 0, 0, 4, 0, 0]),
    } as FdmCuboidInstanceModel;
    const colors = new Float32Array([1, 0, 0, 0, 1, 0]);
    const sampleSurfaceColors = vi.fn(() => colors);
    const textureModel = {
      sampleSurfaceColors,
      hasAuthoredMagnetization: () => true,
    } as Viewport3DTextureTransformModel;
    const args = {
      binding: null,
      model,
      objectId: "disk",
      ordinals: new Uint32Array([2, 0]),
      settings: DEFAULT_OBJECT_VISUALIZATION,
      surfaceColors: null,
      textureModel,
    };
    const result = resolveViewport3DFdmTextureColors(args);
    expect(result?.colors).toBe(colors);
    expect(sampleSurfaceColors).toHaveBeenLastCalledWith({
      liveBinding: null,
      objectId: "disk",
      positionsWorld: new Float32Array([4, 0, 0, 0, 0, 0]),
    });

    expect(resolveViewport3DFdmTextureColors({ ...args, surfaceColors: result })).toBe(result);
    expect(sampleSurfaceColors).toHaveBeenCalledTimes(1);
    const binding = {
      target: { kind: "object", objectId: "disk" },
      previewDraft: true,
      draft: { sourceMode: "preset" },
    } as TextureInspectorDraftBinding;
    expect(resolveViewport3DFdmTextureColors({
      ...args, binding, surfaceColors: result,
      settings: { ...args.settings, activeQuantityId: "M" },
    })).not.toBe(result);
    expect(sampleSurfaceColors).toHaveBeenLastCalledWith(expect.objectContaining({ liveBinding: binding }));
    expect(resolveViewport3DFdmTextureColors({
      ...args, binding, settings: { ...args.settings, activeQuantityId: "B_demag" },
    })).toBeNull();
    expect(sampleSurfaceColors).toHaveBeenCalledTimes(2);
  });

  it("wires ordinary OrbitControls into the camera registry interaction lifecycle", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");
    const controlsStart = source.indexOf("<OrbitCameraControls");
    const controlsBlock = source.slice(
      controlsStart,
      source.indexOf("/>", controlsStart),
    );

    expect(controlsBlock).toContain(
      "onCameraInteractionStart={onCameraInteractionStart}",
    );
    expect(controlsBlock).toContain(
      "onCameraInteractionEnd={onCameraInteractionEnd}",
    );
  });

  it("passes the requested FDM Airbox wireframe and points into the inactive-cell layer", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("const fdmAirboxMeshSettings =");
    expect(source).toContain("settings={fdmAirboxMeshSettings}");
    expect(source).not.toContain("pointsVisible: false,\n        shaderVisible: false,\n        wireframeVisible: false,");
  });

  it("drives the FDM Airbox extent overlay from the canonical Airbox settings", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const overlayStart = source.indexOf("function Viewport3DOverlayLayerStack");
    const overlayBlock = source.slice(
      overlayStart,
      source.indexOf("function Viewport3DModelLayerStack", overlayStart),
    );

    expect(overlayBlock).toContain("settings={airboxSettings}");
    expect(overlayBlock).not.toContain("fdmUniverseOutsideSupportSettings");
  });

  it("routes outside-support FDM field adoption through its exact carrier", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const airboxPass = source.slice(
      source.indexOf("fdmAirboxPassPlan.needsInactiveCellGeometry", source.indexOf("function Viewport3DModelLayerStack")),
      source.indexOf("!fdmLaneActive", source.indexOf("fdmAirboxPassPlan.needsInactiveCellGeometry", source.indexOf("function Viewport3DModelLayerStack"))),
    );

    expect(airboxPass).toContain("adoptionRegistry={adoptionRegistry}");
    expect(airboxPass).toContain(
      'carrierId="fdm-universe-outside-support"',
    );
  });

  it("invalidates demand rendering before acknowledging changed adoption evidence", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const adoptionFrameHook = source.slice(
      source.indexOf("function useViewport3DRenderAdoptionFrame"),
      source.indexOf("export function Viewport3DScene"),
    );

    expect(adoptionFrameHook).toContain("adoptionRegistry.subscribeActive");
    expect(adoptionFrameHook).toContain('markFrameDirty("render-adoption")');
    expect(adoptionFrameHook).toContain("tracker.recordDirtyFrame(reason)");
    expect(adoptionFrameHook).toContain("const frameIdRef = useRef<number | null>(null)");
    expect(adoptionFrameHook).toContain("const pendingFrameCommitRef = useRef(false)");
    expect(adoptionFrameHook).toContain("const frameCommitGenerationRef = useRef(0)");
    expect(adoptionFrameHook).toContain("useFrame(() => {");
    const frameHookStart = adoptionFrameHook.indexOf("useFrame(() => {");
    expect(adoptionFrameHook.indexOf("pendingFrameCommitRef.current = false", frameHookStart)).toBeLessThan(
      adoptionFrameHook.indexOf("frameCommitQueue?.enqueue({", frameHookStart),
    );
    expect(adoptionFrameHook).toContain("window.requestAnimationFrame(() => {");
    expect(adoptionFrameHook).toContain("const frameState = airboxFrameState");
    expect(adoptionFrameHook).toContain("const revision = visualizationRevision");
    expect(adoptionFrameHook).toContain("frameCommitGeneration !== frameCommitGenerationRef.current");
    expect(adoptionFrameHook).toContain("frameCommitQueue?.enqueue({ frameState, revision }");
    const resourceUpdateEffect = adoptionFrameHook.slice(
      adoptionFrameHook.indexOf('markFrameDirty("resources-updated")') - 140,
      adoptionFrameHook.indexOf('markFrameDirty("resources-updated")') + 180,
    );
    expect(resourceUpdateEffect).toContain('markFrameDirty("resources-updated")');
    expect(resourceUpdateEffect).not.toContain("frameState");
    expect(resourceUpdateEffect).not.toContain("frameCommitQueue?.enqueue");
  });

  it("binds Airbox frame state to the staged multilayer render passes", () => {
    const visibleState = resolveViewport3DAirboxFrameState({
      fdmAirboxInstanceModel: null,
      fdmAirboxPassPlan: {
        hasAnyEffectivePass: false,
        needsExtentOverlay: false,
        needsInactiveCellGeometry: false,
        needsPointGeometry: false,
        needsSurfaceInstances: false,
        needsVectorAnchors: false,
      },
      fdmAirboxVectorSegments: null,
      fdmCuboidLayerEnabled: true,
      fdmLaneActive: true,
      multilayerAirboxView: {
        model: { count: 4 },
        settings: {
          boundsVisible: false,
          pointsVisible: false,
          shaderVisible: false,
          vectorsVisible: true,
          visible: true,
          wireframeVisible: true,
        },
        vectorSegments: new Float32Array(7),
      },
      sceneLayersEnabled: true,
      stageVisibility: resolveViewport3DModelLayerStageVisibility(2),
      vectorLayersEnabled: true,
    });

    expect(visibleState).toEqual({
      airboxVectorsVisible: true,
      airboxWireframeVisible: true,
    });
    expect(
      resolveViewport3DAirboxFrameState({
        fdmAirboxInstanceModel: null,
        fdmAirboxPassPlan: {
          hasAnyEffectivePass: false,
          needsExtentOverlay: false,
          needsInactiveCellGeometry: false,
          needsPointGeometry: false,
          needsSurfaceInstances: false,
          needsVectorAnchors: false,
        },
        fdmAirboxVectorSegments: null,
        fdmCuboidLayerEnabled: true,
        fdmLaneActive: true,
        multilayerAirboxView: {
          model: { count: 4 },
          settings: {
            boundsVisible: false,
            pointsVisible: false,
            shaderVisible: false,
            vectorsVisible: true,
            visible: true,
            wireframeVisible: true,
          },
          vectorSegments: new Float32Array(7),
        },
        sceneLayersEnabled: true,
        stageVisibility: resolveViewport3DModelLayerStageVisibility(1),
        vectorLayersEnabled: true,
      }),
    ).toEqual({
      airboxVectorsVisible: false,
      airboxWireframeVisible: true,
    });
  });

  it("reports vector-only FDM Airbox data as visible without a cell model", () => {
    expect(
      resolveViewport3DAirboxFrameState({
        fdmAirboxInstanceModel: null,
        fdmAirboxPassPlan: {
          hasAnyEffectivePass: true,
          needsExtentOverlay: false,
          needsInactiveCellGeometry: true,
          needsPointGeometry: false,
          needsSurfaceInstances: false,
          needsVectorAnchors: true,
        },
        fdmAirboxVectorSegments: new Float32Array(6),
        fdmCuboidLayerEnabled: true,
        fdmLaneActive: true,
        multilayerAirboxView: null,
        sceneLayersEnabled: true,
        stageVisibility: resolveViewport3DModelLayerStageVisibility(2),
        vectorLayersEnabled: true,
      }),
    ).toEqual({
      airboxVectorsVisible: true,
      airboxWireframeVisible: false,
    });
  });

  it("reports disabled Airbox passes when renderer feature gates are closed", () => {
    const baseInput = {
      fdmAirboxInstanceModel: null,
      fdmAirboxPassPlan: {
        hasAnyEffectivePass: false,
        needsExtentOverlay: false,
        needsInactiveCellGeometry: false,
        needsPointGeometry: false,
        needsSurfaceInstances: false,
        needsVectorAnchors: false,
      },
      fdmAirboxVectorSegments: null,
      fdmLaneActive: true,
      multilayerAirboxView: {
        model: { count: 4 },
        settings: {
          boundsVisible: false,
          pointsVisible: false,
          shaderVisible: false,
          vectorsVisible: true,
          visible: true,
          wireframeVisible: true,
        },
        vectorSegments: new Float32Array(7),
      },
      sceneLayersEnabled: true,
      stageVisibility: resolveViewport3DModelLayerStageVisibility(2),
    } as const;

    expect(
      resolveViewport3DAirboxFrameState({
        ...baseInput,
        fdmCuboidLayerEnabled: false,
        vectorLayersEnabled: true,
      }),
    ).toEqual({
      airboxVectorsVisible: false,
      airboxWireframeVisible: false,
    });
    expect(
      resolveViewport3DAirboxFrameState({
        ...baseInput,
        fdmCuboidLayerEnabled: true,
        vectorLayersEnabled: false,
      }),
    ).toEqual({
      airboxVectorsVisible: false,
      airboxWireframeVisible: true,
    });
  });

  it("passes the latest frame-bound Airbox state from the persistent frame scheduler", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const adoptionFrameHook = source.slice(
      source.indexOf("function useViewport3DRenderAdoptionFrame"),
      source.indexOf("export function Viewport3DScene"),
    );

    expect(adoptionFrameHook).toContain("pendingFrameCommitRef.current = true");
    expect(adoptionFrameHook).toContain("frameCommitQueue?.enqueue({");
    expect(adoptionFrameHook).toContain("const frameState = airboxFrameState");
    expect(adoptionFrameHook).toContain("const revision = visualizationRevision");
  });

  it("places the shared glyph-cache provider above the model stack that mounts VectorFieldLayer consumers", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const sceneStart = source.indexOf("export function Viewport3DScene(");
    const providerStart = source.indexOf(
      "<VectorGlyphDerivedBufferCacheProvider",
      sceneStart,
    );
    const modelStackStart = source.indexOf("<Viewport3DModelLayerStack", sceneStart);
    const providerEnd = source.indexOf(
      "</VectorGlyphDerivedBufferCacheProvider>",
      providerStart,
    );

    expect(providerStart).toBeGreaterThan(sceneStart);
    expect(providerStart).toBeLessThan(modelStackStart);
    expect(providerEnd).toBeGreaterThan(modelStackStart);
  });

  it("passes the exact session identity through every adoption-producing layer", () => {
    const readLayerSources = (componentPath: string, modelPath?: string) => ({
      component: readFileSync(new URL(componentPath, import.meta.url), "utf8"),
      model: modelPath
        ? readFileSync(new URL(modelPath, import.meta.url), "utf8")
        : "",
    });
    const meshPart = readLayerSources(
      "./MeshPartLayer.tsx",
      "./MeshPartLayer.model.ts",
    );
    const vectorField = readLayerSources(
      "./VectorFieldLayer.tsx",
      "./VectorFieldLayer.model.ts",
    );
    const fdmCuboid = readLayerSources(
      "./FdmCuboidLayer.tsx",
      "./FdmCuboidLayer.model.ts",
    );
    const bounds = readLayerSources("./BoundsLayers.tsx");
    const topology = readLayerSources("./TopologyMeshLayer.tsx");
    const fallback = readLayerSources("./FallbackTopologyMeshLayer.tsx");

    expect(meshPart.component).toContain("sessionIdentity={sessionIdentity}");
    expect(meshPart.model).toMatch(
      /registry\.recordSurfaceAdoption\(\{[\s\S]*sessionIdentity,/,
    );
    expect(vectorField.component).toContain("sessionIdentity,");
    expect(vectorField.model).toMatch(
      /registry\.recordVectorAdoption\(\{[\s\S]*sessionIdentity,/,
    );
    expect(fdmCuboid.component).toContain("sessionIdentity={sessionIdentity}");
    expect(fdmCuboid.model).toMatch(
      /registry\.recordSurfaceAdoption\(\{[\s\S]*sessionIdentity,/,
    );
    expect(bounds.component).toContain("sessionIdentity={sessionIdentity}");
    expect(topology.component).toContain("sessionIdentity={sessionIdentity}");
    expect(fallback.component).toContain("sessionIdentity={sessionIdentity}");
  });

  it("uses the demand-rendered dimension frame layer instead of Three helper grids", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("DimensionFrameLayer");
    expect(source).not.toContain("<gridHelper");
    expect(source).not.toContain("<axesHelper");
  });

  it("adapts orthographic zoom to micromagnetic dimensions", () => {
    expect(
      resolveViewport3DOrthographicZoom(
        {
          center: [0, 0, 0],
          radius: 5e-8,
          size: [1e-7, 1e-7, 1e-8],
        },
        { height: 600, width: 800 },
      ),
    ).toBeCloseTo(600 / (1e-7 * 1.6));
  });

  it("fits the untouched default camera to an FDM domain", () => {
    const fitted = resolveViewport3DEffectiveCameraState({
      bounds: {
        center: [0, 0, 0],
        radius: 2.58e-7,
        size: [5e-7, 1.25e-7, 3e-9],
      },
      cameraState: {
        position: [2e-6, 1.4e-6, 2e-6],
        target: [0, 0, 0],
        up: [0, 0, 1],
      },
    });

    expect(fitted.position[0]).toBeCloseTo(2.58e-7 * 2.8);
    expect(fitted.position[1]).toBeCloseTo(2.58e-7 * 2.8 * 0.72);
    expect(fitted.position[2]).toBeCloseTo(2.58e-7 * 2.8);
    expect(fitted.target).toEqual([0, 0, 0]);
  });

  it("uses FOV and viewport aspect for only the untouched default camera fit", () => {
    const bounds = {
      center: [0, 0, 0] as [number, number, number],
      radius: 2.58e-7,
      size: [5e-7, 1.25e-7, 3e-9] as [number, number, number],
    };
    const cameraState = {
      position: [2e-6, 1.4e-6, 2e-6] as [number, number, number],
      target: [0, 0, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };
    const defaultFit = resolveViewport3DEffectiveCameraState({
      aspect: 1,
      bounds,
      cameraState,
      fovDegrees: 42,
    });
    const narrowFit = resolveViewport3DEffectiveCameraState({
      aspect: 0.5,
      bounds,
      cameraState,
      fovDegrees: 42,
    });
    const narrowFovFit = resolveViewport3DEffectiveCameraState({
      aspect: 1,
      bounds,
      cameraState,
      fovDegrees: 35,
    });
    const wideFovFit = resolveViewport3DEffectiveCameraState({
      aspect: 1,
      bounds,
      cameraState,
      fovDegrees: 70,
    });

    const distanceFromTarget = (pose: typeof defaultFit) =>
      new Vector3(...pose.position).distanceTo(new Vector3(...pose.target));

    expect(distanceFromTarget(narrowFit)).toBeGreaterThan(
      distanceFromTarget(defaultFit),
    );
    expect(distanceFromTarget(narrowFovFit)).toBeGreaterThan(
      distanceFromTarget(wideFovFit),
    );
  });

  it("updates perspective FOV without applying a camera pose", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const fovEffectStart = source.indexOf(
      'if (cameraProjection !== "perspective") return;',
    );
    const fovEffect = source.slice(
      fovEffectStart,
      source.indexOf("// Bounds/resource changes", fovEffectStart),
    );

    expect(fovEffect).toContain("activeCamera.fov = resolvedCameraFov");
    expect(fovEffect).toContain("activeCamera.updateProjectionMatrix()");
    expect(fovEffect).toContain('tracker.recordDirtyFrame("camera-fov")');
    expect(fovEffect).not.toContain("activeCamera.position");
    expect(fovEffect).not.toContain("effectiveCameraState");
  });

  it("preserves an explicit user camera instead of refitting it", () => {
    const cameraState = {
      position: [7e-7, 4e-7, 9e-7] as [number, number, number],
      target: [1e-8, -2e-8, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };

    expect(
      resolveViewport3DEffectiveCameraState({
        bounds: {
          center: [0, 0, 0],
          radius: 2.58e-7,
          size: [5e-7, 1.25e-7, 3e-9],
        },
        cameraState,
      }),
    ).toBe(cameraState);
  });

  it("uses a viewport-sized orthographic frustum with micromagnetic zoom", () => {
    const frame = resolveViewport3DOrthographicCameraFrame(
      {
        center: [0, 0, 0],
        radius: 5e-8,
        size: [1e-7, 1e-7, 1e-8],
      },
      { height: 600, width: 800 },
    );

    expect(frame.top - frame.bottom).toBe(600);
    expect(frame.right - frame.left).toBe(800);
    expect(frame.zoom).toBeCloseTo(600 / (1e-7 * 1.6));
  });

  it("lets an explicit orthographic scale control the visible zoom", () => {
    expect(
      resolveViewport3DOrthographicZoom(
        {
          center: [0, 0, 0],
          radius: 5e-8,
          size: [1e-7, 1e-7, 1e-8],
        },
        { height: 600, width: 800 },
        undefined,
        2e-7,
      ),
    ).toBeCloseTo(600 / 2e-7);

    const frame = resolveViewport3DOrthographicCameraFrame(
      null,
      { height: 600, width: 800 },
      undefined,
      3e-7,
    );

    expect(frame.zoom).toBeCloseTo(600 / 3e-7);
  });

  it("aims the orthographic camera at the active viewport target", () => {
    const camera = new OrthographicCamera(-1, 1, 1, -1, 1e-12, 1e-3);
    const cameraState = {
      position: [2e-6, 1.4e-6, 2e-6] as [number, number, number],
      target: [0, 0, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };

    applyViewport3DOrthographicCameraPose(camera, cameraState, 1e-12, 1e-3);

    const direction = new Vector3();
    camera.getWorldDirection(direction);
    const expected = new Vector3(...cameraState.target)
      .sub(new Vector3(...cameraState.position))
      .normalize();
    expect(direction.angleTo(expected)).toBeLessThan(1e-6);
  });

  it("aims the restored perspective camera at the active viewport target", () => {
    const camera = new PerspectiveCamera(42, 4 / 3, 1e-12, 1e-3);
    const cameraState = {
      position: [2e-6, 1.4e-6, 2e-6] as [number, number, number],
      target: [1e-7, -2e-7, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };

    applyViewport3DPerspectiveCameraPose(camera, cameraState, 1e-12, 1e-3, 42);

    const direction = new Vector3();
    camera.getWorldDirection(direction);
    const expected = new Vector3(...cameraState.target)
      .sub(new Vector3(...cameraState.position))
      .normalize();
    expect(direction.angleTo(expected)).toBeLessThan(1e-6);
    expect(camera.near).toBe(1e-12);
    expect(camera.far).toBe(1e-3);
    expect(camera.fov).toBe(42);
  });

  it("keeps projection clipping beyond the current orbit distance", () => {
    const clip = resolveViewport3DProjectionCameraClip(
      {
        center: [0, 0, 0],
        radius: 5e-8,
        size: [1e-7, 1e-7, 1e-8],
      },
      {
        position: [1.2e-3, 0, 0] as [number, number, number],
        target: [0, 0, 0] as [number, number, number],
        up: [0, 0, 1] as [number, number, number],
      },
    );

    expect(clip.far).toBeGreaterThan(1.2e-3);
  });

  it("keeps visible geometry inside the depth range when FOV changes without a fit", () => {
    const bounds = {
      center: [0, 0, 0] as [number, number, number],
      radius: 5e-8,
      size: [1e-7, 1e-7, 1e-8] as [number, number, number],
    };
    const pose = {
      position: [0, 0, 2.2e-7] as [number, number, number],
      target: [0, 0, 0] as [number, number, number],
      up: [0, 1, 0] as [number, number, number],
    };
    for (const fovDegrees of [0.1, 42, 179]) {
      const clip = resolveViewport3DProjectionCameraClip(bounds, pose, {
        aspect: 0.6,
        fovDegrees,
      });
      const camera = new PerspectiveCamera(fovDegrees, 0.6, clip.near, clip.far);
      applyViewport3DPerspectiveCameraPose(camera, pose, clip.near, clip.far, fovDegrees);
      for (const z of [-5e-9, 0, 5e-9]) {
        const projected = new Vector3(0, 0, z).project(camera);
        expect(projected.z).toBeGreaterThan(-1);
        expect(projected.z).toBeLessThan(1);
      }
    }
  });

  it("caps near by geometry depth even when the camera target lies beyond the model", () => {
    const clip = resolveViewport3DProjectionCameraClip(
      { center: [0, 0, 0], radius: 5e-8, size: [1e-7, 1e-7, 1e-8] },
      { position: [0, 0, 2e-7], target: [0, 0, -1], up: [0, 1, 0] },
      { aspect: 0.6, fovDegrees: 0.1 },
    );
    expect(clip.near).toBeGreaterThan(0);
    expect(clip.near).toBeLessThan(1.5e-7);
  });

  it("does not reapply an unchanged projection clip during demand rendering", () => {
    const camera = new PerspectiveCamera(42, 4 / 3, 1e-12, 1e-3);
    const clip = { far: 1e-3, near: 1e-12 };

    expect(
      shouldApplyViewport3DProjectionCameraClip({
        camera,
        clip,
        previous: null,
      }),
    ).toBe(true);
    expect(
      shouldApplyViewport3DProjectionCameraClip({
        camera,
        clip,
        previous: { camera, clip },
      }),
    ).toBe(false);
    expect(
      shouldApplyViewport3DProjectionCameraClip({
        camera,
        clip: { ...clip, far: 2e-3 },
        previous: { camera, clip },
      }),
    ).toBe(true);
  });

  it("keeps bounds visible when the orthographic target is off center", () => {
    const bounds = {
      center: [0, 0, 0] as [number, number, number],
      radius: Math.sqrt(3) * 5e-8,
      size: [1e-7, 1e-7, 1e-7] as [number, number, number],
    };
    const cameraState = {
      position: [6e-7, 1.4e-6, 2e-6] as [number, number, number],
      target: [5e-7, 0, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };
    const frame = resolveViewport3DOrthographicCameraFrame(
      bounds,
      { height: 600, width: 800 },
      cameraState,
    );
    const camera = new OrthographicCamera(
      frame.left,
      frame.right,
      frame.top,
      frame.bottom,
      1e-12,
      1e-3,
    );
    camera.zoom = frame.zoom;
    applyViewport3DOrthographicCameraPose(camera, cameraState, 1e-12, 1e-3);

    for (const x of [-5e-8, 5e-8]) {
      for (const y of [-5e-8, 5e-8]) {
        for (const z of [-5e-8, 5e-8]) {
          const projected = new Vector3(x, y, z).project(camera);
          expect(Math.abs(projected.x)).toBeLessThanOrEqual(1);
          expect(Math.abs(projected.y)).toBeLessThanOrEqual(1);
        }
      }
    }
  });

  it("keeps projection camera switching deterministic in demand rendering", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("setThreeState({ camera: activeCamera })");
    expect(source).toContain('tracker.recordDirtyFrame("camera-projection")');
    expect(source).not.toContain("makeDefault");
  });

  it("mounts the hysteresis replay glyph layer from the scene model", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("HysteresisReplayGlyphLayer");
    expect(source).toContain("glyphModel={hysteresisReplayGlyphModel}");
    expect(source).toContain("bounds={bounds}");
  });

  it("keeps camera pose out of declarative camera props so OrbitControls owns active gestures", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const orthographicBlock = source.slice(
      source.indexOf("<OrthographicCamera"),
      source.indexOf("/>", source.indexOf("<OrthographicCamera")),
    );
    const perspectiveBlock = source.slice(
      source.indexOf("<PerspectiveCamera"),
      source.indexOf("/>", source.indexOf("<PerspectiveCamera")),
    );

    expect(orthographicBlock).not.toContain("position={cameraState.position}");
    expect(orthographicBlock).not.toContain("up={cameraState.up}");
    expect(orthographicBlock).not.toContain("onUpdate=");
    expect(perspectiveBlock).not.toContain("position={cameraState.position}");
    expect(perspectiveBlock).not.toContain("up={cameraState.up}");
    expect(perspectiveBlock).not.toContain("onUpdate=");
  });

  it("initializes projection cameras with the same world-up used by OrbitControls", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const orthographicBlock = source.slice(
      source.indexOf("<OrthographicCamera"),
      source.indexOf("/>", source.indexOf("<OrthographicCamera")),
    );
    const perspectiveBlock = source.slice(
      source.indexOf("<PerspectiveCamera"),
      source.indexOf("/>", source.indexOf("<PerspectiveCamera")),
    );

    expect(source).toContain("VIEWPORT_3D_WORLD_UP");
    expect(orthographicBlock).toContain("up={VIEWPORT_3D_WORLD_UP}");
    expect(perspectiveBlock).toContain("up={VIEWPORT_3D_WORLD_UP}");
  });

  it("keeps camera gesture state local to Canvas controls", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("createViewport3DCameraGestureRef()");
    expect(source).toContain(
      "useMemo(() => createViewport3DCameraGestureRef(), [])",
    );
    expect(source).toContain("cameraGestureRef={cameraGestureRef}");
    expect(source).not.toContain(
      "useRef(createViewport3DCameraGestureRef()).current",
    );
    expect(source).not.toContain("interactionActive={interactionActive}");
  });

  it("owns realized region overlay build status where authored overlay fallback is resolved", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("useViewport3DRegionOverlayModels");
    expect(source).toContain("realizedRegionOverlayModels.status");
    expect(source).toContain("models={realizedRegionOverlayModels.models}");
    expect(source).not.toContain("onBuildStatusChange=");
  });

  it("does not mount FEM airbox or topology layers in the FDM scene lane", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");
    const modelStack = source.slice(
      source.indexOf("function Viewport3DModelLayerStack"),
      source.indexOf("function RegionOverlayNativePickingLayer"),
    );

    expect(modelStack).toContain(
      "{!fdmLaneActive &&\n      viewport3DAirboxLayerEnabledFromBrowserConfig() ? (",
    );
    expect(modelStack).toContain(
      "const topologyLayerEnabled = !savedViewportActive && !fdmLaneActive &&\n    viewport3DTopologyMeshLayerEnabledFromBrowserConfig();",
    );
    expect(modelStack).toContain("{topologyLayerEnabled ? (");
  });

  it("uses the magnetic-support bounds for the generic FDM domain frame", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain(
      "fdmUniverseOutsideSupport?.magneticSupportBounds ??",
    );
    expect(source).not.toContain("bounds={fdmDomain?.bounds ?? bounds}");
  });

  it("can skip viewport canvas probes and orientation widgets from browser runtime flags", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("viewport3DBoundsLayersEnabledFromBrowserConfig");
    expect(source).toContain(
      "viewport3DCanvasLifecycleProbeEnabledFromBrowserConfig",
    );
    expect(source).toContain("viewport3DClipLayersEnabledFromBrowserConfig");
    expect(source).toContain("viewport3DDimensionFrameEnabledFromBrowserConfig");
    expect(source).toContain(
      "viewport3DDimensionFrameLabelsEnabledFromBrowserConfig",
    );
    expect(source).toContain(
      "viewport3DDimensionFrameLinesEnabledFromBrowserConfig",
    );
    expect(source).toContain(
      "viewport3DDimensionFrameMajorLinesEnabledFromBrowserConfig",
    );
    expect(source).toContain(
      "viewport3DDimensionFrameMinorLinesEnabledFromBrowserConfig",
    );
    expect(source).toContain("viewport3DFdmCuboidLayerEnabledFromBrowserConfig");
    expect(source).toContain("viewport3DAirboxLayerEnabledFromBrowserConfig");
    expect(source).toContain(
      "viewport3DPrimitiveObjectLayerEnabledFromBrowserConfig",
    );
    expect(source).toContain("viewport3DTopologyMeshLayerEnabledFromBrowserConfig");
    expect(source).toContain(
      "viewport3DMeshSizeHighlightLayerEnabledFromBrowserConfig",
    );
    expect(source).toContain(
      "viewport3DOverlayLayersEnabledFromBrowserConfig",
    );
    expect(source).toContain(
      "viewport3DOrientationHudEnabledFromBrowserConfig",
    );
    expect(source).toContain("<PostProcessingLayer");
    const postProcessingSource = readFileSync(
      new URL("./PostProcessingLayer.tsx", import.meta.url), "utf8",
    );
    expect(postProcessingSource).toContain(
      "viewport3DPostProcessingEnabledFromBrowserConfig",
    );
    expect(postProcessingSource).toContain("return enableViewport3DHudRaycasting(raycaster);");
    expect(postProcessingSource).not.toContain("raycaster.layers.mask = previousMask");
    expect(source).toContain(
      "viewport3DSceneLayersEnabledFromBrowserConfig",
    );
    expect(source).toContain(
      "{viewport3DCanvasLifecycleProbeEnabledFromBrowserConfig() ? (",
    );
    expect(source).toContain("viewport3DOverlayLayersEnabledFromBrowserConfig()");
    expect(source).toContain(
      "viewport3DClipLayersEnabledFromBrowserConfig() && clip?.enabled ? (",
    );
    expect(source).toContain(
      "{viewport3DBoundsLayersEnabledFromBrowserConfig() ? (",
    );
    expect(source).toContain(
      "{viewport3DDimensionFrameEnabledFromBrowserConfig() &&",
    );
    expect(source).toContain("hasMeaningfulDimensionFrameBounds(bounds) ? (");
    expect(source).toContain(
      "labelsVisible={",
    );
    expect(source).toContain("scaleLabelsVisible &&");
    expect(source).toContain(
      "viewport3DDimensionFrameLabelsEnabledFromBrowserConfig()",
    );
    expect(source).toContain(
      "majorLinesVisible={",
    );
    expect(source).toContain(
      "minorLinesVisible={",
    );
    expect(source).toContain(
      "viewport3DDimensionFrameMajorLinesEnabledFromBrowserConfig()",
    );
    expect(source).toContain(
      "viewport3DDimensionFrameMinorLinesEnabledFromBrowserConfig()",
    );
    expect(source).toContain("{viewport3DOrientationHudEnabledFromBrowserConfig()");
    expect(source).toContain("viewport3DSceneLayersEnabledFromBrowserConfig()");
    expect(source).toContain("viewport3DFdmCuboidLayerEnabledFromBrowserConfig()");
    expect(source).toContain("viewport3DAirboxLayerEnabledFromBrowserConfig()");
    expect(source).toContain(
      "viewport3DPrimitiveObjectLayerEnabledFromBrowserConfig()",
    );
    expect(source).toContain(
      "viewport3DTopologyMeshLayerEnabledFromBrowserConfig()",
    );
    expect(source).toContain(
      "viewport3DMeshSizeHighlightLayerEnabledFromBrowserConfig()",
    );
    expect(postProcessingSource).toContain(
      "const postProcessingPolicy = resolveViewport3DPostProcessingPolicy({",
    );
    expect(postProcessingSource).toContain(
      "viewport3dStore.setPostProcessingDataProtection(postProcessingPolicy.dataProtected);",
    );
  });

  it("queues a follow-up projection frame for demand-rendered camera swaps", () => {
    let frameCallback: FrameRequestCallback | null = null;
    const invalidate = vi.fn();
    const tracker = { recordDirtyFrame: vi.fn() };
    const frameHost = {
      cancelAnimationFrame: vi.fn(),
      requestAnimationFrame: vi.fn((callback: FrameRequestCallback) => {
        frameCallback = callback;
        return 42;
      }),
    };

    const cleanup = scheduleViewport3DProjectionRenderFrames({
      frameHost,
      invalidate,
      tracker,
    });

    expect(tracker.recordDirtyFrame).toHaveBeenCalledWith("camera-projection");
    expect(invalidate).toHaveBeenCalledTimes(1);

    invokeFrameCallback(frameCallback, 100);

    expect(tracker.recordDirtyFrame).toHaveBeenCalledWith(
      "camera-projection-followup",
    );
    expect(invalidate).toHaveBeenCalledTimes(2);

    cleanup();

    expect(frameHost.cancelAnimationFrame).toHaveBeenCalledWith(42);
  });

  it("stages heavy model layers without disabling the final visualization", () => {
    expect(resolveViewport3DModelLayerStageVisibility(0)).toEqual({
      authoredRegionOverlays: false,
      baseGeometry: false,
      fieldDrivenLayers: false,
      hysteresisReplayGlyphs: false,
      meshSizeHighlight: false,
      primitiveObjects: true,
      realizedRegionOverlays: false,
    });
    expect(resolveViewport3DModelLayerStageVisibility(1)).toMatchObject({
      baseGeometry: true,
      fieldDrivenLayers: false,
    });
    expect(resolveViewport3DModelLayerStageVisibility(2)).toMatchObject({
      baseGeometry: true,
      fieldDrivenLayers: true,
      realizedRegionOverlays: false,
    });
    expect(
      resolveViewport3DModelLayerStageVisibility(
        VIEWPORT_3D_MODEL_LAYER_FINAL_STAGE,
      ),
    ).toEqual({
      authoredRegionOverlays: true,
      baseGeometry: true,
      fieldDrivenLayers: true,
      hysteresisReplayGlyphs: true,
      meshSizeHighlight: true,
      primitiveObjects: true,
      realizedRegionOverlays: true,
    });
  });

  it("advances model layer stages one step at a time", () => {
    expect(resolveNextViewport3DModelLayerStage(0)).toBe(1);
    expect(resolveNextViewport3DModelLayerStage(1)).toBe(2);
    expect(resolveNextViewport3DModelLayerStage(2)).toBe(
      VIEWPORT_3D_MODEL_LAYER_FINAL_STAGE,
    );
    expect(resolveNextViewport3DModelLayerStage(999)).toBe(
      VIEWPORT_3D_MODEL_LAYER_FINAL_STAGE,
    );
  });

  it("does not reset the global model stage when only Airbox carrier readiness changes", () => {
    const base = {
      fdmNativeLayerViews: [],
      fdmTargetViews: [],
      primitiveModel: null,
      topologyModel: null,
    } as const;
    const emptyAirboxKey = resolveViewport3DModelLayerStageKey({
      ...base,
      fdmAirboxInstanceModel: null,
      fdmMultilayerAirboxView: null,
    });
    const readyAirboxKey = resolveViewport3DModelLayerStageKey({
      ...base,
      fdmAirboxInstanceModel: { count: 4 } as never,
      fdmMultilayerAirboxView: { model: { count: 4 } } as never,
    });

    expect(readyAirboxKey).toBe(emptyAirboxKey);
  });

  it("commits staged field layers without a transition that external-store updates can starve", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const stageHook = source.slice(
      source.indexOf("function useViewport3DModelLayerStage"),
      source.indexOf("function Viewport3DProjectionStack"),
    );

    expect(stageHook).toContain("window.requestAnimationFrame");
    expect(stageHook).toContain("setStageState((current) =>");
    expect(stageHook).not.toContain("startTransition");
  });

  it("does not change stage key on fdmTargetViews or fdmNativeLayerViews length changes, but does on mesh or scene identity", () => {
    const baseTopology = {
      airboxParts: [],
      magneticParts: [],
      meshGenerationId: "gen-1",
      meshRevision: "rev-1",
      nodeCount: 100,
    };
    const basePrimitive = {
      objects: [{ id: "obj-1" }],
      sceneRevision: "scene-rev-1",
    };

    const baseKey = resolveViewport3DModelLayerStageKey({
      fdmNativeLayerViews: [],
      fdmTargetViews: [],
      primitiveModel: basePrimitive as never,
      topologyModel: baseTopology as never,
    });

    const keyWithPopulatedViews = resolveViewport3DModelLayerStageKey({
      fdmNativeLayerViews: [{ target: { id: "native-1" } } as never],
      fdmTargetViews: [{ target: { id: "target-1" } } as never],
      primitiveModel: basePrimitive as never,
      topologyModel: baseTopology as never,
    });

    expect(keyWithPopulatedViews).toBe(baseKey);

    const keyWithDifferentMeshRevision = resolveViewport3DModelLayerStageKey({
      primitiveModel: basePrimitive as never,
      topologyModel: {
        ...baseTopology,
        meshRevision: "rev-2",
      } as never,
    });
    expect(keyWithDifferentMeshRevision).not.toBe(baseKey);

    const keyWithDifferentMeshGeneration = resolveViewport3DModelLayerStageKey({
      primitiveModel: basePrimitive as never,
      topologyModel: {
        ...baseTopology,
        meshGenerationId: "gen-2",
      } as never,
    });
    expect(keyWithDifferentMeshGeneration).not.toBe(baseKey);

    const keyWithDifferentSceneRevision = resolveViewport3DModelLayerStageKey({
      primitiveModel: {
        ...basePrimitive,
        sceneRevision: "scene-rev-2",
      } as never,
      topologyModel: baseTopology as never,
    });
    expect(keyWithDifferentSceneRevision).not.toBe(baseKey);
  });

  it("does not drop stage to 0 when identity is constant, and preserves stage when compatible content is present", () => {
    const initial = {
      resetKey: "gen-1:rev-1:100:0:0:scene-1:1",
      stage: 3,
    };

    const sameKeyTransition = resolveNextViewport3DModelLayerStageState({
      current: initial,
      hasCompatibleContent: true,
      nextResetKey: "gen-1:rev-1:100:0:0:scene-1:1",
    });
    expect(sameKeyTransition.didReset).toBe(false);
    expect(sameKeyTransition.next.stage).toBe(3);
    expect(sameKeyTransition.next.resetKey).toBe("gen-1:rev-1:100:0:0:scene-1:1");

    const compatibleTransition = resolveNextViewport3DModelLayerStageState({
      current: initial,
      hasCompatibleContent: true,
      nextResetKey: "gen-1:rev-2:100:0:0:scene-1:1",
    });
    expect(compatibleTransition.didReset).toBe(false);
    expect(compatibleTransition.next.stage).toBe(3);
    expect(compatibleTransition.next.resetKey).toBe("gen-1:rev-2:100:0:0:scene-1:1");

    const incompatibleTransition = resolveNextViewport3DModelLayerStageState({
      current: initial,
      hasCompatibleContent: false,
      nextResetKey: "gen-2:rev-1:200:0:0:scene-1:1",
    });
    expect(incompatibleTransition.didReset).toBe(true);
    expect(incompatibleTransition.next.stage).toBe(0);
    expect(incompatibleTransition.next.resetKey).toBe("gen-2:rev-1:200:0:0:scene-1:1");
  });

  it("does not zero fieldVector or colors on layer views during staging and preserves FdmCuboidLayer mounts via group visibility", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const modelStack = source.slice(
      source.indexOf("function Viewport3DModelLayerStack"),
      source.indexOf("function RegionOverlayNativePickingLayer"),
    );

    expect(modelStack).not.toContain("fieldVector: null");
    expect(modelStack).not.toContain("surfaceColors: null");
    expect(source).toContain("fdmTargetViews.map((view)");
    expect(modelStack).toContain("{fdmTargetViews.map((view) => (");

    expect(modelStack).toContain("<group visible={stageVisibility.baseGeometry}>");
    expect(modelStack).not.toContain("{stageVisibility.baseGeometry &&\n      fdmCuboidLayerEnabled");
  });

  it("preserves AirboxLayer and TopologyMeshLayer mounts during staging via group visibility (B4 FEM)", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");
    const modelStack = source.slice(
      source.indexOf("function Viewport3DModelLayerStack"),
      source.indexOf("function RegionOverlayNativePickingLayer"),
    );

    expect(modelStack).not.toContain("stageVisibility.baseGeometry &&\n      viewport3DAirboxLayerEnabledFromBrowserConfig()");
    expect(modelStack).not.toContain("stageVisibility.baseGeometry &&\n      viewport3DTopologyMeshLayerEnabledFromBrowserConfig()");

    const airboxStart = modelStack.indexOf("<AirboxLayer");
    const airboxGroupStart = modelStack.lastIndexOf("<group", airboxStart);
    const airboxGroupEnd = modelStack.indexOf("</group>", airboxStart) + 8;
    const airboxBlock = modelStack.slice(airboxGroupStart, airboxGroupEnd);
    expect(airboxBlock).toContain("visible={stageVisibility.baseGeometry}");
    expect(airboxBlock).toContain("<AirboxLayer");

    const topologyStart = modelStack.indexOf("<TopologyMeshLayer");
    const topologyGroupStart = modelStack.lastIndexOf("<group", topologyStart);
    const topologyGroupEnd = modelStack.indexOf("</group>", topologyStart) + 8;
    const topologyBlock = modelStack.slice(topologyGroupStart, topologyGroupEnd);
    expect(topologyBlock).toContain("visible={stageVisibility.baseGeometry}");
    expect(topologyBlock).toContain("<TopologyMeshLayer");
  });
});

describe("Viewport3DScene region overlay visibility", () => {
  it("keeps authored diagnostic picking independent from physical region settings", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );
    const layerInvocation = source.slice(
      source.indexOf("<RegionOverlayNativePickingLayer"),
      source.indexOf("/>", source.indexOf("<RegionOverlayNativePickingLayer")),
    );
    expect(layerInvocation).not.toContain("getRegionSettings");
    expect(layerInvocation).toContain("regions={regionOverlays}");
  });

  it("keeps authored overlays visible in auto mode while realized overlays are building", () => {
    const base = {
      hasMeshBackedRegionOverlays: true,
      overlayLayersEnabled: true,
      regionOverlayMode: "auto" as const,
      stageVisible: true,
    };

    expect(
      resolveAuthoredRegionOverlayVisibility({
        ...base,
        realizedBuildStatus: "pending",
      }),
    ).toBe(true);
    expect(
      resolveAuthoredRegionOverlayVisibility({
        ...base,
        realizedBuildStatus: "stale-visible",
      }),
    ).toBe(true);
    expect(
      resolveAuthoredRegionOverlayVisibility({
        ...base,
        realizedBuildStatus: "ready",
      }),
    ).toBe(false);
    expect(
      resolveAuthoredRegionOverlayVisibility({
        ...base,
        realizedBuildStatus: "pending",
        regionOverlayMode: "realized",
      }),
    ).toBe(false);
    expect(
      resolveAuthoredRegionOverlayVisibility({
        ...base,
        realizedBuildStatus: "ready",
        regionOverlayMode: "both",
      }),
    ).toBe(true);
    expect(
      resolveAuthoredRegionOverlayVisibility({
        ...base,
        realizedBuildStatus: "pending",
        overlayLayersEnabled: false,
      }),
    ).toBe(false);
  });

  it("does not let target region visibility mount diagnostic overlays while global mode is off", () => {
    expect(
      resolveAuthoredRegionOverlayVisibility({
        hasMeshBackedRegionOverlays: false,
        overlayLayersEnabled: true,
        realizedBuildStatus: "disabled",
        regionOverlayMode: "off",
        stageVisible: true,
      }),
    ).toBe(false);
    expect(
      resolveAuthoredRegionOverlayVisibility({
        hasMeshBackedRegionOverlays: false,
        overlayLayersEnabled: false,
        realizedBuildStatus: "disabled",
        regionOverlayMode: "off",
        stageVisible: true,
      }),
    ).toBe(false);
  });

  it("does not treat inherited region visibility as a request for diagnostic overlays", () => {
    expect(
      resolveAuthoredRegionOverlayVisibility({
        hasMeshBackedRegionOverlays: false,
        overlayLayersEnabled: true,
        realizedBuildStatus: "disabled",
        regionOverlayMode: "off",
        stageVisible: true,
      }),
    ).toBe(false);
  });

  it("does not let explicit inspector visibility duplicate mesh-backed region overlays", () => {
    expect(
      resolveAuthoredRegionOverlayVisibility({
        hasMeshBackedRegionOverlays: true,
        overlayLayersEnabled: true,
        realizedBuildStatus: "ready",
        regionOverlayMode: "auto",
        stageVisible: true,
      }),
    ).toBe(false);
  });

  it("renders magnetic FDM cells through target views instead of one domain carrier", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("fdmTargetViews.map((view)");
    expect(source).toContain("instanceOrdinals={view.instanceOrdinals}");
    expect(source).toContain("carrierId={view.target.id}");
    expect(source).toContain("fieldVector={view.fieldVector}");
    expect(source).not.toContain("fieldVector={stagedFieldVector}");
    expect(source).toContain("inspectQuantityId={view.settings.activeQuantityId}");
    expect(source).toContain("settings={view.settings}");
    expect(source).not.toContain("instanceModel={fdmInstanceModel}");
  });

  it("passes each FDM target view identity to its picking callback", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("onSelectTarget={() => onSelectFdmTarget(view.target)}");
  });

  it("locks OrbitControls rotation when an active texture gizmo handle mode is selected", () => {
    const source = readFileSync(
      new URL("./Viewport3DScene.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("isTextureGizmoHandleModeActive(");
    expect(source).toContain("rotateLocked={gizmoRotateLocked}");
    expect(source).toContain("interactionBlocked={moveGestureActive || textureBridge.gestureActive}");
  });

  it("does not suppress authored magnetization overlays when FEM fieldModel is an empty shell", () => {
    const primitiveModel = {
      objects: [{ objectId: "disk", meshState: "mesh-ready" }],
    } as never;
    const emptyFieldModel = {
      analysisOverlayActive: false,
      scalarColors: null,
      scalarColorsByMode: new Map(),
      scalarColorsByPartAndMode: new Map(),
      targetPasses: [{ surface: { scalarColors: null } }],
    } as never;

    expect(hasActiveViewport3DFemFieldData(null)).toBe(false);
    expect(hasActiveViewport3DFemFieldData(emptyFieldModel)).toBe(false);
    expect(
      resolveViewport3DLiveFieldCoveredObjectIds({
        fdmCuboidLayerEnabled: false,
        fdmNativeLayerViews: [],
        fdmTargetViews: [],
        fieldModel: emptyFieldModel,
        primitiveModel,
        savedViewportActive: false,
      }),
    ).toEqual(new Set());
  });

  it("suppresses authored magnetization overlays when FEM fieldModel carries live field colors or analysis overlay", () => {
    const primitiveModel = {
      objects: [
        { objectId: "disk", meshState: "mesh-ready" },
        { objectId: "film", meshState: "mesh-ready" },
      ],
    } as never;
    const dummyColors = { colors: new Float32Array([1, 0, 0]) };
    const dummySegments = new Float32Array([0, 0, 0, 1, 0, 0]);
    const populatedVariants = [
      { analysisOverlayActive: true, scalarColors: null, scalarColorsByMode: new Map(), scalarColorsByPartAndMode: new Map(), targetPasses: [] },
      { analysisOverlayActive: false, scalarColors: dummyColors, scalarColorsByMode: new Map(), scalarColorsByPartAndMode: new Map(), targetPasses: [] },
      { analysisOverlayActive: false, scalarColors: null, scalarColorsByMode: new Map([["orientation", dummyColors]]), scalarColorsByPartAndMode: new Map(), targetPasses: [] },
      { analysisOverlayActive: false, scalarColors: null, scalarColorsByMode: new Map(), scalarColorsByPartAndMode: new Map([["part1", new Map([["orientation", dummyColors]])]]), targetPasses: [] },
      { analysisOverlayActive: false, scalarColors: null, scalarColorsByMode: new Map(), scalarColorsByPartAndMode: new Map(), targetPasses: [{ surface: { scalarColors: dummyColors } }] },
      { analysisOverlayActive: false, fullVectorSegments: dummySegments, scalarColors: null, scalarColorsByMode: new Map(), scalarColorsByPartAndMode: new Map(), targetPasses: [] },
      { analysisOverlayActive: false, partVectorSegments: new Map([["part1", dummySegments]]), scalarColors: null, scalarColorsByMode: new Map(), scalarColorsByPartAndMode: new Map(), targetPasses: [] },
      { analysisOverlayActive: false, scalarColors: null, scalarColorsByMode: new Map(), scalarColorsByPartAndMode: new Map(), targetPasses: [{ surface: { scalarColors: null }, vectors: { segments: dummySegments } }] },
    ];

    for (const fieldModel of populatedVariants) {
      expect(hasActiveViewport3DFemFieldData(fieldModel as never)).toBe(true);
      expect(
        resolveViewport3DLiveFieldCoveredObjectIds({
          fdmCuboidLayerEnabled: false,
          fdmNativeLayerViews: [],
          fdmTargetViews: [],
          fieldModel: fieldModel as never,
          primitiveModel,
          savedViewportActive: false,
        }),
      ).toEqual(new Set(["disk", "film"]));
      // Saved viewport snapshots must not suppress authored overlays
      expect(
        resolveViewport3DLiveFieldCoveredObjectIds({
          fdmCuboidLayerEnabled: false,
          fdmNativeLayerViews: [],
          fdmTargetViews: [],
          fieldModel: fieldModel as never,
          primitiveModel,
          savedViewportActive: true,
        }),
      ).toEqual(new Set());
    }
  });

  it("suppresses stale FDM/FEM shaderVisible and vectorsVisible ONLY for the actively live-edited texture object", () => {
    const baseSettings = {
      activeQuantityId: "m",
      boundsVisible: true,
      pointsVisible: false,
      shaderVisible: true,
      vectorsVisible: true,
      visible: true,
      wireframeVisible: true,
    } as never;

    const suppressed = suppressVisualizationSettingsForLiveTextureEdit(
      baseSettings,
      "bottom-layer",
      "bottom-layer",
    );
    expect(suppressed).toMatchObject({
      boundsVisible: true,
      shaderVisible: false,
      vectorsVisible: false,
      visible: true,
      wireframeVisible: true,
    });

    // Non-matching objects remain untouched (same object reference)
    expect(
      suppressVisualizationSettingsForLiveTextureEdit(
        baseSettings,
        "top-layer",
        "bottom-layer",
      ),
    ).toBe(baseSettings);

    // No active live edit leaves settings untouched
    expect(
      suppressVisualizationSettingsForLiveTextureEdit(
        baseSettings,
        "bottom-layer",
        null,
      ),
    ).toBe(baseSettings);
  });

  it("only marks FEM objects as surface-active when effective part shaderVisible is true (MO-9b)", () => {
    const primitiveModel = {
      objects: [{ objectId: "bottom-fm" }, { objectId: "top-fm" }],
    } as never;
    const topologyModel = {
      magneticParts: [
        { part: { id: "p-bottom", object_id: "bottom-fm" }, surfaceIndices: new Uint32Array([0, 1, 2]) },
        { part: { id: "p-top", object_id: "top-fm" }, surfaceIndices: new Uint32Array([0, 1, 2]) },
      ],
    } as never;

    // Field-free Geometry mode before solver run: effective shaderVisible is false
    expect(
      resolveViewport3DFemSurfaceObjectIds({
        enabled: true,
        getPartSettings: () => ({ ...DEFAULT_OBJECT_VISUALIZATION, shaderVisible: false, visible: true }),
        primitiveModel,
        topologyFreshness: "current",
        topologyModel,
      }),
    ).toBeUndefined();

    // After solver run / Solid mode: effective shaderVisible is true
    expect(
      resolveViewport3DFemSurfaceObjectIds({
        enabled: true,
        getPartSettings: () => ({ ...DEFAULT_OBJECT_VISUALIZATION, shaderVisible: true, visible: true }),
        primitiveModel,
        topologyFreshness: "current",
        topologyModel,
      }),
    ).toEqual(new Set(["bottom-fm", "top-fm"]));
  });
});

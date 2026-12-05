import { describe, expect, it, vi } from "vitest";
import {
  DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE,
  DEFAULT_VIEWPORT_3D_TRIM_STATE,
} from "./viewport3dTrimModel";

import { buildViewport3DPersistedPreferences } from "./viewport3dAppearancePreferences";
import {
  DEFAULT_VIEWPORT_3D_CAMERA_STATE,
  buildViewport3DRenderedScalarRangeAliases,
  resolveHslReferenceVisible,
  resolveViewport3DRenderedScalarRange,
  resolveViewport3DCameraOrthographicScale,
  resolveViewport3DCameraProjection,
  resolveViewport3DCameraState,
  viewport3dStore,
} from "./viewport3dStore";

describe("viewport3dStore", () => {
  it("publishes the rendered mesh-part range under its owning object scope", () => {
    expect(
      buildViewport3DRenderedScalarRangeAliases({
        component: "x",
        quantityId: "m",
        range: { max: 0.9957, min: 0.9943 },
        renderedScope: { scopeId: "part:film_geom", scopeKind: "part" },
        visualizationTarget: { id: "object:film", kind: "object" },
      }),
    ).toEqual([
      {
        component: "x",
        quantityId: "m",
        range: { max: 0.9957, min: 0.9943 },
        scopeId: "part:film_geom",
        scopeKind: "part",
      },
      {
        component: "x",
        quantityId: "m",
        range: { max: 0.9957, min: 0.9943 },
        scopeId: "film",
        scopeKind: "object",
      },
    ]);
  });

  it("resolves the current rendered range for the matching scoped field", () => {
    const range = resolveViewport3DRenderedScalarRange(
      [
        {
          component: "x",
          quantityId: "m",
          range: { max: 0.9957, min: 0.9943 },
          scopeId: "film_geom",
          scopeKind: "part",
        },
      ],
      {
        component: "x",
        quantityId: "m",
        scopeId: "film_geom",
        scopeKind: "part",
      },
    );

    expect(range).toEqual({ max: 0.9957, min: 0.9943 });
  });

  it("does not reuse a rendered range for another field scope", () => {
    const range = resolveViewport3DRenderedScalarRange(
      [
        {
          component: "x",
          quantityId: "m",
          range: { max: 0.9957, min: 0.9943 },
          scopeId: "film_geom",
          scopeKind: "part",
        },
      ],
      {
        component: "x",
        quantityId: "m",
        scopeId: "other_part",
        scopeKind: "part",
      },
    );

    expect(range).toBeNull();
  });

  it("stores active scalar colorbar legends with concrete range labels", () => {
    viewport3dStore.resetForTest();

    viewport3dStore.setActiveScalarColorbarLegends([
      {
        label: "mat_ms [A/m]",
        maxLabel: "400000",
        minLabel: "400000",
        paletteGradient: "linear-gradient(90deg, black, white)",
      },
    ]);

    expect(viewport3dStore.getActiveScalarColorbarLegends()).toEqual([
      {
        label: "mat_ms [A/m]",
        maxLabel: "400000",
        minLabel: "400000",
        paletteGradient: "linear-gradient(90deg, black, white)",
      },
    ]);
  });

  it("publishes only the current viewport owner's target vector adoption counts", () => {
    viewport3dStore.resetForTest();
    const adoption = {
      carrierId: "object:film",
      fieldBufferId: "field-buffer:current",
      itemCount: 2_130,
      requestScopeEpoch: "scope-4",
      resourceKey: "field-resource:current",
      sessionEpoch: "session-2",
      sessionId: "session-1",
      targetId: "object:film",
      vectorBuildKey: "fdm-vector:current-generation",
    };

    viewport3dStore.setRenderedVectorAdoptions(
      "viewport-primary",
      new Map([[adoption.targetId, adoption]]),
    );

    expect(viewport3dStore.getRenderedVectorAdoption("object:film")).toEqual(
      adoption,
    );
    viewport3dStore.clearRenderedVectorAdoptions("old-viewport-owner");
    expect(viewport3dStore.getRenderedVectorAdoption("object:film")).toEqual(
      adoption,
    );
    viewport3dStore.clearRenderedVectorAdoptions("viewport-primary");
    expect(viewport3dStore.getRenderedVectorAdoption("object:film")).toBeNull();
  });

  it("commits one notification only when colorbar legends actually change", () => {
    viewport3dStore.resetForTest();
    const listener = vi.fn();
    const unsubscribe = viewport3dStore.subscribe(listener);
    const legends = [
      {
        label: "m [1]",
        maxLabel: "1",
        minLabel: "0",
        paletteGradient: "linear-gradient(90deg, black, white)",
      },
    ];

    viewport3dStore.setActiveScalarColorbarLegends(legends);
    viewport3dStore.setActiveScalarColorbarLegends([...legends]);

    expect(listener).toHaveBeenCalledTimes(1);
    unsubscribe();
  });

  it("keeps the canonical camera snapshot in module-local state", () => {
    viewport3dStore.resetForTest();

    viewport3dStore.setCamera({
      position: [3, 2, 1],
      target: [0.5, 0.25, 0],
      up: [0, 0, 1],
    });

    expect(viewport3dStore.getSnapshot().camera).toEqual({
      position: [3, 2, 1],
      target: [0.5, 0.25, 0],
      up: [0, 0, 1],
    });
  });

  it("reset-camera restores the default camera snapshot", () => {
    viewport3dStore.resetForTest();

    viewport3dStore.setCamera({
      position: [9, 9, 9],
      target: [1, 1, 1],
      up: [0, 1, 0],
    });

    viewport3dStore.resetCamera();

    expect(viewport3dStore.getSnapshot().camera).toEqual(
      DEFAULT_VIEWPORT_3D_CAMERA_STATE,
    );
  });

  it("defaults orientation widget preferences for the v2 viewport", () => {
    viewport3dStore.resetForTest();

    expect(viewport3dStore.getSnapshot().widgets).toEqual({
      cameraDialogOpen: false,
      cameraOrthographicScale: null,
      cameraProjection: "perspective",
      dimensionFrameAnnotation: "ticks",
      dimensionFrameDensity: "auto",
      dimensionFrameMode: "floor",
      dynamicCameraPeel: DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE,
      effectAmbientOcclusion: false,
      effectAntialias: true,
      effectBloom: false,
      fdmCellBudget: null,
      fdmTopographyAmplitudeCells: 0,
      fdmTopographyComponent: "z",
      fdmTopographyEnabled: false,
      hslReferenceMode: "auto",
      inspectEnabled: false,
      inspectRevision: 0,
      mechanicalWarpScale: 0,
      rotationMode: "object",
      scaleLabelsVisible: true,
      scaleUnitMode: "auto",
      export3dDialogOpen: false,
      settingsDialogOpen: false,
      trim: DEFAULT_VIEWPORT_3D_TRIM_STATE,
      viewCubeVisible: true,
    });
  });

  it("updates view cube and HSL reference preferences", () => {
    viewport3dStore.resetForTest();

    viewport3dStore.toggleViewCube();
    viewport3dStore.setHslReferenceMode("off");

    expect(viewport3dStore.getSnapshot().widgets).toEqual({
      cameraDialogOpen: false,
      cameraOrthographicScale: null,
      cameraProjection: "perspective",
      dimensionFrameAnnotation: "ticks",
      dimensionFrameDensity: "auto",
      dimensionFrameMode: "floor",
      dynamicCameraPeel: DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE,
      effectAmbientOcclusion: false,
      effectAntialias: true,
      effectBloom: false,
      fdmCellBudget: null,
      fdmTopographyAmplitudeCells: 0,
      fdmTopographyComponent: "z",
      fdmTopographyEnabled: false,
      hslReferenceMode: "off",
      inspectEnabled: false,
      inspectRevision: 0,
      mechanicalWarpScale: 0,
      rotationMode: "object",
      scaleLabelsVisible: true,
      scaleUnitMode: "auto",
      export3dDialogOpen: false,
      settingsDialogOpen: false,
      trim: DEFAULT_VIEWPORT_3D_TRIM_STATE,
      viewCubeVisible: false,
    });
  });

  it("updates dimension frame preferences", () => {
    viewport3dStore.resetForTest();

    viewport3dStore.setDimensionFrameMode("cage");
    viewport3dStore.setDimensionFrameDensity("fine");
    viewport3dStore.setDimensionFrameAnnotation("both");
    viewport3dStore.setScaleLabelsVisible(false);
    viewport3dStore.setScaleUnitMode("nm");

    expect(viewport3dStore.getSnapshot().widgets).toMatchObject({
      dimensionFrameAnnotation: "both",
      dimensionFrameDensity: "fine",
      dimensionFrameMode: "cage",
      scaleLabelsVisible: false,
      scaleUnitMode: "nm",
    });
  });

  it("switches between free-camera and object-bound rotation modes", () => {
    viewport3dStore.resetForTest();

    expect(viewport3dStore.getSnapshot().widgets.rotationMode).toBe("object");

    viewport3dStore.setRotationMode("camera");
    expect(viewport3dStore.getSnapshot().widgets.rotationMode).toBe("camera");

    viewport3dStore.setRotationMode("object");
    expect(viewport3dStore.getSnapshot().widgets.rotationMode).toBe("object");
  });

  it("updates FDM topography preferences", () => {
    viewport3dStore.resetForTest();

    viewport3dStore.setFdmTopographyEnabled(true);
    viewport3dStore.setFdmTopographyAmplitudeCells(2.5);
    viewport3dStore.setFdmTopographyComponent("magnitude");

    expect(viewport3dStore.getSnapshot().widgets).toMatchObject({
      fdmTopographyAmplitudeCells: 2.5,
      fdmTopographyComponent: "magnitude",
      fdmTopographyEnabled: true,
    });
  });

  it("persists and hydrates the local FDM cell budget preference", () => {
    viewport3dStore.resetForTest();

    expect(viewport3dStore.getSnapshot().widgets.fdmCellBudget).toBeNull();

    const initial = viewport3dStore.getSnapshot();
    const preferences = buildViewport3DPersistedPreferences({
      appearance: initial.appearance,
      captureReturnProfileId: null,
      visualProfileId: initial.visualProfileId,
      widgets: { ...initial.widgets, fdmCellBudget: 300000 },
    });
    expect(preferences?.widgets.fdmCellBudget).toBe(300000);
    expect(viewport3dStore.hydratePersistedPreferences(preferences)).toBe("applied");
    expect(viewport3dStore.getSnapshot().widgets.fdmCellBudget).toBe(300000);

    viewport3dStore.setFdmCellBudget(75000);
    expect(viewport3dStore.getSnapshot().widgets.fdmCellBudget).toBe(75000);

    viewport3dStore.setFdmCellBudget(null);
    expect(viewport3dStore.getSnapshot().widgets.fdmCellBudget).toBeNull();
  });

  it("toggles the inspect tool as a viewport-local mode", () => {
    viewport3dStore.resetForTest();

    expect(viewport3dStore.getSnapshot().widgets.inspectEnabled).toBe(false);
    expect(viewport3dStore.getSnapshot().widgets.inspectRevision).toBe(0);

    viewport3dStore.toggleInspect();
    expect(viewport3dStore.getSnapshot().widgets.inspectEnabled).toBe(true);
    expect(viewport3dStore.getSnapshot().widgets.inspectRevision).toBe(1);

    viewport3dStore.setInspectEnabled(false);
    expect(viewport3dStore.getSnapshot().widgets.inspectEnabled).toBe(false);
    expect(viewport3dStore.getSnapshot().widgets.inspectRevision).toBe(2);
  });

  it("opens and closes the camera dialog from module commands", () => {
    viewport3dStore.resetForTest();

    viewport3dStore.setCameraDialogOpen(true);
    expect(viewport3dStore.getSnapshot().widgets.cameraDialogOpen).toBe(true);

    viewport3dStore.setCameraDialogOpen(false);
    expect(viewport3dStore.getSnapshot().widgets.cameraDialogOpen).toBe(false);
  });

  it("updates camera position and projection together for remote sync", () => {
    viewport3dStore.resetForTest();

    viewport3dStore.setCameraView({
      camera: {
        position: [4, 5, 6],
        target: [1, 2, 3],
        up: [0, 1, 0],
      },
      orthographicScale: 2.5e-6,
      projection: "orthographic",
    });

    expect(viewport3dStore.getSnapshot().camera).toEqual({
      position: [4, 5, 6],
      target: [1, 2, 3],
      up: [0, 1, 0],
    });
    expect(viewport3dStore.getSnapshot().widgets.cameraProjection).toBe(
      "orthographic",
    );
    expect(viewport3dStore.getSnapshot().widgets.cameraOrthographicScale).toBe(
      2.5e-6,
    );
  });

  it("derives HSL reference visibility from mode and vector coloring", () => {
    expect(resolveHslReferenceVisible("auto", "orientation")).toBe(true);
    expect(resolveHslReferenceVisible("auto", "magnitude")).toBe(false);
    expect(resolveHslReferenceVisible("on", "magnitude")).toBe(true);
    expect(resolveHslReferenceVisible("off", "orientation")).toBe(false);
  });

  it("derives viewport camera from backend visualization state", () => {
    const state = {
      camera: {
        fov_degrees: 35,
        orthographic_scale: 2.5e-6,
        position: [1e-6, 2e-6, 3e-6],
        projection: "orthographic" as const,
        target: [0, 0, 0],
        up: [0, 0, 1],
      },
    };

    expect(resolveViewport3DCameraState(state)).toEqual({
      position: [1e-6, 2e-6, 3e-6],
      target: [0, 0, 0],
      up: [0, 0, 1],
    });
    expect(resolveViewport3DCameraProjection(state)).toBe("orthographic");
    expect(resolveViewport3DCameraOrthographicScale(state)).toBe(2.5e-6);
  });

  it("falls back to local camera defaults when visualization state has no camera", () => {
    expect(resolveViewport3DCameraState(null)).toEqual(
      DEFAULT_VIEWPORT_3D_CAMERA_STATE,
    );
    expect(resolveViewport3DCameraProjection(null)).toBe("perspective");
  });

  it("tracks 3D export dialog state, quick export requests, and errors stably", () => {
    viewport3dStore.reset();
    const initial = viewport3dStore.getSnapshot();
    expect(initial.widgets.export3dDialogOpen).toBe(false);
    expect(initial.quickExport3DRequest).toBeNull();
    expect(initial.export3DError).toBeNull();

    viewport3dStore.setExport3DDialogOpen(false);
    expect(viewport3dStore.getSnapshot()).toBe(initial);

    viewport3dStore.setExport3DError("Previous failure");
    expect(viewport3dStore.getSnapshot().export3DError).toBe("Previous failure");

    viewport3dStore.openExport3DDialog();
    const opened = viewport3dStore.getSnapshot();
    expect(opened.widgets.export3dDialogOpen).toBe(true);
    expect(opened.export3DError).toBeNull();

    viewport3dStore.openExport3DDialog();
    expect(viewport3dStore.getSnapshot()).toBe(opened);

    viewport3dStore.requestQuickExport3D("glb");
    const firstQuick = viewport3dStore.getSnapshot().quickExport3DRequest;
    expect(firstQuick).toEqual({ format: "glb", revision: 1 });

    viewport3dStore.requestQuickExport3D("vtu");
    expect(viewport3dStore.getSnapshot().quickExport3DRequest).toEqual({
      format: "vtu",
      revision: 2,
    });

    viewport3dStore.clearQuickExport3DRequest(1);
    expect(viewport3dStore.getSnapshot().quickExport3DRequest).toEqual({
      format: "vtu",
      revision: 2,
    });

    viewport3dStore.clearQuickExport3DRequest(2);
    const cleared = viewport3dStore.getSnapshot();
    expect(cleared.quickExport3DRequest).toBeNull();

    viewport3dStore.clearQuickExport3DRequest();
    expect(viewport3dStore.getSnapshot()).toBe(cleared);

    viewport3dStore.reset();
    expect(viewport3dStore.getSnapshot().widgets.export3dDialogOpen).toBe(false);
    expect(viewport3dStore.getSnapshot().quickExport3DRequest).toBeNull();
    expect(viewport3dStore.getSnapshot().export3DError).toBeNull();
  });

  it("manages 3D trim presets, custom cut parameters, and dynamic camera peel widget state", () => {
    viewport3dStore.resetForTest();
    expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("off");
    expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.enabled).toBe(false);

    viewport3dStore.applyTrimPreset("octant");
    expect(viewport3dStore.getSnapshot().widgets.trim).toMatchObject({
      mode: "corner",
      showCap: true,
    });

    viewport3dStore.setTrim({ scope: "selected", position: 0.25, azimuthDeg: 30 });
    expect(viewport3dStore.getSnapshot().widgets.trim).toMatchObject({
      scope: "selected",
      position: 0.25,
      azimuthDeg: 30,
    });

    viewport3dStore.toggleTrim();
    expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("off");
    viewport3dStore.toggleTrim();
    expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("plane");

    viewport3dStore.toggleDynamicCameraPeel();
    expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.enabled).toBe(true);
    viewport3dStore.setDynamicCameraPeel({
      mode: "radial-sphere",
      style: "dither",
      depthFraction: 0.9,
      softnessFraction: 0.45,
    });
    expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel).toMatchObject({
      enabled: true,
      mode: "radial-sphere",
      style: "dither",
      depthFraction: 0.9,
      softnessFraction: 0.45,
    });

    viewport3dStore.resetTrim();
    viewport3dStore.resetDynamicCameraPeel();
    expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("off");
    expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.enabled).toBe(false);
  });
});

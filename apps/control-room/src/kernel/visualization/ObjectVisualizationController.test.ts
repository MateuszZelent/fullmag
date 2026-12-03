import { resolveObjectVisualizationQuantityCatalog } from "./ObjectVisualizationController";
import { describe, expect, it } from "vitest";

import {
  AIRBOX_VISUALIZATION_TARGET,
  airboxLocalVisualizationPatchFromTargetPatch,
  airboxVisualizationStatePatchFromTargetPatch,
  DEFAULT_AIRBOX_VISUALIZATION,
  DEFAULT_FDM_DOMAIN_VISUALIZATION,
  DEFAULT_OBJECT_VISUALIZATION,
  FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET,
  ObjectVisualizationController,
  mergeVisualizationStateTargetOverride,
  removeTargetOverrideField,
  persistentVisualizationTargetPatch,
  renderModePatch,
  resolveAirboxVisualizationSettingsFromState,
  resetAirboxVisualizationState,
  resolveEffectiveVisualizationSettings,
  resolveFdmViewportVisualizationSettings,
  resolveGlobalObjectVisualizationSettings,
  resolveTargetVisualization,
  visualizationStateOverrideFromTargetPatch,
  resolveVisualizationSettings,
  resolveVisualizationTargetFromSelection,
  visualizationStatePatchFromDefaultTargetPatch,
  viewportRenderingPreferencesFromTargetPatch,
  viewportScalarRangePreferenceKey,
  visualizationTargetCapabilities,
  visualizationTargetKey,
  type VisualizationTargetPatch,
} from "./ObjectVisualizationController";

describe("ObjectVisualizationController", () => {
  it("removes derived renderMode before a target patch is tracked for backend acknowledgement", () => {
    expect(
      persistentVisualizationTargetPatch({
        renderMode: "surface+edges",
        shaderColorMode: "magnitude",
        shaderVisible: true,
        wireframeVisible: true,
      }),
    ).toEqual({
      shaderVisible: true,
      wireframeVisible: true,
    });
  });

  it("serializes only the independent wireframe geometry scope", () => {
    const target = { id: "object:film", kind: "object" as const };

    const override = visualizationStateOverrideFromTargetPatch(target, {
      wireframeGeometryScope: "full",
    });

    expect(override).toEqual({
      scope: "object",
      scope_id: "film",
      display: { wireframe_geometry_scope: "full" },
    });
  });

  it("acknowledges an explicit wireframe mesh scope by visualization revision", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:film", kind: "object" as const };
    controller.patchTargetPending(target, { wireframeGeometryScope: "full" }, 8, "wireframe-scope");

    controller.acknowledgePendingTargetPatches({
      revision: 9,
      overrides: [
        {
          scope: "object",
          scope_id: "film",
          display: { wireframe_geometry_scope: "full" },
        },
      ],
    } as never);

    expect(controller.getSnapshot().pendingOverrides).toEqual({});
    expect(controller.getSnapshot().overrides?.["object:film"]).toMatchObject({
      wireframeGeometryScope: "full",
    });
  });

  it("keeps production style defaults for object and airbox targets", () => {
    expect(DEFAULT_OBJECT_VISUALIZATION).toMatchObject({
      geometryScope: "surface",
      wireframeGeometryScope: "surface",
      surfaceOpacityPercent: 100,
      pointColor: "var(--fm-border-strong)",
      primitiveVisible: false,
      renderMode: "surface",
      shaderColorMode: "orientation",
      shaderMonoColor: "var(--fm-surface-magnetic)",
      shaderVisible: true,
      surfaceColorSource: "orientation",
      vectorAlphaPercent: 100,
      vectorColorMode: "orientation",
      vectorMonoColor: "var(--fm-accent)",
      vectorSurfaceOffsetScale: 0,
      vectorThickness: 1,
      vectorsVisible: false,
      wireframeColor: "var(--fm-border-strong)",
      wireframeOpacityPercent: 100,
      wireframeVisible: false,
    });
    expect(DEFAULT_AIRBOX_VISUALIZATION).toMatchObject({
      geometryScope: "full",
      wireframeGeometryScope: "full",
    });
    expect(DEFAULT_AIRBOX_VISUALIZATION).toMatchObject({
      activeQuantityId: "H_demag",
      geometryScope: "full",
      surfaceOpacityPercent: 28,
      pointColor: "var(--fm-info)",
      renderMode: "off",
      shaderColorMode: "monochrome",
      shaderMonoColor: "var(--fm-airbox-fill)",
      shaderVisible: false,
      surfaceColorSource: "solid",
      vectorAlphaPercent: 100,
      vectorColorMode: "orientation",
      vectorMonoColor: "var(--fm-info)",
      vectorSurfaceOffsetScale: 0,
      vectorThickness: 1,
      vectorsVisible: false,
      wireframeColor: "var(--fm-airbox-wire)",
      wireframeOpacityPercent: 100,
      wireframeVisible: false,
      airboxSyntheticVectorsEnabled: false,
      visible: true,
    });
  });

  it("preserves a magnetic-only quantity for catalog gating", () => {
    const resolved = resolveTargetVisualization({
      snapshot: new ObjectVisualizationController().getSnapshot(),
      target: AIRBOX_VISUALIZATION_TARGET,
      visualizationState: {
        revision: 3,
        targets: {
          airbox: {
            scope: "airbox",
            scope_id: "airbox",
            settings: {
              active_quantity_id: "m",
            },
          },
          objects: [],
          parts: [],
        },
      } as never,
    });

    expect(resolved.settings.activeQuantityId).toBe("m");
  });

  it("keeps region visualization hidden by default", () => {
    const controller = new ObjectVisualizationController();
    const target = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
    };

    expect(controller.getSettings(target)).toMatchObject({
      activeQuantityId: "m",
      shaderVisible: false,
      vectorsVisible: false,
      visible: false,
      wireframeVisible: false,
    });
    expect(resolveEffectiveVisualizationSettings(controller.getSettings(target)))
      .toMatchObject({
        shaderVisible: false,
        vectorsVisible: false,
        wireframeVisible: false,
      });
  });

  it("limits Airbox rendering to wireframe, points, and field vectors", () => {
    expect(visualizationTargetCapabilities(AIRBOX_VISUALIZATION_TARGET)).toEqual({
      primaryRenderModes: ["wireframe", "points"],
      showBoundsControl: true,
      showGeometryScopeControl: false,
      showWireframeGeometryScopeControl: false,
      supportsFieldData: true,
      supportsPoints: true,
      supportsVectorSurfaceOffset: false,
      supportsVectors: true,
    });
    expect(visualizationTargetCapabilities({ id: "film", kind: "object" })).toEqual({
      primaryRenderModes: ["surface", "surface+edges", "wireframe", "points"],
      showBoundsControl: true,
      showGeometryScopeControl: true,
      showWireframeGeometryScopeControl: true,
      supportsFieldData: true,
      supportsPoints: true,
      supportsVectorSurfaceOffset: true,
      supportsVectors: true,
    });
  });

  it("keeps vector field settings but rejects shader and point settings on the FDM Airbox target", () => {
    const controller = new ObjectVisualizationController();

    controller.patchTarget(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET, {
      activeQuantityId: "H_demag",
      shaderVisible: true,
      surfaceColorSource: "magnitude",
      vectorBudget: 400,
      vectorsVisible: true,
      vectorColorMode: "magnitude",
      vectorSurfaceOffsetEnabled: true,
      vectorSurfaceOffsetScale: 0.25,
      viewportColorbarVisible: true,
    });

    expect(controller.getSettings(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET)).toMatchObject({
      activeQuantityId: "H_demag",
      shaderVisible: false,
      surfaceColorSource: "solid",
      vectorBudget: 400,
      vectorColorMode: "magnitude",
      vectorsVisible: true,
      viewportColorbarVisible: false,
    });
    expect(controller.getSnapshot().overrides).toEqual({
      [FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET.id]: {
        activeQuantityId: "H_demag",
        vectorBudget: 400,
        vectorColorMode: "magnitude",
        vectorSurfaceOffsetEnabled: true,
        vectorSurfaceOffsetScale: 0.25,
        vectorsVisible: true,
      },
    });
  });

  it("preserves generic Airbox points while rejecting the unsupported shader pass", () => {
    const controller = new ObjectVisualizationController();

    controller.patchTarget(AIRBOX_VISUALIZATION_TARGET, {
      pointsVisible: true,
      renderMode: "points",
      shaderVisible: true,
      surfaceColorSource: "magnitude",
      vectorsVisible: true,
      vectorBudget: 256,
    });

    expect(controller.getSettings(AIRBOX_VISUALIZATION_TARGET)).toMatchObject({
      pointsVisible: true,
      renderMode: "points",
      shaderVisible: false,
      surfaceColorSource: "solid",
      vectorBudget: 256,
      vectorsVisible: true,
    });
  });

  it("exposes points as a primary geometry mode for FEM and FDM Airbox targets", () => {
    expect(visualizationTargetCapabilities(AIRBOX_VISUALIZATION_TARGET)).toMatchObject({
      primaryRenderModes: ["wireframe", "points"],
      supportsPoints: true,
    });
    expect(visualizationTargetCapabilities(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET)).toMatchObject({
      primaryRenderModes: ["wireframe", "points"],
      supportsPoints: true,
      showWireframeGeometryScopeControl: false,
      supportsVectorSurfaceOffset: false,
    });
  });

  it("migrates stale FDM Airbox overrides onto the canonical Airbox target", () => {
    const controller = new ObjectVisualizationController();

    controller.patchTarget(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET, {
      renderMode: "surface",
    });
    expect(visualizationTargetCapabilities(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET))
      .toMatchObject({ primaryRenderModes: ["wireframe", "points"] });
    expect(controller.getSettings(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET)).toMatchObject({
      renderMode: "off",
      shaderVisible: false,
      wireframeVisible: false,
    });

    const stale = resolveTargetVisualization({
      snapshot: {
        defaults: {},
        overrides: {
          "fdm-universe-outside-support": {
            activeQuantityId: "H_demag",
            pointsVisible: true,
            shaderVisible: true,
            surfaceColorSource: "magnitude",
            vectorsVisible: true,
          },
        },
        version: 1,
      },
      target: FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET,
    });

    expect(stale.settings).toMatchObject({
      activeQuantityId: "H_demag",
      pointsVisible: true,
      shaderVisible: true,
      surfaceColorSource: "magnitude",
      vectorsVisible: true,
      wireframeVisible: false,
    });
  });

  it("maps supported FDM Airbox render modes to wireframe state without storing a renderMode override", () => {
    const controller = new ObjectVisualizationController();

    controller.patchTarget(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET, {
      renderMode: "off",
    });

    expect(controller.getSettings(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET)).toMatchObject({
      renderMode: "off",
      shaderVisible: false,
      wireframeVisible: false,
    });
    expect(
      controller.getSnapshot().overrides[
        FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET.id
      ],
    ).toEqual({ pointsVisible: false, wireframeVisible: false });

    controller.patchTarget(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET, {
      renderMode: "wireframe",
    });

    expect(controller.getSettings(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET)).toMatchObject({
      renderMode: "wireframe",
      shaderVisible: false,
      wireframeVisible: true,
    });
    expect(
      controller.getSnapshot().overrides[
        FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET.id
      ],
    ).toEqual({ pointsVisible: false, wireframeVisible: true });
  });

  it("keeps field and vector capabilities on the magnetic FDM domain", () => {
    const target = { id: "fdm-domain", kind: "fdm-domain" as const };
    const controller = new ObjectVisualizationController();

    controller.patchTarget(target, {
      activeQuantityId: "H_demag",
      vectorsVisible: true,
    });

    expect(visualizationTargetCapabilities(target)).toMatchObject({
      supportsFieldData: true,
      supportsVectors: true,
      showWireframeGeometryScopeControl: false,
    });
    expect(controller.getSettings(target)).toMatchObject({
      activeQuantityId: "H_demag",
      vectorsVisible: true,
      wireframeGeometryScope: "full",
    });
  });

  it("inherits every owner visualization setting except a sparse region override", () => {
    const controller = new ObjectVisualizationController();
    const objectTarget = {
      id: "object:film",
      kind: "object" as const,
      label: "film",
    };
    const regionTarget = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
      label: "core",
    };

    controller.patchTarget(objectTarget, {
      shaderVisible: true,
      surfaceColorSource: "component_x",
      visible: true,
      wireframeVisible: true,
    });
    controller.patchTarget(regionTarget, { activeQuantityId: "H_eff" });

    const snapshot = controller.getSnapshot();
    const objectSettings = resolveTargetVisualization({
      snapshot,
      target: objectTarget,
    }).settings;
    const regionSettings = resolveTargetVisualization({
      inheritedSettings: objectSettings,
      snapshot,
      target: regionTarget,
    }).settings;

    expect(regionSettings).toMatchObject({
      activeQuantityId: "H_eff",
      surfaceColorSource: "component_x",
      shaderVisible: true,
      vectorsVisible: false,
      visible: true,
      wireframeVisible: true,
    });
  });

  it("does not inherit global vector visibility for a region without parent context", () => {
    const controller = new ObjectVisualizationController();
    const regionTarget = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
      label: "core",
    };

    const resolved = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target: regionTarget,
      visualizationState: {
        layers: {
          vectors: {
            density: 512,
            domain: "full_domain",
            visible: true,
          },
        },
        revision: 12,
        vector_glyphs: true,
      } as never,
    });

    expect(resolved.settings).toMatchObject({
      shaderVisible: false,
      vectorsVisible: false,
      visible: false,
      wireframeVisible: false,
    });
  });

  it("uses one canonical object target key for raw and prefixed object ids", () => {
    const controller = new ObjectVisualizationController();
    const rawTarget = { id: "film", kind: "object" as const };
    const canonicalTarget = { id: "object:film", kind: "object" as const };
    const geometryTarget = { id: "object:film_geom", kind: "object" as const };

    controller.patchTarget(rawTarget, { visible: false });

    expect(visualizationTargetKey(rawTarget)).toBe(
      visualizationTargetKey(canonicalTarget),
    );
    expect(visualizationTargetKey(geometryTarget)).toBe(
      visualizationTargetKey(canonicalTarget),
    );
    expect(controller.getSettings(canonicalTarget)).toMatchObject({
      visible: false,
    });
    expect(controller.getSettings(geometryTarget)).toMatchObject({
      visible: false,
    });
    expect(Object.keys(controller.getSnapshot().overrides)).toEqual([
      visualizationTargetKey(canonicalTarget),
    ]);
  });

  it("patches and normalizes per-target shader point wireframe and vector style fields", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "arch", kind: "object" as const };

    controller.patchTarget(target, {
      shaderColorMode: "monochrome",
      shaderMonoColor: "#ff3366",
      vectorAlphaPercent: 144,
      vectorColorMode: "x",
      vectorMonoColor: "#44ccff",
      vectorSurfaceOffsetScale: 2,
      vectorThickness: -3,
      pointColor: "#22ff99",
      wireframeColor: "#111111",
      wireframeOpacityPercent: -20,
    });

    expect(controller.getSettings(target)).toMatchObject({
      shaderColorMode: "monochrome",
      shaderMonoColor: "#ff3366",
      surfaceColorSource: "solid",
      vectorAlphaPercent: 100,
      vectorColorMode: "x",
      vectorMonoColor: "#44ccff",
      vectorSurfaceOffsetScale: 1,
      vectorThickness: 0.1,
      pointColor: "#22ff99",
      wireframeColor: "#111111",
      wireframeOpacityPercent: 0,
    });
  });

  it("canonicalizes per-target quantity aliases when patching local settings", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "arch", kind: "object" as const };

    controller.patchTarget(target, { activeQuantityId: "h_eff" });

    expect(controller.getSettings(target).activeQuantityId).toBe("H_eff");
  });

  it("normalizes surface color source while preserving legacy color mode compatibility", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "arch", kind: "object" as const };

    controller.patchTarget(target, { surfaceColorSource: "component_x" });

    expect(controller.getSettings(target)).toMatchObject({
      shaderColorMode: "x",
      surfaceColorSource: "component_x",
    });

    controller.patchTarget(target, {
      shaderColorMode: "magnitude",
      surfaceColorSource: undefined,
    });

    expect(controller.getSettings(target)).toMatchObject({
      shaderColorMode: "magnitude",
      surfaceColorSource: "magnitude",
    });

    controller.patchTarget(target, {
      shaderColorMode: undefined,
      surfaceColorSource: undefined,
    });

    expect(controller.getSettings(target)).toMatchObject({
      shaderColorMode: "orientation",
      surfaceColorSource: "orientation",
    });
  });

  it("serializes only wireframe and vector Airbox properties through one canonical patch", () => {
    expect(
      airboxVisualizationStatePatchFromTargetPatch({
        activeQuantityId: "h_eff",
        boundsVisible: true,
        geometryScope: "surface",
        surfaceOpacityPercent: 44,
        shaderColorMode: "monochrome",
        shaderMonoColor: "#ffffff",
        surfaceColorSource: "solid",
        surfaceProjectionMode: "surface_faces",
        viewportColorbarVisible: true,
        pointsVisible: true,
        vectorAlphaPercent: 44,
        vectorBudget: 256,
        vectorColorMode: "magnitude",
        vectorLengthScale: 1.5,
        vectorMonoColor: "#66aaff",
        vectorThickness: 2,
        vectorsVisible: true,
        pointColor: "#66eeff",
        scalarColorPalette: "inferno",
        wireframeColor: "#888888",
        wireframeOpacityPercent: 75,
        wireframeVisible: true,
        shaderVisible: true,
        visible: true,
      }, []),
    ).toMatchObject({
      layers: {
        airbox: {
          bounds: { visible: true },
          vectors: { density: 256, domain: "airbox_only", visible: true },
          visible: true,
          wireframe: { opacity: 0.75, visible: true },
        },
      },
      overrides: [
        {
          scope: "airbox",
          scope_id: "airbox",
          display: {
            bounds: { visible: true },
            geometry_scope: "surface",
            vectors: { visible: true },
            visible: true,
            wireframe: { opacity: 0.75, visible: true },
          },
          quantity: { active_quantity_id: "H_eff" },
          style: {
            scalar_color_palette: "inferno",
            vector_alpha: 0.44,
            vector_budget: 256,
            vector_color_mode: "magnitude",
            vector_length_scale: 1.5,
            vector_mono_color: "#66aaff",
            vector_thickness: 2,
            wireframe_color: "#888888",
          },
          visible: true,
        },
      ],
    });
    expect(
      airboxLocalVisualizationPatchFromTargetPatch({
        shaderColorMode: "monochrome",
        shaderMonoColor: "#ffffff",
        surfaceColorSource: "solid",
        vectorAlphaPercent: 44,
        vectorColorMode: "magnitude",
        vectorThickness: 2,
        pointColor: "#66eeff",
        wireframeColor: "#888888",
        wireframeOpacityPercent: 75,
        airboxSyntheticVectorsEnabled: true,
      }),
    ).toEqual({
      airboxSyntheticVectorsEnabled: true,
    });
  });

  it("resets airbox layers and removes its quantity and style override atomically", () => {
    expect(
      resetAirboxVisualizationState({
        layers: {
          airbox: {
            bounds: { opacity: 0.2, visible: true },
            points: { opacity: 0.3, visible: true },
            surface: { opacity: 0.4, visible: false },
          },
        },
        overrides: [
          {
            scope: "airbox",
            scope_id: "airbox",
            quantity: { active_quantity_id: "H_eff" },
            style: { vector_alpha: 0.4 },
          },
          {
            scope: "object",
            scope_id: "film",
            quantity: { active_quantity_id: "m" },
          },
        ],
      } as never),
    ).toMatchObject({
      layers: {
        airbox: {
          bounds: { opacity: 1, visible: false },
          vectors: { density: 1200, domain: "airbox_only", visible: false },
          visible: true,
          wireframe: { opacity: 1, visible: false },
        },
      },
      overrides: [
        {
          scope: "object",
          scope_id: "film",
          quantity: { active_quantity_id: "m" },
        },
      ],
    });
  });

  it("serializes airbox vector length and thickness as per-airbox overrides", () => {
    const patch = airboxVisualizationStatePatchFromTargetPatch(
      {
        vectorLengthScale: 2.25,
        vectorThickness: 1.5,
      },
      [],
    );

    expect(patch).toEqual({
      overrides: [
        {
          scope: "airbox",
          scope_id: "airbox",
          style: {
            vector_length_scale: 2.25,
            vector_thickness: 1.5,
          },
        },
      ],
    });
    expect(patch).not.toHaveProperty("vector_style");
  });

  it("keeps only renderer-local airbox switches in local optimistic patches", () => {
    expect(
      airboxLocalVisualizationPatchFromTargetPatch({
        vectorLengthScale: 2,
        vectorCenteringEnabled: false,
      }),
    ).toEqual({
      vectorCenteringEnabled: false,
    });
  });

  it("resolves canonical target ids from object and airbox selections", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "object.visualization",
        label: "Free layer",
        nodeId: "model:object:free-layer:visualization",
        objectId: "free-layer",
        ref: null,
      }),
    ).toEqual({
      id: "object:free-layer",
      kind: "object",
      label: "Free layer",
    });

    expect(
      resolveVisualizationTargetFromSelection({
        kind: "object.visualization",
        label: "Free layer",
        nodeId: "model:object:free-layer:visualization",
        objectId: "free-layer",
        ref: {
          kind: "object.visualization",
          nodeId: "model:object:free-layer:visualization",
          objectId: "free-layer",
          type: "scene-object",
          visualizationTargetId: "object:free-layer",
        },
      }),
    ).toEqual({
      id: "object:free-layer",
      kind: "object",
      label: "Free layer",
    });

    expect(
      resolveVisualizationTargetFromSelection({
        kind: "airbox.visualization",
        label: "Airbox Visualization",
        nodeId: "model:airbox:visualization",
        objectId: null,
        ref: null,
      }),
    ).toEqual(AIRBOX_VISUALIZATION_TARGET);

    expect(
      resolveVisualizationTargetFromSelection({
        kind: "object.region.visualization",
        label: "Core region",
        nodeId: "model:object:free-layer:regions:core:visualization",
        objectId: "free-layer",
        ref: {
          kind: "object.region.visualization",
          nodeId: "model:object:free-layer:regions:core:visualization",
          objectId: "free-layer",
          regionId: "region:core",
          type: "scene-object",
          visualizationTargetId: "region:free-layer:region%3Acore",
        },
      }),
    ).toEqual({
      id: "region:free-layer:region%3Acore",
      kind: "region",
      label: "Core region",
    });

    expect(
      resolveVisualizationTargetFromSelection({
        kind: "mesh-part",
        label: "Film mesh",
        nodeId: "part-film",
        objectId: "projection-film",
        ref: {
          kind: "mesh-part",
          nodeId: "part-film",
          objectId: "projection-film",
          type: "mesh-part",
          visualizationTargetId: "mesh-part:part-film",
        },
      }),
    ).toEqual({
      id: "object:projection-film",
      kind: "object",
      label: "Film mesh",
    });
  });

  it("resolves an FDM cell selection to the structured-grid visualization target", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "fdm.cell",
        label: "Cell 7",
        nodeId: "model:mesh:grid",
        objectId: null,
        ref: {
          cellOrdinal: "7",
          gridFingerprint: "grid-1",
          ijk: [1, 2, 0],
          kind: "fdm.cell",
          maskState: "active-unassigned",
          membershipRevision: "mesh-1:membership-1",
          nodeId: "model:mesh:grid",
          numericRegionId: 0,
          regionId: null,
          type: "fdm-cell",
          visualizationTargetId: "fdm-domain",
        },
      }),
    ).toEqual({
      id: "fdm-domain",
      kind: "fdm-domain",
      label: "Cell 7",
    });
  });

  it("does not fill the whole authored FDM universe before membership is realized", () => {
    const settings = DEFAULT_FDM_DOMAIN_VISUALIZATION;

    expect(settings).toMatchObject({
      renderMode: "wireframe",
      shaderVisible: false,
      wireframeVisible: true,
      visible: true,
    });
  });

  it("fail-closes shader and vectors while the FDM membership is unavailable", () => {
    const settings = resolveFdmViewportVisualizationSettings(
      {
        ...DEFAULT_FDM_DOMAIN_VISUALIZATION,
        shaderVisible: true,
        vectorsVisible: true,
      },
      false,
    );

    expect(settings).toMatchObject({
      renderMode: "wireframe",
      shaderVisible: false,
      surfaceColorSource: "solid",
      vectorsVisible: false,
    });
    expect(
      resolveFdmViewportVisualizationSettings(
        { ...DEFAULT_FDM_DOMAIN_VISUALIZATION, shaderVisible: true },
        true,
      ).shaderVisible,
    ).toBe(true);
  });

  it("resolves structured-grid Explorer selections to the same FDM target", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "mesh.grid.descriptor",
        label: "Structured Grid",
        nodeId: "model:mesh:grid",
        objectId: null,
        ref: {
          kind: "mesh.grid.descriptor",
          nodeId: "model:mesh:grid",
          scope: "descriptor",
          type: "fdm-domain",
          visualizationTargetId: "fdm-domain",
        },
      }),
    ).toEqual({
      id: "fdm-domain",
      kind: "fdm-domain",
      label: "Structured Grid",
    });
  });

  it("persists native multilayer target display settings and excludes FFT scratch selections", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "mesh.grid.layer",
        label: "Bottom layer",
        nodeId: "model:mesh:grid:layers:bottom",
        objectId: "bottom",
        ref: {
          kind: "mesh.grid.layer",
          layerId: "layer:bottom",
          nodeId: "model:mesh:grid:layers:bottom",
          scope: "layer",
          type: "fdm-domain",
          visualizationTargetId: "fdm-native-layer:layer%3Abottom",
        },
      }),
    ).toEqual({
      id: "fdm-native-layer:layer%3Abottom",
      kind: "fdm-native-layer",
      label: "Bottom layer",
    });
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "mesh.grid.common",
        label: "FFT scratch",
        nodeId: "model:mesh:grid:common",
        objectId: null,
        ref: {
          kind: "mesh.grid.common",
          nodeId: "model:mesh:grid:common",
          scope: "common",
          type: "fdm-domain",
          visualizationTargetId: "fdm-domain",
        },
      }),
    ).toBeNull();
    expect(
      visualizationStateOverrideFromTargetPatch(
        {
          id: "fdm-native-layer:layer%3Abottom",
          kind: "fdm-native-layer",
        },
        { visible: false },
      ),
    ).toMatchObject({
      scope: "fdm_native_layer",
      scope_id: "fdm-native-layer:layer%3Abottom",
      visible: false,
    });
  });

  it("preserves the dedicated FDM universe outside-support target from selection refs", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "mesh.grid.universe-outside-support",
        label: "Visualization",
        nodeId: "model:airbox:visualization",
        objectId: null,
        ref: {
          kind: "mesh.grid.universe-outside-support",
          nodeId: "model:airbox:visualization",
          scope: "universe-outside-support",
          type: "fdm-domain",
          visualizationTargetId: "fdm-universe-outside-support",
        },
      }),
    ).toEqual(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET);
  });

  it("normalizes shared FDM Airbox child labels to the Airbox target", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "airbox.mesh",
        label: "Mesh",
        nodeId: "model:airbox:mesh",
        objectId: null,
        ref: {
          kind: "airbox.mesh",
          nodeId: "model:airbox:mesh",
          type: "airbox",
          visualizationTargetId: "fdm-universe-outside-support",
        },
      }),
    ).toBeNull();
  });

  it("canonicalizes a technical Airbox carrier when resolving a public target", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "object.visualization",
        label: "Airbox",
        nodeId: "model:object:__air__:visualization",
        objectId: "__air__",
        ref: {
          kind: "object.visualization",
          nodeId: "model:object:__air__:visualization",
          objectId: "__air__",
          type: "scene-object",
          visualizationTargetId: "object:__air__",
        },
      }),
    ).toEqual(AIRBOX_VISUALIZATION_TARGET);
  });

  it("uses the canonical Airbox settings independently from FDM domain defaults", () => {
    const controller = new ObjectVisualizationController();
    const mainTarget = { id: "fdm-domain", kind: "fdm-domain" as const };

    controller.patchDefaults("fdm-domain", {
      surfaceOpacityPercent: 64,
      visible: false,
    });

    expect(controller.getSettings(mainTarget)).toMatchObject({
      surfaceOpacityPercent: 64,
      visible: false,
    });
    expect(controller.getSettings(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET)).toMatchObject(
      {
        ...DEFAULT_AIRBOX_VISUALIZATION,
        activeQuantityId: "H_demag",
      },
    );

    controller.patchTarget(mainTarget, { wireframeOpacityPercent: 11 });
    controller.patchTarget(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET, {
      wireframeOpacityPercent: 22,
    });

    expect(Object.keys(controller.getSnapshot().overrides).sort()).toEqual([
      "airbox",
      "fdm-domain",
    ]);
    expect(controller.getSettings(mainTarget).wireframeOpacityPercent).toBe(11);
    expect(
      controller.getSettings(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET)
        .wireframeOpacityPercent,
    ).toBe(22);
  });

  it("keeps an orphan part target separate from its Explorer node address", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "mesh.unassigned.part",
        label: "Recovered volume",
        nodeId: "model:mesh:unassigned:part%3Aorphan",
        objectId: null,
        ref: {
          carrierPartId: "part:orphan",
          kind: "mesh-part",
          nodeId: "model:mesh:unassigned:part%3Aorphan",
          objectId: null,
          type: "mesh-part",
          visualizationTargetId: "part:orphan",
        },
      }),
    ).toEqual({
      id: "part:orphan",
      kind: "part",
      label: "Recovered volume",
    });
  });

  it("resolves visualization Debug selections without changing canonical targets", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "airbox.visualization.debug",
        label: "Debug",
        nodeId: "model:airbox:visualization:debug",
        objectId: null,
        ref: {
          kind: "airbox.visualization.debug",
          nodeId: "model:airbox:visualization:debug",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      }),
    ).toEqual(AIRBOX_VISUALIZATION_TARGET);

    expect(
      resolveVisualizationTargetFromSelection({
        kind: "object.visualization.debug",
        label: "Debug",
        nodeId: "model:object:free-layer_geom:visualization:debug",
        objectId: "free-layer_geom",
        ref: {
          kind: "object.visualization.debug",
          nodeId: "model:object:free-layer_geom:visualization:debug",
          objectId: "free-layer_geom",
          type: "scene-object",
          visualizationTargetId: "object:free-layer",
        },
      }),
    ).toEqual({ id: "object:free-layer", kind: "object", label: "Debug" });

    expect(
      resolveVisualizationTargetFromSelection({
        kind: "object.region.visualization.debug",
        label: "Debug",
        nodeId: "model:object:free-layer:regions:core:visualization:debug",
        objectId: "free-layer",
        ref: {
          kind: "object.region.visualization.debug",
          nodeId: "model:object:free-layer:regions:core:visualization:debug",
          objectId: "free-layer",
          regionId: "core/shell:top",
          type: "scene-object",
          visualizationTargetId: "region:free-layer:core%2Fshell%3Atop",
        },
      }),
    ).toEqual({
      id: "region:free-layer:core%2Fshell%3Atop",
      kind: "region",
      label: "Debug",
    });
  });

  it("resolves the multilayer Airbox target selection to the canonical Airbox target", () => {
    expect(
      resolveVisualizationTargetFromSelection({
        kind: "airbox.multilayer.target",
        label: "Multilayer H_demag target",
        nodeId: "model:airbox:multilayer-target",
        objectId: null,
        ref: {
          kind: "airbox.multilayer.target",
          nodeId: "model:airbox:multilayer-target",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      }),
    ).toEqual(AIRBOX_VISUALIZATION_TARGET);

    expect(
      resolveVisualizationTargetFromSelection({
        kind: "airbox.multilayer.target",
        label: "Multilayer H_demag target",
        nodeId: "model:airbox:multilayer-target",
        objectId: null,
        ref: {
          kind: "airbox.multilayer.target",
          nodeId: "model:airbox:multilayer-target",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      }),
    ).toEqual(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET);

    expect(
      resolveVisualizationTargetFromSelection({
        kind: "airbox.root",
        label: "Airbox",
        nodeId: "model:airbox",
        objectId: null,
        ref: {
          kind: "airbox.root",
          nodeId: "model:airbox",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      }),
    ).toEqual(AIRBOX_VISUALIZATION_TARGET);
  });

  it.each([
    "airbox.mesh",
    "airbox.mesh.parameters",
    "airbox.mesh.quality-gates",
    "airbox.mesh.statistics",
    "airbox.mesh.topology",
    "airbox.mesh.build",
  ] as const)(
    "does not resolve %s as a display-edit target",
    (kind) => {
      const nodeId = `model:${kind.replaceAll(".", ":")}`;
      expect(
        resolveVisualizationTargetFromSelection({
          kind,
          label: kind,
          nodeId,
          objectId: null,
          ref: {
            kind,
            nodeId,
            type: "airbox",
            visualizationTargetId: "airbox",
          },
        }),
      ).toBeNull();
    },
  );

  it("patches and clears target overrides without storing resource data", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };

    controller.patchTarget(target, {
      surfaceOpacityPercent: 41,
      renderMode: "wireframe",
      vectorsVisible: true,
    });

    expect(controller.getSettings(target)).toMatchObject({
      surfaceOpacityPercent: 41,
      shaderVisible: false,
      vectorsVisible: true,
      wireframeVisible: true,
    });
    expect(controller.getSnapshot().overrides[visualizationTargetKey(target)])
      .toMatchObject({
        surfaceOpacityPercent: 41,
        pointsVisible: false,
        shaderVisible: false,
        wireframeVisible: true,
      });
    expect(controller.getSnapshot().overrides[visualizationTargetKey(target)])
      .not.toHaveProperty("renderMode");

    controller.clearTarget(target);

    expect(controller.getSettings(target)).toMatchObject({
      surfaceOpacityPercent: 100,
      renderMode: "surface",
    });
  });

  it("stores region visualization overrides independently from the owner object", () => {
    const controller = new ObjectVisualizationController();
    const objectTarget = { id: "film", kind: "object" as const };
    const regionTarget = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
    };

    controller.patchTarget(objectTarget, { visible: false });
    controller.patchTarget(regionTarget, { surfaceOpacityPercent: 35 });

    expect(controller.getSnapshot().overrides[visualizationTargetKey(objectTarget)])
      .toMatchObject({ visible: false });
    expect(controller.getSnapshot().overrides[visualizationTargetKey(regionTarget)])
      .toMatchObject({ surfaceOpacityPercent: 35 });
    expect(controller.getSettings(regionTarget)).toMatchObject({
      surfaceOpacityPercent: 35,
      visible: false,
    });
  });

  it("keeps only explicitly overridden region display passes independent", () => {
    const controller = new ObjectVisualizationController();
    const objectTarget = { id: "film", kind: "object" as const };
    const regionTarget = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
    };

    controller.patchTarget(objectTarget, {
      shaderVisible: false,
      vectorsVisible: true,
      wireframeVisible: true,
    });
    controller.patchTarget(regionTarget, { wireframeVisible: false });

    const owner = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target: objectTarget,
    });
    const region = resolveTargetVisualization({
      inheritedSettings: owner.settings,
      snapshot: controller.getSnapshot(),
      target: regionTarget,
    });

    expect(region.settings).toMatchObject({
      shaderVisible: false,
      vectorsVisible: true,
      wireframeVisible: false,
      visible: true,
    });
  });

  it("does not activate a region display pass when visible alone is enabled", () => {
    const controller = new ObjectVisualizationController();
    const target = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
    };

    controller.patchTarget(target, { visible: true });

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
      }).effectiveSettings,
    ).toMatchObject({
      pointsVisible: false,
      primitiveVisible: false,
      shaderVisible: false,
      vectorsVisible: false,
      visible: true,
      wireframeVisible: false,
    });
  });

  it("enables a region display pass independently when the owner is hidden", () => {
    const controller = new ObjectVisualizationController();
    const ownerTarget = { id: "object:film", kind: "object" as const };
    const regionTarget = {
      id: "region:film:film%3Acore",
      kind: "region" as const,
    };
    controller.patchTarget(ownerTarget, {
      shaderVisible: false,
      visible: false,
      wireframeVisible: false,
    });
    controller.patchTarget(regionTarget, {
      shaderVisible: true,
      visible: true,
    });

    const ownerSettings = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target: ownerTarget,
    }).settings;
    expect(
      resolveTargetVisualization({
        inheritedSettings: ownerSettings,
        snapshot: controller.getSnapshot(),
        target: regionTarget,
      }).effectiveSettings,
    ).toMatchObject({
      shaderVisible: true,
      visible: true,
      wireframeVisible: false,
    });
  });

  it("keeps the external-store snapshot reference stable between changes", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };
    const initial = controller.getSnapshot();

    expect(controller.getSnapshot()).toBe(initial);

    controller.patchTarget(target, {
      surfaceOpacityPercent: 41,
      renderMode: "wireframe",
    });

    const patched = controller.getSnapshot();
    expect(patched).not.toBe(initial);
    expect(controller.getSnapshot()).toBe(patched);

    controller.patchTarget(target, {
      surfaceOpacityPercent: 41,
      renderMode: "wireframe",
    });

    expect(controller.getSnapshot()).toBe(patched);

    controller.clearTarget(target);

    const cleared = controller.getSnapshot();
    expect(cleared).not.toBe(patched);
    expect(controller.getSnapshot()).toBe(cleared);
  });

  it("normalizes render-mode patches into primitive layer flags", () => {
    expect(renderModePatch("surface+edges")).toMatchObject({
      pointsVisible: false,
      shaderVisible: true,
      wireframeVisible: true,
    });
    expect(renderModePatch("points")).toMatchObject({
      pointsVisible: true,
      shaderVisible: false,
      wireframeVisible: false,
    });
  });

  it("keeps display-pass toggles editable after a render-mode override", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "arch-waveguide", kind: "object" as const };

    controller.patchTarget(target, {
      geometryScope: "full",
      ...renderModePatch("surface+edges"),
    });
    controller.patchTarget(target, { shaderVisible: false });

    expect(controller.getSettings(target)).toMatchObject({
      geometryScope: "full",
      renderMode: "wireframe",
      shaderVisible: false,
      wireframeVisible: true,
    });

    controller.patchTarget(target, { pointsVisible: true });

    expect(controller.getSettings(target)).toMatchObject({
      pointsVisible: true,
      renderMode: "points",
      shaderVisible: false,
      wireframeVisible: true,
    });
    expect(controller.getSnapshot().overrides[visualizationTargetKey(target)])
      .not.toHaveProperty("renderMode");
  });

  it("stores global render-mode defaults as canonical display flags", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "arch-waveguide", kind: "object" as const };

    controller.patchDefaults("object", renderModePatch("points"));

    expect(controller.getSettings(target)).toMatchObject({
      pointsVisible: true,
      renderMode: "points",
      shaderVisible: false,
      wireframeVisible: false,
    });
    expect(controller.getSnapshot().defaults.object).toMatchObject({
      pointsVisible: true,
      shaderVisible: false,
      wireframeVisible: false,
    });
    expect(controller.getSnapshot().defaults.object).not.toHaveProperty(
      "renderMode",
    );
  });

  it("merges per-target overrides over a caller-provided global base", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };

    controller.patchTarget(target, {
      surfaceOpacityPercent: 35,
      wireframeVisible: true,
    });

    expect(
      resolveVisualizationSettings(controller.getSnapshot(), target, {
        ...DEFAULT_OBJECT_VISUALIZATION,
        boundsVisible: false,
        geometryScope: "full",
        surfaceOpacityPercent: 80,
        pointsVisible: true,
        renderMode: "points",
        shaderVisible: false,
        vectorsVisible: true,
        visible: true,
        wireframeVisible: false,
      }),
    ).toMatchObject({
      surfaceOpacityPercent: 35,
      boundsVisible: false,
      pointsVisible: true,
      shaderVisible: false,
      vectorsVisible: true,
      wireframeVisible: true,
    });
  });

  it("resolves object targets from canonical global vector state before local overrides", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };
    const visualizationState = {
      layers: {
        vectors: {
          density: 512,
          domain: "full_domain",
          visible: true,
        },
      },
      revision: 11,
      vector_glyphs: true,
      vector_style: {
        length_scale: 2.25,
      },
    };

    expect(
      resolveGlobalObjectVisualizationSettings(visualizationState as never),
    ).toMatchObject({
      vectorBudget: 512,
      vectorLengthScale: 2.25,
      vectorsVisible: true,
    });

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: visualizationState as never,
      }),
    ).toMatchObject({
      effectiveSettings: {
        vectorBudget: 512,
        vectorLengthScale: 2.25,
        vectorsVisible: true,
      },
      override: null,
      revision: "0:11",
      settings: {
        vectorBudget: 512,
        vectorLengthScale: 2.25,
        vectorsVisible: true,
      },
    });

    controller.patchTarget(target, {
      vectorBudget: 64,
      vectorLengthScale: 0.75,
      vectorsVisible: false,
    });

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: visualizationState as never,
      }),
    ).toMatchObject({
      effectiveSettings: {
        vectorBudget: 64,
        vectorLengthScale: 0.75,
        vectorsVisible: false,
      },
      override: {
        vectorBudget: 64,
        vectorLengthScale: 0.75,
        vectorsVisible: false,
      },
      revision: "1:11",
      settings: {
        vectorBudget: 64,
        vectorLengthScale: 0.75,
        vectorsVisible: false,
      },
    });
  });

  it("does not seed the FDM domain from global FEM visualization state", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "fdm-domain", kind: "fdm-domain" as const };
    const visualizationState = {
      active_quantity_id: "H_eff",
      colormap: "inferno",
      layers: {
        bounds: { opacity: 0.25, visible: true },
        points: { opacity: 0.35, visible: true },
        surface: { opacity: 0.45, visible: false },
        vectors: { density: 17, visible: true },
        wireframe: { visible: true },
      },
      revision: 19,
      vector_glyphs: true,
      vector_style: {
        color_mode: "x",
        length_scale: 2.5,
        thickness: 3,
      },
    };

    controller.patchDefaults("fdm-domain", { surfaceOpacityPercent: 64 });
    controller.patchTarget(target, { activeQuantityId: "H_demag" });
    controller.patchViewportPreferences(target, { vectorCenteringEnabled: false });

    const resolved = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target,
      visualizationState: visualizationState as never,
    });

    expect(resolved.baseSettings).toEqual(DEFAULT_FDM_DOMAIN_VISUALIZATION);
    expect(resolved.settings).toMatchObject({
      activeQuantityId: "H_demag",
      boundsVisible: false,
      pointsVisible: false,
      scalarColorPalette: "viridis",
      shaderVisible: false,
      surfaceOpacityPercent: 64,
      vectorBudget: 1200,
      vectorCenteringEnabled: false,
      vectorColorMode: "orientation",
      vectorsVisible: false,
      wireframeVisible: true,
    });
  });

  it("uses the effective object registry settings instead of global visualization defaults", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };

    const resolved = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target,
      visualizationState: {
        revision: 14,
        overrides: [
          {
            scope: "object",
            scope_id: "free-layer",
            style: { surface_projection_mode: "raw_nodal" },
          },
        ],
        targets: {
          airbox: {} as never,
          objects: [
            {
                label: "Free layer",
                scope: "object",
                scope_id: "free-layer",
                settings: {
                  active_quantity_id: "m",
                  bounds_visible: false,
                  geometry_scope: "surface",
                  opacity: 1,
                  point_color: "#ffffff",
                  points_visible: false,
                  render_mode: "surface",
                  scalar_color_palette: "viridis",
                  surface_color_source: "orientation",
                  surface_mono_color: "#ffffff",
                  surface_projection_mode: "thickness_average_z",
                  surface_visible: true,
                  vector_alpha: 1,
                  vector_budget: 1200,
                  vector_color_mode: "orientation",
                  vector_length_scale: 1,
                  vector_mono_color: "#ffffff",
                  vector_thickness: 1,
                  vectors_visible: false,
                  viewport_colorbar_visible: false,
                  visible: true,
                  wireframe_color: "#ffffff",
                  wireframe_opacity: 1,
                  wireframe_visible: false,
                },
                source: "scene_object",
            },
          ],
          parts: [],
        },
      } as never,
    });

    expect(resolved.effectiveSettings).toMatchObject({
      surfaceProjectionMode: "thickness_average_z",
      wireframeVisible: false,
    });
    expect(resolved.override).toMatchObject({
      surfaceProjectionMode: "raw_nodal",
    });
  });

  it("defaults a legacy registry entry's independent wireframe scope to Surface", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "film", kind: "object" as const };

    const resolved = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target,
      visualizationState: {
        revision: 16,
        overrides: [],
        targets: {
          airbox: {} as never,
          objects: [
            {
              label: "Film",
              scope: "object",
              scope_id: "film",
              settings: {
                active_quantity_id: "m",
                geometry_scope: "full",
                vector_budget: 37,
                wireframe_visible: true,
              },
              source: "scene_object",
            },
          ],
          parts: [],
        },
      } as never,
    });

    expect(resolved.settings).toMatchObject({
      geometryScope: "full",
      vectorBudget: 37,
      wireframeGeometryScope: "surface",
      wireframeVisible: true,
    });
  });

  it("hydrates an explicit Full wireframe scope independently from vector geometry scope", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "film", kind: "object" as const };

    const resolved = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target,
      visualizationState: {
        revision: 17,
        overrides: [],
        targets: {
          airbox: {} as never,
          objects: [
            {
              label: "Film",
              scope: "object",
              scope_id: "film",
              settings: {
                active_quantity_id: "m",
                geometry_scope: "surface",
                vector_budget: 37,
                wireframe_geometry_scope: "full",
                wireframe_visible: true,
              },
              source: "scene_object",
            },
          ],
          parts: [],
        },
      } as never,
    });

    expect(resolved.settings).toMatchObject({
      geometryScope: "surface",
      vectorBudget: 37,
      wireframeGeometryScope: "full",
      wireframeVisible: true,
    });
  });

  it("hydrates a persisted wireframe scope override without changing other display settings", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "film", kind: "object" as const };

    const resolved = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target,
      visualizationState: {
        revision: 18,
        overrides: [
          {
            scope: "object",
            scope_id: "film",
            display: { wireframe_geometry_scope: "full" },
          },
        ],
      } as never,
    });

    expect(resolved.settings).toMatchObject({
      geometryScope: "surface",
      vectorBudget: DEFAULT_OBJECT_VISUALIZATION.vectorBudget,
      wireframeGeometryScope: "full",
      wireframeVisible: DEFAULT_OBJECT_VISUALIZATION.wireframeVisible,
    });
  });

  it("normalizes scalar quantities from the effective target registry to colormap rendering", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };
    const visualizationState = {
      revision: 15,
      targets: {
        airbox: {} as never,
        objects: [
          {
            label: "Free layer",
            scope: "object",
            scope_id: "free-layer",
            settings: {
              active_quantity_id: "frozen_spins",
              surface_color_source: "orientation",
            },
            source: "scene_object",
          },
        ],
        parts: [],
      },
    } as never;

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState,
      }).settings,
    ).toMatchObject({
      activeQuantityId: "frozen_spins",
      surfaceColorSource: "colormap",
    });
  });

  it("uses the effective mesh-part registry settings instead of object defaults", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "part:part-film", kind: "part" as const };

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: {
          revision: 15,
          targets: {
            airbox: {} as never,
            objects: [],
            parts: [
              {
                label: "Film mesh part",
                scope: "part",
                scope_id: "part-film",
                settings: {
                  active_quantity_id: "m",
                  bounds_visible: false,
                  geometry_scope: "surface",
                  opacity: 1,
                  point_color: "#ffffff",
                  points_visible: false,
                  render_mode: "wireframe",
                  scalar_color_palette: "viridis",
                  surface_color_source: "orientation",
                  surface_mono_color: "#ffffff",
                  surface_projection_mode: "raw_nodal",
                  surface_visible: false,
                  vector_alpha: 1,
                  vector_budget: 1200,
                  vector_color_mode: "orientation",
                  vector_length_scale: 1,
                  vector_mono_color: "#ffffff",
                  vector_thickness: 1,
                  vectors_visible: false,
                  viewport_colorbar_visible: false,
                  visible: true,
                  wireframe_color: "#ffffff",
                  wireframe_opacity: 1,
                  wireframe_visible: true,
                },
                source: "mesh_part",
              },
            ],
          },
        } as never,
      }).effectiveSettings,
    ).toMatchObject({
      shaderVisible: false,
      wireframeVisible: true,
    });

  });

  it("preserves viewport colorbar visibility from the effective target registry", () => {
    const controller = new ObjectVisualizationController();

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target: { id: "object:film", kind: "object" },
        visualizationState: {
          revision: 4,
          targets: {
            airbox: {} as never,
            objects: [
              {
                scope: "object",
                scope_id: "film",
                settings: {
                  viewport_colorbar_visible: true,
                } as never,
              },
            ],
            parts: [],
          },
        } as never,
      }).effectiveSettings.viewportColorbarVisible,
    ).toBe(true);
  });

  it("serializes a canonical part target back to the exact mesh carrier scope id", () => {
    expect(
      visualizationStateOverrideFromTargetPatch(
        { id: "part:part-film", kind: "part" },
        { visible: true },
      ),
    ).toMatchObject({
      scope: "part",
      scope_id: "part-film",
      visible: true,
    });
  });

  it("keeps a pending target patch until the backend response contains that target override", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };
    controller.patchDefaults("object", {
      surfaceProjectionMode: "raw_nodal",
      wireframeVisible: false,
    });
    controller.patchTarget(target, { wireframeVisible: false });
    controller.patchTargetPending(target, { shaderVisible: false }, 14, "test-shader");

    const stateAtPendingRevision = {
      revision: 14,
      targets: {
        airbox: {} as never,
        objects: [
          {
            scope: "object",
            scope_id: "free-layer",
            settings: {
              surface_projection_mode: "thickness_average_z",
              surface_visible: true,
              wireframe_visible: true,
            } as never,
          },
        ],
        parts: [],
      },
    };

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: stateAtPendingRevision as never,
      }).settings,
    ).toMatchObject({
      shaderVisible: false,
      surfaceProjectionMode: "thickness_average_z",
      wireframeVisible: true,
    });

    const unrelatedNewerState = {
      ...stateAtPendingRevision,
      revision: 15,
    };
    controller.acknowledgePendingTargetPatches(unrelatedNewerState as never);
    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: unrelatedNewerState as never,
      }).settings,
    ).toMatchObject({
      shaderVisible: false,
      surfaceProjectionMode: "thickness_average_z",
      wireframeVisible: true,
    });
    expect(controller.getSnapshot().pendingOverrides).not.toEqual({});

    controller.acknowledgePendingTargetPatches({
      ...unrelatedNewerState,
      overrides: [
        {
          scope: "object",
          scope_id: "free-layer",
          display: { surface: { visible: false } },
        },
      ],
    } as never);
    expect(controller.getSnapshot().pendingOverrides).toEqual({});
  });

  it("commits an acknowledged target patch for the local FDM renderer", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:fdm-left", kind: "object" as const };
    const patch = {
      surfaceColorSource: "magnitude" as const,
      vectorsVisible: true,
      wireframeVisible: true,
    };
    const persistedOverride = visualizationStateOverrideFromTargetPatch(
      target,
      patch,
    );

    expect(persistedOverride).not.toBeNull();
    controller.patchTargetPending(target, patch, 1, "test-ack");
    controller.acknowledgePendingTargetPatches({
      revision: 2,
      overrides: [persistedOverride!],
    } as never);

    expect(controller.getSnapshot().pendingOverrides).toEqual({});
    expect(controller.getSnapshot().overrides).toHaveProperty(
      "object:fdm-left",
      patch,
    );
    expect(resolveVisualizationSettings(controller.getSnapshot(), target)).toMatchObject({
      surfaceColorSource: "magnitude",
      vectorsVisible: true,
      wireframeVisible: true,
    });
  });

  it("tracks only serialized color fields in a pending target patch", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:film", kind: "object" as const };

    controller.patchTargetPending(target, { surfaceColorSource: "magnitude" }, 3, "test-color");

    expect(controller.getSnapshot().pendingOverrides?.["object:film"]?.patch).toEqual({
      surfaceColorSource: "magnitude",
    });
  });

  it("applies a pending FEM target patch before a backend target registry exists", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:fem-owned", kind: "object" as const };

    controller.patchTargetPending(
      target,
      { shaderVisible: false, wireframeVisible: true },
      14,
      "test-fem",
    );

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: {
          revision: 14,
          layers: {
            surface: { visible: true },
            wireframe: { visible: false },
          },
          overrides: [],
        } as never,
    }).settings,
    ).toMatchObject({
      shaderVisible: false,
      wireframeVisible: true,
    });
  });

  it("rejects only the pending overlays named by a failed session mutation", () => {
    const controller = new ObjectVisualizationController();
    const femTarget = { id: "object:fem-owned", kind: "object" as const };
    const fdmTarget = FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET;
    const nativeTarget = {
      id: "fdm-native-layer:bottom",
      kind: "fdm-native-layer" as const,
    };

    controller.patchTarget(femTarget, { wireframeVisible: false });
    controller.patchTargetPending(femTarget, { shaderVisible: false }, 14, "test-fem");
    controller.patchTargetPending(fdmTarget, { vectorsVisible: true }, 14, "test-fdm");
    controller.patchTargetPending(nativeTarget, { wireframeVisible: true }, 14, "test-native");

    controller.rejectPendingTargetPatches([
      visualizationTargetKey(fdmTarget),
      visualizationTargetKey(nativeTarget),
    ]);

    expect(controller.getSnapshot().pendingOverrides).toEqual({
      [visualizationTargetKey(femTarget)]: expect.objectContaining({
        patch: { shaderVisible: false },
      }),
    });
    expect(controller.getSnapshot().overrides).toEqual({
      [visualizationTargetKey(femTarget)]: { wireframeVisible: false },
    });
    expect(
      resolveVisualizationSettings(
        controller.getSnapshot(),
        fdmTarget,
      ).vectorsVisible,
    ).toBe(false);
    expect(
      resolveVisualizationSettings(
        controller.getSnapshot(),
        nativeTarget,
      ).wireframeVisible,
    ).toBe(true);
  });

  it("keeps a newer field transaction when an older parallel field transaction is rejected", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:film", kind: "object" as const };

    controller.patchTargetPending(target, { surfaceColorSource: "component_x" }, 14, "tx-color");
    controller.patchTargetPending(target, { vectorsVisible: true }, 14, "tx-vectors");
    controller.rejectPendingTargetPatches([visualizationTargetKey(target)], ["tx-color"]);

    expect(controller.getSnapshot().pendingOverrides?.[visualizationTargetKey(target)]).toMatchObject({
      patch: { vectorsVisible: true },
      fieldTransactionIds: { vectorsVisible: "tx-vectors" },
    });
    expect(
      resolveVisualizationSettings(controller.getSnapshot(), target).vectorsVisible,
    ).toBe(true);
  });

  it("clears a target pending overlay without deleting committed or viewport state", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:film", kind: "object" as const };
    controller.patchTarget(target, { wireframeVisible: false });
    controller.patchViewportPreferences(target, { primitiveVisible: true });
    controller.patchTargetPending(target, { shaderVisible: false }, 14, "test-clear");

    controller.clearPendingTarget(target);

    expect(controller.getSnapshot().pendingOverrides).toEqual({});
    expect(controller.getSnapshot().overrides).toEqual({
      "object:film": { wireframeVisible: false },
    });
    expect(controller.getSnapshot().viewportPreferences).toEqual({
      "object:film": { primitiveVisible: true },
    });
  });

  it("keeps client-only target rendering preferences outside pending registry patches", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };
    controller.patchViewportPreferences(target, {
      primitiveVisible: true,
      vectorCenteringEnabled: false,
    });

    const resolved = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target,
      visualizationState: {
        revision: 20,
        targets: {
          airbox: {} as never,
          objects: [
            {
              scope: "object",
              scope_id: "free-layer",
              settings: {
                surface_projection_mode: "thickness_average_z",
                surface_visible: true,
              } as never,
            },
          ],
          parts: [],
        },
      } as never,
    });

    expect(resolved.settings).toMatchObject({
      primitiveVisible: true,
      surfaceProjectionMode: "thickness_average_z",
      shaderVisible: true,
      vectorCenteringEnabled: false,
    });
    expect(controller.getSnapshot().pendingOverrides).toEqual({});
  });

  it("keeps manual scalar ranges local and scoped by target, quantity, and component", () => {
    const controller = new ObjectVisualizationController();
    const film = { id: "object:film", kind: "object" as const };
    const otherFilm = { id: "object:other-film", kind: "object" as const };
    const manual = {
      max: 3,
      min: -2,
      mode: "manual" as const,
      scale: "linear" as const,
      symmetric: false,
    };

    controller.patchTarget(film, {
      activeQuantityId: "H_ex",
      surfaceColorSource: "colormap",
    });
    controller.patchViewportPreferences(
      film,
      viewportRenderingPreferencesFromTargetPatch({
        scalarRangePreference: {
          component: "magnitude",
          policy: manual,
          quantityId: "h_ex",
        },
      }),
    );

    expect(viewportScalarRangePreferenceKey("h_ex", "scalar")).toBe(
      viewportScalarRangePreferenceKey("H_ex", "scalar"),
    );
    expect(
      resolveTargetVisualization({ snapshot: controller.getSnapshot(), target: film })
        .settings.scalarRangePolicy,
    ).toEqual(manual);
    expect(
      resolveTargetVisualization({ snapshot: controller.getSnapshot(), target: otherFilm })
        .settings.scalarRangePolicy,
    ).toBeUndefined();

    controller.patchTarget(film, { activeQuantityId: "m" });
    expect(
      resolveTargetVisualization({ snapshot: controller.getSnapshot(), target: film })
        .settings.scalarRangePolicy,
    ).toBeUndefined();
    controller.patchTarget(film, {
      activeQuantityId: "H_ex",
      surfaceColorSource: "component_x",
    });
    expect(
      resolveTargetVisualization({ snapshot: controller.getSnapshot(), target: film })
        .settings.scalarRangePolicy,
    ).toBeUndefined();

    expect(controller.getSnapshot().overrides["object:film"]).not.toHaveProperty(
      "scalarRangePreference",
    );
  });

  it.each([
    { max: 1, min: 1 },
    { max: Number.POSITIVE_INFINITY, min: -1 },
    { max: 1, min: Number.NaN },
  ])("ignores invalid manual scalar range limits: %o", ({ max, min }) => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:film", kind: "object" as const };
    controller.patchTarget(target, {
      activeQuantityId: "H_ex",
      surfaceColorSource: "colormap",
    });
    controller.patchViewportPreferences(
      target,
      viewportRenderingPreferencesFromTargetPatch({
        scalarRangePreference: {
          component: "scalar",
          policy: {
            max,
            min,
            mode: "manual",
            scale: "linear",
            symmetric: false,
          },
          quantityId: "H_ex",
        },
      }),
    );

    expect(
      resolveTargetVisualization({ snapshot: controller.getSnapshot(), target })
        .settings.scalarRangePolicy,
    ).toBeUndefined();
  });

  it("keeps primitive fallback disabled by default even when visualization state has a primitive layer", () => {
    expect(
      resolveGlobalObjectVisualizationSettings({
        layers: {
          primitives: {
            opacity: 1,
            visible: true,
          },
        },
      } as never),
    ).toMatchObject({
      primitiveVisible: false,
    });
  });

  it("uses canonical sampling max glyphs before legacy vector density", () => {
    expect(
      resolveGlobalObjectVisualizationSettings({
        layers: {
          vectors: {
            density: 512,
            domain: "full_domain",
            visible: true,
          },
        },
        sampling: {
          max_glyphs: 1536,
        },
        vector_density: 256,
        vector_glyphs: true,
      } as never),
    ).toMatchObject({
      vectorBudget: 1536,
      vectorsVisible: true,
    });
  });

  it("defaults scalar surface quantities to colormap instead of vector orientation coloring", () => {
    expect(
      resolveGlobalObjectVisualizationSettings({
        quantity: { active_quantity_id: "mat_ms" },
        vector_style: { color_mode: "orientation" },
      } as never),
    ).toMatchObject({
      activeQuantityId: "mat_ms",
      shaderColorMode: "magnitude",
      surfaceColorSource: "colormap",
      vectorColorMode: "orientation",
    });
  });

  it("applies backend-owned visibility overrides before local target overrides", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };
    const visualizationState = {
      overrides: [
        {
          scope: "object",
          scope_id: "free-layer",
          visible: false,
        },
      ],
      revision: 12,
    };

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: visualizationState as never,
      }),
    ).toMatchObject({
      effectiveSettings: {
        shaderVisible: false,
        vectorsVisible: false,
      },
      override: {
        visible: false,
      },
      settings: {
        visible: false,
      },
    });

    controller.patchTarget(target, { visible: true });

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: visualizationState as never,
      }),
    ).toMatchObject({
      override: {
        visible: true,
      },
      settings: {
        visible: true,
      },
    });
  });

  it("matches backend object overrides that use geometry suffixed scope ids", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:free-layer", kind: "object" as const };
    const visualizationState = {
      overrides: [
        {
          display: { wireframe: { visible: true } },
          scope: "object",
          scope_id: "free-layer_geom",
          visible: true,
        },
      ],
      revision: 12,
    };

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: visualizationState as never,
      }).settings,
    ).toMatchObject({
      visible: true,
      wireframeVisible: true,
    });
  });

  it("maps backend-owned display and style overrides into target settings", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };

    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
        visualizationState: {
          overrides: [
            {
              display: {
                bounds: { opacity: 0.2, visible: true },
                geometry_scope: "surface",
                opacity: 0.35,
                points: { opacity: 0.7, visible: true },
                surface: { opacity: 0.3, visible: false },
                vectors: { visible: true },
                visible: true,
                wireframe: { opacity: 0.45, visible: true },
              },
              scope: "object",
              scope_id: "free-layer",
              style: {
                scalar_color_palette: "inferno",
                surface_color_source: "solid",
                surface_projection_mode: "surface_faces",
                surface_mono_color: "#00ffaa",
                vector_alpha: 0.4,
                vector_budget: 384,
                vector_color_mode: "x",
                vector_length_scale: 1.75,
                vector_mono_color: "#ff00aa",
                vector_thickness: 2,
                point_color: "#66eeff",
                wireframe_color: "#111111",
              },
              quantity: {
                active_quantity_id: "h_demag",
              },
            },
          ],
          quantity: { active_quantity_id: "m" },
          revision: 13,
        } as never,
      }),
    ).toMatchObject({
      settings: {
        activeQuantityId: "H_demag",
        boundsOpacityPercent: 20,
        boundsVisible: true,
        geometryScope: "surface",
        pointOpacityPercent: 70,
        pointsVisible: true,
        surfaceOpacityPercent: 30,
        scalarColorPalette: "inferno",
        shaderMonoColor: "#00ffaa",
        shaderVisible: false,
        surfaceColorSource: "solid",
        surfaceProjectionMode: "surface_faces",
        vectorAlphaPercent: 40,
        vectorBudget: 384,
        vectorColorMode: "x",
        vectorLengthScale: 1.75,
        vectorMonoColor: "#ff00aa",
        vectorThickness: 2,
        pointColor: "#66eeff",
        vectorsVisible: true,
        visible: true,
        wireframeColor: "#111111",
        wireframeOpacityPercent: 45,
        wireframeVisible: true,
      },
    });
  });

  it("serializes target patches into backend-owned display and style overrides", () => {
    const patchWithProjection = {
      geometryScope: "surface",
      surfaceOpacityPercent: 35,
      scalarColorPalette: "inferno",
      shaderMonoColor: "#00ffaa",
      surfaceColorSource: "solid",
      surfaceProjectionMode: "surface_faces",
      vectorAlphaPercent: 40,
      vectorBudget: 384,
      vectorColorMode: "x",
      vectorLengthScale: 1.75,
      vectorMonoColor: "#ff00aa",
      vectorThickness: 2,
      pointColor: "#66eeff",
      vectorsVisible: false,
      visible: true,
      wireframeColor: "#111111",
      wireframeOpacityPercent: 45,
      wireframeVisible: true,
      activeQuantityId: "h_eff",
    } satisfies VisualizationTargetPatch & { surfaceProjectionMode: "surface_faces" };

    expect(
      visualizationStateOverrideFromTargetPatch(
        { id: "free-layer", kind: "object" },
        patchWithProjection,
      ),
    ).toMatchObject({
      display: {
        geometry_scope: "surface",
        surface: { opacity: 0.35 },
        vectors: { visible: false },
        visible: true,
        wireframe: { opacity: 0.45, visible: true },
      },
      scope: "object",
      scope_id: "free-layer",
      quantity: {
        active_quantity_id: "H_eff",
      },
      style: {
        scalar_color_palette: "inferno",
        surface_color_source: "solid",
        surface_projection_mode: "surface_faces",
        surface_mono_color: "#00ffaa",
        point_color: "#66eeff",
        vector_alpha: 0.4,
        vector_budget: 384,
        vector_color_mode: "x",
        vector_length_scale: 1.75,
        vector_mono_color: "#ff00aa",
        vector_thickness: 2,
        wireframe_color: "#111111",
      },
      visible: true,
    });
  });

  it("serializes surface, wireframe, and vector opacity independently", () => {
    const target = { id: "free-layer", kind: "object" as const };

    expect(
      visualizationStateOverrideFromTargetPatch(target, {
        surfaceOpacityPercent: 35,
      }),
    ).toEqual({
      display: { surface: { opacity: 0.35 } },
      scope: "object",
      scope_id: "free-layer",
    });
    expect(
      visualizationStateOverrideFromTargetPatch(target, {
        wireframeOpacityPercent: 45,
      }),
    ).toEqual({
      display: { wireframe: { opacity: 0.45 } },
      scope: "object",
      scope_id: "free-layer",
    });
    expect(
      visualizationStateOverrideFromTargetPatch(target, {
        vectorAlphaPercent: 55,
      }),
    ).toEqual({
      scope: "object",
      scope_id: "free-layer",
      style: { vector_alpha: 0.55 },
    });
  });

  it("persists the structured FDM domain through the session visualization contract", () => {
    const target = {
      id: "fdm-universe-outside-support",
      kind: "fdm-domain" as const,
    };
    const existing = [
      {
        scope: "object" as const,
        scope_id: "film",
        visible: true,
      },
    ];

    expect(visualizationStateOverrideFromTargetPatch(target, { visible: false }))
      .toMatchObject({
        scope: "airbox",
        scope_id: "airbox",
        visible: false,
      });
    expect(mergeVisualizationStateTargetOverride(existing, target, { visible: false }))
      .toEqual([
        existing[0],
        {
          scope: "airbox",
          scope_id: "airbox",
          display: { visible: false },
          visible: false,
        },
      ]);
  });

  it("defaults target surface projection to raw nodal", () => {
    expect(DEFAULT_OBJECT_VISUALIZATION).toMatchObject({
      surfaceProjectionMode: "raw_nodal",
    });
    expect(DEFAULT_AIRBOX_VISUALIZATION).toMatchObject({
      surfaceProjectionMode: "raw_nodal",
    });
  });

  it("serializes zero as an explicit vector budget", () => {
    expect(
      visualizationStateOverrideFromTargetPatch(
        { id: "free-layer", kind: "object" },
        { vectorBudget: 0 },
      ),
    ).toMatchObject({
      scope: "object",
      scope_id: "free-layer",
      style: {
        vector_budget: 0,
      },
    });

    expect(
      airboxVisualizationStatePatchFromTargetPatch({
        vectorBudget: 0,
      }),
    ).toMatchObject({
      layers: {
        airbox: {
          vectors: {
            density: 0,
            domain: "airbox_only",
          },
        },
      },
    });
  });

  it("merges legacy raw object overrides into canonical object targets", () => {
    expect(
      mergeVisualizationStateTargetOverride(
        [
          {
            scope: "object",
            scope_id: "free-layer",
            style: {
              surface_color_source: "solid",
              surface_mono_color: "#ffffff",
            },
          },
        ],
        { id: "object:free-layer", kind: "object" },
        {
          shaderMonoColor: "#00ffaa",
          vectorsVisible: true,
        },
      ),
    ).toEqual([
      {
        display: {
          vectors: {
            visible: true,
          },
        },
        scope: "object",
        scope_id: "free-layer",
        style: {
          surface_color_source: "solid",
          surface_mono_color: "#00ffaa",
        },
      },
    ]);
  });

  it("removes an inherited surface color override and prunes the empty target entry", () => {
    expect(
      removeTargetOverrideField(
        [
          {
            scope: "region",
            scope_id: "region:free-layer:core",
            style: { surface_color_source: "component_x" },
          },
        ],
        { id: "region:free-layer:core", kind: "region" },
        "surfaceColorSource",
      ),
    ).toEqual([]);
  });

  it("removes surface opacity without removing surface visibility", () => {
    expect(
      removeTargetOverrideField(
        [
          {
            scope: "object",
            scope_id: "free-layer",
            display: {
              opacity: 0.2,
              surface: { opacity: 0.35, visible: true },
              wireframe: { opacity: 0.45, visible: true },
            },
            style: { vector_alpha: 0.55 },
          },
        ],
        { id: "free-layer", kind: "object" },
        "surfaceOpacityPercent",
      ),
    ).toEqual([
      {
        scope: "object",
        scope_id: "free-layer",
        display: {
          surface: { visible: true },
          wireframe: { opacity: 0.45, visible: true },
        },
        style: { vector_alpha: 0.55 },
      },
    ]);
  });

  it("removes only the wireframe mesh scope and preserves vector geometry scope", () => {
    expect(
      removeTargetOverrideField(
        [
          {
            scope: "object",
            scope_id: "film",
            display: {
              geometry_scope: "full",
              wireframe_geometry_scope: "full",
              wireframe: { visible: true },
            },
          },
        ],
        { id: "object:film", kind: "object" },
        "wireframeGeometryScope",
      ),
    ).toEqual([
      {
        scope: "object",
        scope_id: "film",
        display: {
          geometry_scope: "full",
          wireframe: { visible: true },
        },
      },
    ]);
  });

  it("returns to the owner style after inherited deletion and a resource reload", () => {
    const target = { id: "region:free-layer:core", kind: "region" as const };
    const overrides = removeTargetOverrideField(
      [
        {
          scope: "region",
          scope_id: "fdm-universe-outside-support",
          style: { surface_color_source: "component_x" },
        },
      ],
      target,
      "surfaceColorSource",
    );

    expect(
      resolveTargetVisualization({
        inheritedSettings: {
          ...DEFAULT_OBJECT_VISUALIZATION,
          surfaceColorSource: "orientation",
        },
        snapshot: new ObjectVisualizationController().getSnapshot(),
        target,
        visualizationState: { overrides } as never,
      }).settings.surfaceColorSource,
    ).toBe("orientation");
  });

  it("removes only the inherited local field without clearing local render preferences", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:free-layer", kind: "object" as const };
    controller.patchTarget(target, { surfaceColorSource: "component_x" });
    controller.patchViewportPreferences(target, { primitiveVisible: true });

    controller.removeTargetOverrideField(target, "surfaceColorSource");

    expect(controller.getSnapshot().overrides).not.toHaveProperty("object:free-layer");
    expect(controller.getSnapshot().viewportPreferences).toMatchObject({
      "object:free-layer": { primitiveVisible: true },
    });
  });

  it("removes only the inherited field and preserves other serialized override fields", () => {
    expect(
      removeTargetOverrideField(
        [
          {
            scope: "object",
            scope_id: "free-layer",
            display: { wireframe: { visible: false } },
            style: {
              surface_color_source: "component_x",
              surface_mono_color: "#ffffff",
            },
          },
        ],
        { id: "object:free-layer", kind: "object" },
        "shaderColorMode",
      ),
    ).toEqual([
      {
        scope: "object",
        scope_id: "free-layer",
        display: { wireframe: { visible: false } },
        style: { surface_mono_color: "#ffffff" },
      },
    ]);
  });

  it("applies global object display defaults before per-target overrides", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "free-layer", kind: "object" as const };

    controller.patchDefaults("object", {
      boundsVisible: true,
      vectorsVisible: true,
    });

    expect(controller.getSettings(target)).toMatchObject({
      boundsVisible: true,
      vectorsVisible: true,
    });

    controller.patchTarget(target, {
      boundsVisible: false,
    });

    expect(controller.getSettings(target)).toMatchObject({
      boundsVisible: false,
      vectorsVisible: true,
    });

    controller.clearDefaults("object");

    expect(controller.getSettings(target)).toMatchObject({
      boundsVisible: false,
      vectorsVisible: false,
    });
  });

  it("maps backend airbox layer state into target visualization settings", () => {
    expect(
      resolveAirboxVisualizationSettingsFromState({
        layers: {
          airbox: {
            opacity: 0.31,
            points: { opacity: 1, visible: true },
          surface: { opacity: 0.31, visible: false },
            vectors: { density: 64, domain: "airbox_only", visible: true },
            visible: true,
            wireframe: { opacity: 1, visible: true },
          },
        },
      }),
    ).toMatchObject({
      surfaceOpacityPercent: 31,
      pointsVisible: true,
      renderMode: "points",
      shaderVisible: false,
      vectorBudget: 64,
      vectorsVisible: true,
      visible: true,
      wireframeVisible: true,
    });
  });

  it("derives airbox render mode from canonical display flags", () => {
    expect(
      resolveAirboxVisualizationSettingsFromState({
        targets: {
          airbox: {
            label: "Airbox",
            scope: "airbox",
            scope_id: "airbox",
            settings: {
              active_quantity_id: "H_demag",
              bounds_opacity: 1,
              bounds_visible: false,
              geometry_scope: "full",
              opacity: 0.28,
              point_color: "var(--fm-info)",
              point_opacity: 1,
              points_visible: false,
              render_mode: "surface",
              scalar_color_palette: "viridis",
              surface_color_source: "solid",
              surface_projection_mode: "raw_nodal",
              surface_mono_color: "var(--fm-airbox-fill)",
              surface_opacity: 0.28,
              surface_visible: false,
              viewport_colorbar_visible: false,
              vector_alpha: 1,
              vector_budget: 1200,
              vector_color_mode: "orientation",
              vector_length_scale: 1,
              vector_mono_color: "var(--fm-info)",
              vector_thickness: 1,
              vectors_visible: false,
              visible: true,
              wireframe_color: "var(--fm-airbox-wire)",
              wireframe_opacity: 1,
              wireframe_visible: true,
            },
            source: "airbox",
          },
          objects: [],
          parts: [],
        },
      }),
    ).toMatchObject({
      pointsVisible: false,
      renderMode: "wireframe",
      shaderVisible: false,
      wireframeVisible: true,
    });
  });

  it("uses the target registry as the airbox geometry and style source", () => {
    expect(
      resolveAirboxVisualizationSettingsFromState({
        layers: {
          airbox: {
            opacity: 0.31,
            points: { opacity: 1, visible: false },
            surface: { opacity: 0.31, visible: false },
            vectors: { density: 64, domain: "airbox_only", visible: false },
            visible: true,
            wireframe: { opacity: 1, visible: true },
          },
        },
        targets: {
          airbox: {
            label: "Airbox",
            scope: "airbox",
            scope_id: "airbox",
            settings: {
              ...DEFAULT_AIRBOX_VISUALIZATION,
              active_quantity_id: "h_eff",
              bounds_opacity: 1,
              bounds_visible: true,
              geometry_scope: "surface",
              opacity: 0.28,
              point_opacity: 1,
              points_visible: false,
              render_mode: "wireframe",
              scalar_color_palette: "inferno",
              surface_color_source: "solid",
              surface_projection_mode: "raw_nodal",
              surface_mono_color: "#112233",
              surface_opacity: 0.28,
              surface_visible: false,
              viewport_colorbar_visible: false,
              vector_alpha: 0.5,
              vector_budget: 256,
              vector_color_mode: "x",
              vector_length_scale: 1.75,
              vector_mono_color: "#445566",
              vector_thickness: 1.5,
              point_color: "#123abc",
              vectors_visible: false,
              visible: true,
              wireframe_color: "#778899",
              wireframe_opacity: 0.4,
              wireframe_visible: true,
            },
            source: "airbox",
          },
          objects: [],
          parts: [],
        },
      }),
    ).toMatchObject({
      boundsVisible: true,
      geometryScope: "surface",
      surfaceOpacityPercent: 31,
      scalarColorPalette: "inferno",
      shaderMonoColor: "#112233",
      vectorAlphaPercent: 50,
      vectorBudget: 256,
      vectorColorMode: "x",
      vectorLengthScale: 1.75,
      vectorMonoColor: "#445566",
      vectorThickness: 1.5,
      pointColor: "#123abc",
      wireframeColor: "#778899",
      wireframeOpacityPercent: 40,
    });
  });

  it("keeps airbox quantity target patches remotely addressable", () => {
    expect(
      airboxLocalVisualizationPatchFromTargetPatch({
        activeQuantityId: "h_eff",
      }),
    ).toEqual({});

    expect(
      airboxVisualizationStatePatchFromTargetPatch(
        {
          activeQuantityId: "h_eff",
        },
        [
          {
            scope: "object",
            scope_id: "free-layer",
            quantity: {
              active_quantity_id: "h_demag",
            },
          },
        ],
      ),
    ).toEqual({
      overrides: [
        {
          scope: "object",
          scope_id: "free-layer",
          quantity: {
            active_quantity_id: "H_demag",
          },
        },
        {
          scope: "airbox",
          scope_id: "airbox",
          quantity: {
            active_quantity_id: "H_eff",
          },
        },
      ],
    });
  });

  it("prefers backend Airbox quantity and palette over global presentation", () => {
    const settings = resolveAirboxVisualizationSettingsFromState({
      active_quantity_id: "m",
      quantity: { active_quantity_id: "m", colormap: "magma" },
      colormap: "jet",
      targets: {
        airbox: {
          label: "Airbox",
          scope: "airbox",
          scope_id: "airbox",
          settings: {
            active_quantity_id: "H_demag",
            bounds_opacity: 1,
            bounds_visible: false,
            geometry_scope: "full",
            opacity: 0.28,
            point_color: "var(--fm-info)",
            point_opacity: 1,
            points_visible: false,
            render_mode: "surface",
            scalar_color_palette: "plasma",
            surface_color_source: "solid",
            surface_projection_mode: "raw_nodal",
            surface_mono_color: "var(--fm-airbox-fill)",
            surface_opacity: 0.28,
            surface_visible: true,
            viewport_colorbar_visible: false,
            vector_alpha: 1,
            vector_budget: 1200,
            vector_color_mode: "orientation",
            vector_length_scale: 1,
            vector_mono_color: "var(--fm-info)",
            vector_thickness: 1,
            vectors_visible: false,
            visible: true,
            wireframe_color: "var(--fm-airbox-wire)",
            wireframe_opacity: 1,
            wireframe_visible: false,
          },
          source: "airbox",
        },
        objects: [],
        parts: [],
      },
    });
    expect(settings.activeQuantityId).toBe("H_demag");
    expect(settings.scalarColorPalette).toBe("plasma");
  });

  it("falls back to canonical visualization quantity before compatibility quantity", () => {
    expect(
      resolveAirboxVisualizationSettingsFromState({
        active_quantity_id: "m",
        quantity: { active_quantity_id: "H_demag" },
      }).activeQuantityId,
    ).toBe("H_demag");
  });

  it("does not inherit global H_eff quantity into airbox compatibility state", () => {
    expect(
      resolveAirboxVisualizationSettingsFromState({
        active_quantity_id: "H_eff",
        quantity: { active_quantity_id: "H_eff" },
      }).activeQuantityId,
    ).toBe("H_demag");
  });

  it("canonicalizes serialized target quantity patches", () => {
    expect(
      visualizationStateOverrideFromTargetPatch(
        { id: "free-layer", kind: "object" },
        { activeQuantityId: "h_eff" },
      ),
    ).toMatchObject({
      quantity: { active_quantity_id: "H_eff" },
    });
  });

  it("updates stale backend airbox visibility overrides when patching layer visibility", () => {
    const patch = airboxVisualizationStatePatchFromTargetPatch(
      {
        visible: true,
      },
      [
        {
          display: {
            visible: false,
          },
          quantity: {
            active_quantity_id: "H_demag",
          },
          scope: "airbox",
          scope_id: "airbox",
          visible: false,
        },
      ],
    );

    expect(patch).toMatchObject({
      layers: {
        airbox: {
          visible: true,
        },
      },
      overrides: [
        {
          display: {
            visible: true,
          },
          quantity: {
            active_quantity_id: "H_demag",
          },
          scope: "airbox",
          scope_id: "airbox",
          visible: true,
        },
      ],
    });
    expect(patch.overrides).toHaveLength(1);
  });

  it("derives effective pass visibility from the target master visibility", () => {
    const configured = resolveAirboxVisualizationSettingsFromState({
      layers: {
        airbox: {
          opacity: 0.31,
          points: { opacity: 1, visible: true },
          surface: { opacity: 1, visible: true },
          vectors: { density: 64, domain: "airbox_only", visible: true },
          visible: false,
          wireframe: { opacity: 1, visible: true },
        },
      },
    });

    expect(configured).toMatchObject({
      pointsVisible: true,
      shaderVisible: false,
      vectorsVisible: true,
      visible: false,
      wireframeVisible: true,
    });
    expect(resolveEffectiveVisualizationSettings(configured)).toMatchObject({
      boundsVisible: false,
      pointsVisible: false,
      shaderVisible: false,
      vectorsVisible: false,
      visible: false,
      wireframeVisible: false,
    });
  });

  it("builds backend airbox layer patches from target display patches", () => {
    expect(
      airboxVisualizationStatePatchFromTargetPatch({
        boundsVisible: true,
        surfaceOpacityPercent: 25,
        shaderVisible: true,
        vectorBudget: 64,
        vectorsVisible: true,
        visible: false,
        wireframeVisible: false,
      }),
    ).toMatchObject({
      layers: {
        airbox: {
          bounds: { visible: true },
          vectors: { density: 64, domain: "airbox_only", visible: true },
          visible: false,
          wireframe: { visible: false },
        },
      },
    });
  });

  it("combines backend airbox layer patches with per-airbox style overrides", () => {
    expect(
      airboxVisualizationStatePatchFromTargetPatch(
        {
          vectorBudget: 64,
          vectorLengthScale: 2.25,
          vectorThickness: 1.5,
          vectorsVisible: true,
        },
        [],
      ),
    ).toEqual({
      layers: {
        airbox: {
          vectors: { density: 64, domain: "airbox_only", visible: true },
        },
      },
      overrides: [
        {
          display: {
            vectors: { visible: true },
          },
          scope: "airbox",
          scope_id: "airbox",
          style: {
            vector_budget: 64,
            vector_length_scale: 2.25,
            vector_thickness: 1.5,
          },
        },
      ],
    });
  });

  it("changes only the airbox master gate when visibility is turned on", () => {
    const patch = airboxVisualizationStatePatchFromTargetPatch({ visible: true });

    expect(patch.layers?.airbox).toEqual({ visible: true });
    expect(JSON.stringify(patch)).not.toContain('"surface"');
  });

  it("turns off Airbox geometry without changing its master visibility or vectors", () => {
    const patch = airboxVisualizationStatePatchFromTargetPatch(
      renderModePatch("off"),
    );

    expect(patch.layers?.airbox).toMatchObject({
      wireframe: { visible: false },
    });
    expect(patch.layers?.airbox).not.toHaveProperty("visible");
    expect(patch.layers?.airbox).not.toHaveProperty("vectors");
  });

  it("drops a shader request when an Airbox visibility patch includes it", () => {
    expect(
      airboxVisualizationStatePatchFromTargetPatch({
        shaderVisible: true,
        visible: true,
      }),
    ).toMatchObject({
      layers: {
        airbox: {
          visible: true,
        },
      },
    });
  });

  it("keeps only renderer-local airbox fields out of backend state patches", () => {
    expect(
      airboxVisualizationStatePatchFromTargetPatch({
        geometryScope: "full",
      }),
    ).toMatchObject({
      overrides: [
        {
          scope: "airbox",
          scope_id: "airbox",
          display: { geometry_scope: "full" },
        },
      ],
    });
    expect(
      airboxLocalVisualizationPatchFromTargetPatch({
        boundsVisible: true,
        geometryScope: "full",
        vectorBudget: 64,
        vectorLengthScale: 2,
        visible: false,
        wireframeVisible: false,
      }),
    ).toEqual({});
  });

  it("owns renderer-only controls in viewport preferences without serializing them as target overrides", () => {
    const controller = new ObjectVisualizationController();
    const target = { id: "object:free-layer", kind: "object" as const };

    controller.patchViewportPreferences(target, {
      primitiveVisible: true,
      vectorCenteringEnabled: false,
      vectorSurfaceOffsetEnabled: true,
      vectorSurfaceOffsetScale: 0.3,
    });

    expect(controller.getSnapshot()).toMatchObject({
      overrides: {},
      viewportPreferences: {
        "object:free-layer": {
          primitiveVisible: true,
          vectorCenteringEnabled: false,
          vectorSurfaceOffsetEnabled: true,
          vectorSurfaceOffsetScale: 0.3,
        },
      },
    });
    expect(
      resolveTargetVisualization({
        snapshot: controller.getSnapshot(),
        target,
      }).settings,
    ).toMatchObject({
      primitiveVisible: true,
      vectorCenteringEnabled: false,
      vectorSurfaceOffsetEnabled: true,
      vectorSurfaceOffsetScale: 0.3,
    });
  });

  it("does not carry viewport preferences across controller reloads or clients while server settings remain shared", () => {
    const target = { id: "object:free-layer", kind: "object" as const };
    const firstViewport = new ObjectVisualizationController();
    const secondViewport = new ObjectVisualizationController();
    const serverState = {
      revision: 7,
      overrides: [
        {
          scope: "object",
          scope_id: "object:free-layer",
          display: { visible: false },
        },
      ],
    } as never;

    firstViewport.patchViewportPreferences(target, {
      primitiveVisible: true,
      vectorCenteringEnabled: false,
    });

    expect(
      resolveTargetVisualization({
        snapshot: firstViewport.getSnapshot(),
        target,
        visualizationState: serverState,
      }).settings,
    ).toMatchObject({ primitiveVisible: true, vectorCenteringEnabled: false, visible: false });
    expect(
      resolveTargetVisualization({
        snapshot: secondViewport.getSnapshot(),
        target,
        visualizationState: serverState,
      }).settings,
    ).toMatchObject({ primitiveVisible: false, vectorCenteringEnabled: true, visible: false });
  });

  it("replays session-scoped FDM settings while keeping viewport preferences local", () => {
    const target = FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET;
    const firstViewport = new ObjectVisualizationController();
    const secondViewport = new ObjectVisualizationController();
    const serverState = {
      revision: 9,
      overrides: [
        {
          scope: "fdm_domain",
          scope_id: "fdm-universe-outside-support",
          display: { wireframe: { visible: true } },
          style: { vector_budget: 256, wireframe_color: "#123456" },
          quantity: { active_quantity_id: "H_eff" },
          visible: false,
        },
      ],
    } as never;

    firstViewport.patchViewportPreferences(target, {
      vectorCenteringEnabled: false,
    });

    expect(
      resolveTargetVisualization({
        snapshot: firstViewport.getSnapshot(),
        target,
        visualizationState: serverState,
      }).settings,
    ).toMatchObject({
      activeQuantityId: "H_eff",
      vectorBudget: 256,
      vectorCenteringEnabled: false,
      visible: false,
      wireframeColor: "#123456",
      wireframeVisible: true,
    });
    expect(
      resolveTargetVisualization({
        snapshot: secondViewport.getSnapshot(),
        target,
        visualizationState: serverState,
      }).settings,
    ).toMatchObject({
      activeQuantityId: "H_eff",
      vectorBudget: 256,
      vectorCenteringEnabled: true,
      visible: false,
      wireframeColor: "#123456",
      wireframeVisible: true,
    });
  });

  it("builds backend global visualization state patches from default target patches", () => {
    expect(
      visualizationStatePatchFromDefaultTargetPatch({
        boundsVisible: true,
        surfaceOpacityPercent: 42,
        pointsVisible: true,
        shaderMonoColor: "#00ffaa",
        surfaceColorSource: "solid",
        vectorsVisible: true,
        wireframeOpacityPercent: 65,
        wireframeVisible: false,
      }),
    ).toEqual({
      layers: {
        bounds: { visible: true },
        points: { visible: true },
        surface: { opacity: 0.42 },
        vectors: { visible: true },
        wireframe: { opacity: 0.65, visible: false },
      },
      vector_glyphs: true,
      vector_style: {
        color_mode: "monochrome",
        mono_color: "#00ffaa",
      },
    });
  });
});

describe("authored object quantity context", () => {
  type ContextObject = NonNullable<import("../api/apiTypes").SceneResource["objects"]>[number];
  type Catalog = import("../api/apiTypes").QuantityCatalogResource;
  const target = { kind: "object" as const, id: "object:source" };
  const emptyObject: ContextObject = { id: "source", role: "antenna" };

  function catalog(id = "m", domain = "magnetic_only"): Catalog {
    return {
      schema_version: "1.0",
      quantities: [{
        id, label: id, description: "", domain, shape: "vector_field", unit: "1",
        n_comp: 3, location: "node", normalization_hint: "none",
        interactive_preview: true, supports_preview_2d: true, supports_preview_3d: true,
        supports_history: false, supports_export: true, capability_state: "supported",
        solver_capability: "supported", requestable: true, renderable: true,
        materializable: true, materialization_state: "complete", publication_state: "interactive",
        resolved_capability: {
          quantity_id: id, provider: "available", request: "field_vector",
          materialization: "materialized", render: "renderable", publication: "interactive",
          scope: "object", lane: "test", precision: "double", carriers: [],
        },
      }],
    };
  }

  function resolve(object: ContextObject | null, quantities: Catalog | null, quantityId = "m") {
    const controller = new ObjectVisualizationController();
    controller.patchTarget(target, { activeQuantityId: quantityId, vectorsVisible: true });
    return resolveTargetVisualization({
      snapshot: controller.getSnapshot(), target,
      objectContext: { object, quantityCatalog: quantities },
    });
  }

  it("preserves only conductor transport fields, including full-grid charge and spin quantities", () => {
    const ids = ["V_electric", "J_charge", "spin_potential", "spin_current_tensor"];
    const quantities = {
      ...catalog(),
      quantities: [catalog().quantities[0], ...[...ids, "torque_stt", "H_eff"].map((id) =>
        catalog(id, "full_domain").quantities[0]
      )],
    };
    const conductor = { id: "beta_w", role: "conductor" };
    expect(resolveObjectVisualizationQuantityCatalog(quantities, conductor)?.quantities.map((entry) => entry.id)).toEqual(ids);
    expect(resolveObjectVisualizationQuantityCatalog(quantities, { ...conductor, role: "electrode" })?.quantities.map((entry) => entry.id)).toEqual(ids);
    expect(resolve(conductor, quantities, "V_electric").settings.activeQuantityId).toBe("V_electric");
    expect(resolve(conductor, quantities, "torque_stt").settings.activeQuantityId).toBe("");
  });

  it("never substitutes a magnetic default for unknown objects or catalogs", () => {
    expect(resolve(null, catalog()).settings.activeQuantityId).toBe("");
    expect(resolve(emptyObject, null).settings.activeQuantityId).toBe("");
  });

  it("uses authored physics rather than the presentation role", () => {
    expect(resolve(emptyObject, catalog()).settings.activeQuantityId).toBe("");
    expect(resolve({ ...emptyObject, role: "magnet" }, catalog()).settings.activeQuantityId).toBe("");
    expect(resolve({ ...emptyObject, magnetization_ref: "texture" }, catalog()).settings.activeQuantityId).toBe("m");
  });

  it("does not hide magnetic authoring supplied by regions or parameter assignments", () => {
    const region: NonNullable<ContextObject["regions"]>[number] = {
      region_id: "core", owner_object: "source", name: "core",
      shape: { kind: "sphere", center: [0, 0, 0], radius: 1 },
      material_overrides: [{
        parameter: "ms",
        value: { kind: "constant", value: 8e5 },
      }],
    };
    expect(resolve({ ...emptyObject, regions: [region] }, catalog()).settings.activeQuantityId).toBe("m");
    expect(resolve({
      ...emptyObject,
      material_parameter_fields: [{
        assignment_id: "ms", owner_object: "source", parameter: "ms",
        value: { kind: "constant", value: 8e5 },
      }],
    }, catalog()).settings.activeQuantityId).toBe("m");
  });

  it("requires canonical provider capability even with explicitly assigned magnetization", () => {
    const unavailable = catalog();
    unavailable.quantities[0].resolved_capability!.provider = "unavailable";
    expect(resolve({ ...emptyObject, magnetization_ref: "texture" }, unavailable).settings.activeQuantityId).toBe("");
  });

  it("retains supported nonmagnetic fields without a role or field-ID allowlist", () => {
    expect(resolve(emptyObject, catalog("test_source_field", "full_domain"), "test_source_field")
      .settings.activeQuantityId).toBe("test_source_field");
    const historical = catalog("H_ant", "full_domain");
    historical.quantities[0].resolved_capability!.lane = "artifact_inspection_read_only";
    historical.quantities[0].materializable = false;
    expect(resolve(emptyObject, historical, "H_ant").settings.activeQuantityId).toBe("H_ant");
  });

  it("keeps geometry passes while refusing unselected field-dependent passes", () => {
    const result = resolve(emptyObject, catalog());
    expect(result.settings.vectorsVisible).toBe(true);
    expect(result.effectiveSettings).toMatchObject({
      activeQuantityId: "", shaderVisible: false, vectorsVisible: false,
    });
    expect(resolveEffectiveVisualizationSettings({
      ...result.settings, surfaceColorSource: "solid", shaderVisible: true,
      wireframeVisible: true, pointsVisible: true,
    })).toMatchObject({ shaderVisible: true, wireframeVisible: true, pointsVisible: true, vectorsVisible: false });
  });

  it("restricts role === 'solid' objects to mechanical quantities and defaults to u with magnitude colorSource", () => {
    const mixedCatalog: Catalog = {
      schema_version: "2.0",
      quantities: [
        catalog("m", "magnetic_only").quantities[0]!,
        catalog("H_mel", "magnetic_only").quantities[0]!,
        catalog("u", "mechanical_domain").quantities[0]!,
        catalog("sigma", "mechanical_domain").quantities[0]!,
        catalog("eps", "mechanical_domain").quantities[0]!,
        catalog("u_dot", "mechanical_domain").quantities[0]!,
        catalog("eden_el", "mechanical_domain").quantities[0]!,
      ],
    };
    const solid: ContextObject = { id: "ggg_sub", role: "solid", material_ref: "mat:ggg" };
    const filtered = resolveObjectVisualizationQuantityCatalog(mixedCatalog, solid);
    expect(filtered?.quantities.map((q) => q.id)).toEqual([
      "u",
      "sigma",
      "eps",
      "u_dot",
      "eden_el",
    ]);

    const controller = new ObjectVisualizationController();
    const solidTarget = { kind: "object" as const, id: "object:ggg_sub" };
    const resolved = resolveTargetVisualization({
      snapshot: controller.getSnapshot(),
      target: solidTarget,
      objectContext: {
        object: solid,
        quantityCatalog: mixedCatalog,
        materialClass: "elastic_solid",
      },
    });
    expect(resolved.settings.activeQuantityId).toBe("u");
    expect(resolved.settings.surfaceColorSource).toBe("magnitude");
    expect(resolved.settings.shaderColorMode).toBe("magnitude");

    // Magnetoelastic magnet retains Magnetic + Magnetoelastic + Mechanical quantities
    const magnet: ContextObject = {
      id: "yig_film",
      role: "magnet",
      magnetization_ref: "mag:init",
    };
    const melCatalog = resolveObjectVisualizationQuantityCatalog(mixedCatalog, magnet, {
      materialClass: "magnetoelastic",
      hasElasticityModule: true,
      hasMagnetoelasticModule: true,
    });
    expect(melCatalog?.quantities.map((q) => q.id)).toEqual([
      "m",
      "H_mel",
      "u",
      "sigma",
      "eps",
      "u_dot",
      "eden_el",
    ]);

    // Pure ferromagnet without elasticity hides unavailable mechanical/magnetoelastic quantities
    const unavailableMixed: Catalog = {
      schema_version: "2.0",
      quantities: mixedCatalog.quantities.map((entry) =>
        entry.id === "m"
          ? entry
          : {
              ...entry,
              resolved_capability: { ...entry.resolved_capability!, provider: "unavailable" },
            },
      ),
    };
    const ferroCatalog = resolveObjectVisualizationQuantityCatalog(unavailableMixed, magnet, {
      materialClass: "ferromagnet",
      hasElasticityModule: false,
      hasMagnetoelasticModule: false,
    });
    expect(ferroCatalog?.quantities.map((q) => q.id)).toEqual(["m"]);
  });
});

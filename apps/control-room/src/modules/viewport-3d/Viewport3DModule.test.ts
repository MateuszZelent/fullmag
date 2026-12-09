import { readFileSync } from "node:fs";

import { describe, expect, it, vi } from "vitest";

import { resolveViewport3DColorbarRangeStates } from "./Viewport3DModule";
import { buildViewport3DCameraRegistryPatch, buildViewport3DColorbarTargetPlans, formatHysteresisReplayGlyphVector, formatHysteresisReplayLabel, notifyMeshTopologyRendered, resolveViewport3DColorbarLegendsFromPlans, resolveViewport3DColorbarPlansForRender, resolveViewport3DRequestedColorbarGroupKeys, resolveRetainedViewport3DColorbarPlansForStore, resolveRetainedViewport3DScalarColorbarLegends, resolveViewport3DColorbarLegend, resolveViewport3DVisualizationFrameAck, resolveViewport3DVisualizationAckRegistration, resolveViewport3DMeshQualityLegend, resolveViewport3DVectorSegmentLengthRange, createViewport3DPointerHoldLifecycle, resolveViewport3DVisualizationAckDataIdentity, resolveViewport3DScalarColorbarLegend, resolveViewport3DScalarColorbarLegends, shouldClearRetainedViewport3DScalarColorbarLegends, shouldRetainViewport3DScalarColorbarLegends } from "./Viewport3DModule.model";
import { createViewport3DRenderAdoptionRegistry } from "./model/viewport3DRenderAdoptionRegistry";
import { planViewport3DColorbars } from "./model/viewport3DColorbarPlan";
import type { VisualizationTargetSettings } from "@/kernel/visualization/ObjectVisualizationController";
import { ObjectVisualizationController } from "@/kernel/visualization/ObjectVisualizationController";
import type { ScalarColorBuffer } from "./viewport3dFieldMapping";
import {
  targetForFdmDomain,
  targetForFdmUniverseOutsideSupport,
} from "./model/viewport3DTargets";

function scalarColorBuffer(
  mode: string,
  range: { max: number; min: number },
  colorPalette = "viridis",
  quantityId = "m",
): ScalarColorBuffer {
  return {
    colors: new Float32Array([0, 0, 0]),
    colorMode: mode,
    colorPalette,
    quantityId,
    range,
  };
}

describe("viewport export phase snapshot", () => {
  it("copies displayed phases before the lazy export extractor is loaded", () => {
    const source = readFileSync(new URL("./Viewport3DModule.tsx", import.meta.url), "utf8");
    const callbackStart = source.indexOf("getExportSource={async () => {");
    const extractorLoad = source.indexOf('await import("./export/extractViewport3DExportSource")', callbackStart);
    const synchronousCapture = source.slice(callbackStart, extractorLoad);
    expect(synchronousCapture).toContain("getDisplayedPhaseRadForOverlay(overlay)");
    expect(synchronousCapture).toContain("([layerId, { value }])");
    expect(synchronousCapture).toContain("[layerId, value]");
    const extraction = source.slice(extractorLoad, source.indexOf("clientReady={clientReady}", extractorLoad));
    expect(extraction).toContain("analysisOverlay,");
    expect(extraction).toContain("modeCompositionPhaseByLayerId,");
  });
});

describe("viewport vector segment diagnostics", () => {
  it("reports the physical length range of packed vector segments", () => {
    expect(
      resolveViewport3DVectorSegmentLengthRange(
        new Float32Array([0, 0, 0, 3, 4, 0, 1, 1, 1, 1, 1, 1, 3, 0.5]),
      ),
    ).toEqual({ max: 5, min: 2 });
  });
});

describe("FEM visualization ACK data identity", () => {
  it("keeps a data classification stable when the same revision effect reruns", () => {
    const initial = resolveViewport3DVisualizationAckRegistration({
      existing: null,
      previousResourceFrameKey: "field:m:61",
      resourceFrameKey: "field:frozen_spins:63",
      resourceKey: "field:frozen_spins:63",
    });
    expect(initial).toEqual({
      changeKind: "data",
      resourceKey: "field:frozen_spins:63",
    });

    expect(resolveViewport3DVisualizationAckRegistration({
      existing: initial,
      previousResourceFrameKey: "field:frozen_spins:63",
      resourceFrameKey: "field:frozen_spins:63",
      resourceKey: "field:frozen_spins:part:63",
    })).toBe(initial);
  });

  it("classifies an early frame as data only when an exact adopted buffer exists", () => {
    const identity = {
      fieldBufferId: "fem:frozen_spins:63",
      fieldRevision: "63",
      resourceKey: "field:frozen_spins:63",
      sessionEpoch: "session-fem@1000",
      sessionId: "session-fem",
      visualizationRevision: 12,
    };

    expect(resolveViewport3DVisualizationFrameAck({
      committedDataIdentity: identity,
      registeredChangeKind: null,
    })).toEqual({ changeKind: "data", dataIdentity: identity });
    expect(resolveViewport3DVisualizationFrameAck({
      committedDataIdentity: null,
      registeredChangeKind: null,
    })).toEqual({ changeKind: "style", dataIdentity: null });
  });

  it("uses the scalar buffer actually adopted by the FEM surface renderer", () => {
    const registry = createViewport3DRenderAdoptionRegistry();
    const sessionIdentity = {
      sessionEpoch: "session-fem@1000",
      sessionId: "session-fem",
    };
    registry.setSessionIdentity(sessionIdentity);
    registry.retainDemand("object:frozen");
    registry.recordSurfaceAdoption({
      byteLength: 496,
      carrierId: "part:frozen",
      fieldBufferId: "fem:frozen_spins:63",
      resourceKey: "field:frozen_spins:63",
      scalarBufferKey: "scalar:frozen_spins:63",
      sessionIdentity,
      targetId: "object:frozen",
    });

    const identity = resolveViewport3DVisualizationAckDataIdentity({
      adoptionRegistry: registry,
      sessionIdentity: sessionIdentity as never,
      source: {
        fieldModel: {
          targetPasses: new Map([
            ["part:frozen", {
              fieldBuffer: {
                bufferId: "fem:frozen_spins:63",
                fieldRevision: "63",
              },
            }],
          ]),
        },
        fullFieldBufferIdentity: {
          bufferId: "fem:frozen_spins:full:63",
          fieldRevision: "63",
          resourceKey: "field:frozen_spins:full:63",
          sessionEpoch: "session-fem@1000",
          sessionId: "session-fem",
        },
      } as never,
      visualizationRevision: 12,
    });

    expect(identity).toEqual({
      fieldBufferId: "fem:frozen_spins:63",
      fieldRevision: "63",
      resourceKey: "field:frozen_spins:63",
      sessionEpoch: "session-fem@1000",
      sessionId: "session-fem",
      visualizationRevision: 12,
    });
  });

  it("resolves the buffer active at frame commit instead of retaining a pre-switch buffer", () => {
    const source = readFileSync(
      "src/modules/viewport-3d/Viewport3DModule.tsx",
      "utf8",
    );
    const callbackStart = source.indexOf(
      "const handleVisualizationFrameCommit = useEffectEvent",
    );
    const callback = source.slice(
      callbackStart,
      source.indexOf(
        "useEffect(() => {\n    const consumeFrameCommits",
        callbackStart,
      ),
    );

    expect(callback).toContain(
      "committedDataIdentity: resolveViewport3DVisualizationAckDataIdentity({",
    );
    expect(callback).not.toContain("ackKind.dataIdentity");
  });

  it("forwards the request scope epoch with viewport acknowledgements", () => {
    const source = readFileSync(
      "src/modules/viewport-3d/Viewport3DModule.tsx",
      "utf8",
    );
    const callbackStart = source.indexOf(
      "const handleVisualizationFrameCommit = useEffectEvent",
    );
    const callback = source.slice(
      callbackStart,
      source.indexOf(
        "useEffect(() => {\n    const consumeFrameCommits",
        callbackStart,
      ),
    );

    expect(callback).toContain(
      "requestScopeEpoch: sessionIdentity?.requestScopeEpoch ?? null",
    );
  });
});

function scalarColorbarPart(
  id: string,
  patch: {
    activeQuantityId?: string;
    label?: string;
    palette?: string;
    paletteInherited?: boolean;
    projectionMode?: "raw_nodal" | "surface_faces" | "thickness_average_z";
    source?: "component_x" | "component_y" | "component_z" | "magnitude";
    visible?: boolean;
  } = {},
) {
  return {
    id,
    label: patch.label ?? id,
    settings: {
      activeQuantityId: patch.activeQuantityId ?? "m",
      scalarColorPalette: patch.paletteInherited
        ? undefined
        : (patch.palette ?? "viridis"),
      shaderVisible: true,
      surfaceColorSource: patch.source ?? "component_x",
      surfaceProjectionMode: patch.projectionMode ?? "raw_nodal",
      viewportColorbarVisible: patch.visible ?? false,
      visible: true,
    },
  };
}

function visualizationSettings(
  patch: Partial<VisualizationTargetSettings> = {},
): VisualizationTargetSettings {
  return {
    activeQuantityId: patch.activeQuantityId ?? "m",
    airboxSyntheticVectorsEnabled: patch.airboxSyntheticVectorsEnabled ?? false,
    boundsOpacityPercent: patch.boundsOpacityPercent ?? 100,
    boundsVisible: patch.boundsVisible ?? true,
    geometryScope: patch.geometryScope ?? "full",
    surfaceOpacityPercent: patch.surfaceOpacityPercent ?? 100,
    pointColor: patch.pointColor ?? "#ffffff",
    pointOpacityPercent: patch.pointOpacityPercent ?? 100,
    pointsVisible: patch.pointsVisible ?? false,
    primitiveVisible: patch.primitiveVisible,
    renderMode: patch.renderMode ?? "surface",
    scalarColorPalette: patch.scalarColorPalette ?? "viridis",
    shaderColorMode: patch.shaderColorMode ?? "orientation",
    shaderMonoColor: patch.shaderMonoColor ?? "#ffffff",
    shaderVisible: patch.shaderVisible ?? true,
    surfaceColorSource: patch.surfaceColorSource ?? "component_x",
    surfaceProjectionMode: patch.surfaceProjectionMode ?? "raw_nodal",
    vectorAlphaPercent: patch.vectorAlphaPercent ?? 100,
    vectorBudget: patch.vectorBudget ?? 0,
    vectorCenteringEnabled: patch.vectorCenteringEnabled ?? true,
    vectorColorMode: patch.vectorColorMode ?? "magnitude",
    vectorLengthScale: patch.vectorLengthScale ?? 1,
    vectorMonoColor: patch.vectorMonoColor ?? "#ffffff",
    vectorSurfaceOffsetEnabled: patch.vectorSurfaceOffsetEnabled ?? false,
    vectorSurfaceOffsetScale: patch.vectorSurfaceOffsetScale ?? 0,
    vectorThickness: patch.vectorThickness ?? 1,
    vectorsVisible: patch.vectorsVisible ?? false,
    viewportColorbarVisible: patch.viewportColorbarVisible ?? true,
    visible: patch.visible ?? true,
    wireframeColor: patch.wireframeColor ?? "#ffffff",
    wireframeOpacityPercent: patch.wireframeOpacityPercent ?? 100,
    wireframeVisible: patch.wireframeVisible ?? false,
  };
}

describe("resolveViewport3DMeshQualityLegend", () => {
  it("keeps the render revision in the commit id and uses the supplied wall clock", async () => {
    const moduleExports = (await import("./Viewport3DModule.model")) as unknown as {
      buildViewport3DVisualizationDebugFrameCommit?: (input: {
        airboxVectorsVisible?: boolean;
        airboxWireframeVisible?: boolean;
        contextLost: boolean | null;
        drawingBuffer: readonly [number, number] | null;
        nowMs: () => number;
        revision: number;
        slotId: string;
      }) => {
        commitId: string;
        committedAtMs: number;
        contextLost: boolean | null;
        drawingBuffer: readonly [number, number] | null;
      };
    };
    const result = moduleExports.buildViewport3DVisualizationDebugFrameCommit?.({
      contextLost: false,
      drawingBuffer: [1280, 720],
      nowMs: () => 1_720_000_000_123,
      revision: 42,
      slotId: "viewport-main",
    });

    expect(result).toEqual({
      commitId: "viewport-main:42",
      committedAtMs: 1_720_000_000_123,
      contextLost: false,
      drawingBuffer: [1280, 720],
    });
    expect(result?.committedAtMs).not.toBe(42);
  });

  it("binds Airbox display flags to the committed WebGL frame", async () => {
    const moduleExports = (await import("./Viewport3DModule.model")) as unknown as {
      buildViewport3DVisualizationDebugFrameCommit?: (input: {
        airboxVectorsVisible?: boolean;
        airboxWireframeVisible?: boolean;
        contextLost: boolean | null;
        drawingBuffer: readonly [number, number] | null;
        nowMs: () => number;
        revision: number;
        slotId: string;
      }) => {
        airboxVectorsVisible?: boolean;
        airboxWireframeVisible?: boolean;
        commitId: string;
      };
    };
    const result = moduleExports.buildViewport3DVisualizationDebugFrameCommit?.({
      airboxVectorsVisible: true,
      airboxWireframeVisible: false,
      contextLost: false,
      drawingBuffer: [1280, 720],
      nowMs: () => 1_720_000_000_123,
      revision: 43,
      slotId: "viewport-main",
    });

    expect(result).toMatchObject({
      airboxVectorsVisible: true,
      airboxWireframeVisible: false,
      commitId: "viewport-main:43",
    });
  });

  it("uses the frame-bound Airbox state instead of reading DOM datasets", () => {
    const source = readFileSync(
      "src/modules/viewport-3d/Viewport3DModule.tsx",
      "utf8",
    );
    const callbackStart = source.indexOf(
      "const handleVisualizationFrameCommit = useEffectEvent",
    );
    const callback = source.slice(
      callbackStart,
      source.indexOf("const handleCanvasCreated", callbackStart),
    );

    expect(callback).toContain("frameState: Viewport3DAirboxFrameState;");
    expect(callback).toContain("revision: number;");
    expect(callback).toContain("frameState: airboxFrameState,");
    expect(callback).toContain("...airboxFrameState");
    expect(callback).not.toContain("dataset");
    expect(callback).not.toContain("closest<HTMLElement>");
  });

  it("replays FDM render adoption through the carrier id used by each target layer", () => {
    const source = readFileSync(
      "src/modules/viewport-3d/Viewport3DModule.tsx",
      "utf8",
    );
    const mappingStart = source.indexOf(
      "const visualizationDebugCarrierTargets = useMemo",
    );
    const mappingSource = source.slice(
      mappingStart,
      source.indexOf("useViewport3DVisualizationDebugPublisher", mappingStart),
    );

    expect(mappingSource).toContain("appendTarget(target.id, target.id)");
    expect(mappingSource).not.toContain('appendTarget("fdm-domain", target.id)');
  });

  it("passes session provenance explicitly to the WebGL scene after frame prop destructuring", () => {
    const source = readFileSync(
      "src/modules/viewport-3d/Viewport3DModule.tsx",
      "utf8",
    );
    const sceneStart = source.indexOf("<Viewport3DScene", source.indexOf("const Viewport3DFrame"));
    const sceneSource = source.slice(sceneStart, source.indexOf("/>", sceneStart));

    expect(sceneSource).toContain("sessionIdentity={sessionIdentity}");
  });

  it("preserves mesh-part boundary face identity in viewport selection refs", () => {
    const source = readFileSync(
      "src/modules/viewport-3d/Viewport3DModule.tsx",
      "utf8",
    );

    expect(source).toContain("viewportSelectionForMeshPart(address");
    expect(source).toContain("carrierPartId: partSelection.carrierPartId");
    expect(source).toContain("boundaryFaceIndex: partSelection.boundaryFaceIndex");
    expect(source).toContain("globalCellOrdinal: partSelection.globalCellOrdinal");
    expect(source).toContain("elementFamily: partSelection.elementFamily");
  });

  it("describes the active mesh quality metric and range", () => {
    expect(
      resolveViewport3DMeshQualityLegend(true, "sicn", {
        max: 0.92,
        min: 0.17,
      }),
    ).toBe("Mesh quality SICN 0.17 to 0.92");
  });

  it("stays hidden when the overlay is inactive or the range is missing", () => {
    expect(resolveViewport3DMeshQualityLegend(false, "gamma", { max: 1, min: 0 }))
      .toBeNull();
    expect(resolveViewport3DMeshQualityLegend(true, "gamma", null)).toBeNull();
  });
});

describe("createViewport3DPointerHoldLifecycle", () => {
  function createPointerEventTarget() {
    const listeners = new Map<string, EventListener>();
    return {
      addEventListener: vi.fn(
        (type: string, listener: EventListener) => listeners.set(type, listener),
      ),
      dispatch(type: "pointercancel" | "pointerup", pointerId: number) {
        listeners.get(type)?.({ pointerId } as PointerEvent);
      },
      removeEventListener: vi.fn(
        (type: string, listener: EventListener) => {
          if (listeners.get(type) === listener) listeners.delete(type);
        },
      ),
    };
  }

  it("removes both terminal listeners when pointerup ends the hold", () => {
    const target = createPointerEventTarget();
    const onBegin = vi.fn();
    const onEnd = vi.fn();
    const hold = createViewport3DPointerHoldLifecycle({
      onBegin,
      onEnd,
      target,
    });

    hold.begin(1);
    target.dispatch("pointerup", 1);
    hold.dispose();

    expect(onBegin).toHaveBeenCalledOnce();
    expect(onEnd).toHaveBeenCalledOnce();
    expect(target.removeEventListener).toHaveBeenCalledTimes(2);
    expect(target.removeEventListener).toHaveBeenCalledWith(
      "pointerup",
      expect.any(Function),
      true,
    );
    expect(target.removeEventListener).toHaveBeenCalledWith(
      "pointercancel",
      expect.any(Function),
      true,
    );
  });

  it("removes both terminal listeners when pointercancel ends the hold", () => {
    const target = createPointerEventTarget();
    const onEnd = vi.fn();
    const hold = createViewport3DPointerHoldLifecycle({
      onBegin: vi.fn(),
      onEnd,
      target,
    });

    hold.begin(1);
    target.dispatch("pointercancel", 1);
    hold.dispose();

    expect(onEnd).toHaveBeenCalledOnce();
    expect(target.removeEventListener).toHaveBeenCalledTimes(2);
  });

  it("removes both terminal listeners and ends an active hold on unmount", () => {
    const target = createPointerEventTarget();
    const onEnd = vi.fn();
    const hold = createViewport3DPointerHoldLifecycle({
      onBegin: vi.fn(),
      onEnd,
      target,
    });

    hold.begin(1);
    hold.begin(1);
    hold.dispose();

    expect(onEnd).toHaveBeenCalledOnce();
    expect(target.addEventListener).toHaveBeenCalledTimes(2);
    expect(target.removeEventListener).toHaveBeenCalledTimes(2);
  });

  it("keeps the hold until the last active pointer ends", () => {
    const target = createPointerEventTarget();
    const onBegin = vi.fn();
    const onEnd = vi.fn();
    const hold = createViewport3DPointerHoldLifecycle({
      onBegin,
      onEnd,
      target,
    });

    hold.begin(11);
    hold.begin(22);
    target.dispatch("pointerup", 11);

    expect(onBegin).toHaveBeenCalledOnce();
    expect(onEnd).not.toHaveBeenCalled();
    expect(target.removeEventListener).not.toHaveBeenCalled();

    target.dispatch("pointercancel", 22);

    expect(onEnd).toHaveBeenCalledOnce();
    expect(target.removeEventListener).toHaveBeenCalledTimes(2);
  });
});

describe("viewport camera registry handoff", () => {
  it("keeps orbit commits in the dirty camera registry", () => {
    expect(
      buildViewport3DCameraRegistryPatch({
        position: [3, 2, 1],
        target: [0.5, 0.25, 0],
        up: [0, 0, 1],
        orthographicScale: 2.5,
        projection: "orthographic",
      }),
    ).toEqual({
      orthographic_scale: 2.5,
      position: [3, 2, 1],
      projection: "orthographic",
      target: [0.5, 0.25, 0],
      up: [0, 0, 1],
    });
  });
});

describe("resolveViewport3DColorbarLegend", () => {
  it("keeps nested Airbox HUD legend text to one bounded line", () => {
    const source = readFileSync(
      "src/design/styles/viewport-3d.css",
      "utf8",
    );

    expect(source).toContain(".fm-viewport-3d__hud > fieldset");
    expect(source).toContain("--fm-viewport-3d-orientation-reserve");
    expect(source).toContain("max-inline-size: 100%");
    expect(source).toContain(".fm-viewport-3d__airbox-legend");
    expect(source).toContain("flex: 1 1 0");
    expect(source).toContain("white-space: nowrap");
  });

  it("hides only the Airbox target when its HUD toggle is disabled", () => {
    const controller = new ObjectVisualizationController();
    const magneticDomain = targetForFdmDomain("FDM domain");

    expect(magneticDomain).not.toBeNull();
    controller.patchTarget(magneticDomain!, {
      visible: true,
      wireframeVisible: true,
    });
    const magneticSettingsBefore = controller.getSettings(magneticDomain!);

    controller.patchTarget(targetForFdmUniverseOutsideSupport(), {
      visible: false,
    });

    expect(controller.getSettings(targetForFdmUniverseOutsideSupport()).visible).toBe(false);
    expect(controller.getSettings(magneticDomain!)).toEqual(magneticSettingsBefore);
  });

  it("renders the viewport legend as an Inspector-style scientific range card", () => {
    const source = readFileSync(
      "src/modules/viewport-3d/Viewport3DModule.tsx",
      "utf8",
    );

    expect(source).toContain("fm-viewport-3d__colorbar-context");
    expect(source).toContain("fm-viewport-3d__colorbar-range-label");
    expect(source).toContain("Component X");
  });

  it("describes numeric component coloring with quantity, component, unit, and range", () => {
    expect(
      resolveViewport3DColorbarLegend({
        colorMode: "x",
        quantityId: "m",
        range: { max: 0.75, min: -0.25 },
        unit: "1",
      }),
    ).toMatchObject({
      label: "m x [1]",
      maxLabel: "0.75",
      minLabel: "-0.25",
      paletteGradient:
        "linear-gradient(90deg in srgb, rgb(68, 1, 84), rgb(49, 104, 142), rgb(53, 183, 121), rgb(253, 231, 37))",
    });
  });

  it("describes material scalar coloring without a vector component suffix", () => {
    expect(
      resolveViewport3DColorbarLegend({
        colorMode: "magnitude",
        colorPalette: "inferno",
        quantityId: "mat_ms",
        range: { max: 800e3, min: 400e3 },
        unit: "A/m",
      }),
    ).toMatchObject({
      label: "mat_ms [A/m]",
      paletteGradient:
        "linear-gradient(90deg in srgb, rgb(0, 0, 4), rgb(66, 10, 104), rgb(147, 43, 93), rgb(221, 81, 58), rgb(252, 255, 164))",
      maxLabel: "800000 A/m",
      minLabel: "400000 A/m",
    });
  });

  it("keeps physical units on field component colorbar limits", () => {
    expect(
      resolveViewport3DColorbarLegend({
        colorMode: "x",
        quantityId: "H_demag",
        range: { max: 1200, min: -350 },
        unit: "A/m",
      }),
    ).toMatchObject({
      label: "H_demag x [A/m]",
      maxLabel: "1200 A/m",
      minLabel: "-350 A/m",
    });
  });

  it("converts viewport colorbar limits to the selected display unit", () => {
    expect(
      resolveViewport3DColorbarLegend({
        colorMode: "x",
        displayUnit: "mT",
        quantityId: "H_demag",
        range: { max: 1_000_000, min: -500_000 },
        unit: "A/m",
      }),
    ).toMatchObject({
      label: "H_demag x [mT]",
      maxLabel: "1257 mT",
      minLabel: "-628.3 mT",
    });
  });

  it("stays hidden for orientation and HSL sphere coloring", () => {
    expect(
      resolveViewport3DColorbarLegend({
        colorMode: "orientation",
        quantityId: "m",
        range: { max: 1, min: 0 },
        unit: "1",
      }),
    ).toBeNull();
    expect(
      resolveViewport3DColorbarLegend({
        colorMode: "hsl_sphere",
        quantityId: "m",
        range: { max: 1, min: 0 },
        unit: "1",
      }),
    ).toBeNull();
  });

  it("uses the single rendered per-part scalar buffer for the viewport colorbar", () => {
    const xBuffer = scalarColorBuffer("x", { max: 0.4, min: -0.6 }, "inferno");

    expect(
      resolveViewport3DScalarColorbarLegend({
        colorPalette: "viridis",
        fieldModel: {
          scalarColors: null,
          scalarColorsByMode: new Map(),
          scalarColorsByPartAndMode: new Map([
            ["part-a", new Map([["x", xBuffer]])],
          ]),
        },
        quantityId: "m",
        surfaceColorMode: "x",
        unit: "1",
        vectorColorMode: "orientation",
      }),
    ).toMatchObject({
      label: "m x [1]",
      maxLabel: "0.4",
      minLabel: "-0.6",
      paletteGradient:
        "linear-gradient(90deg in srgb, rgb(0, 0, 4), rgb(66, 10, 104), rgb(147, 43, 93), rgb(221, 81, 58), rgb(252, 255, 164))",
    });
  });

  it("hides the viewport colorbar for mixed per-part scalar scales", () => {
    expect(
      resolveViewport3DScalarColorbarLegend({
        colorPalette: "viridis",
        fieldModel: {
          scalarColors: null,
          scalarColorsByMode: new Map(),
          scalarColorsByPartAndMode: new Map([
            [
              "part-a",
              new Map([["x", scalarColorBuffer("x", { max: 1, min: -1 })]]),
            ],
            [
              "part-b",
              new Map([["y", scalarColorBuffer("y", { max: 1, min: -1 })]]),
            ],
          ]),
        },
        quantityId: "m",
        surfaceColorMode: "x",
        unit: "1",
        vectorColorMode: "orientation",
      }),
    ).toBeNull();
  });

  it("keeps viewport scalar colorbars opt-in by part", () => {
    const xBuffer = scalarColorBuffer("x", { max: 0.4, min: -0.6 });

    expect(
      resolveViewport3DScalarColorbarLegends({
        colorPalette: "viridis",
        fieldModel: {
          scalarColors: null,
          scalarColorsByMode: new Map(),
          scalarColorsByPartAndMode: new Map([
            ["part-a", new Map([["x", xBuffer]])],
          ]),
        },
        parts: [scalarColorbarPart("part-a", { visible: false })],
        quantityId: "m",
        surfaceColorMode: "x",
        unit: "1",
        vectorColorMode: "orientation",
      }),
    ).toEqual([]);
  });

  it("returns separate viewport colorbars for mixed opt-in part scales", () => {
    expect(
      resolveViewport3DScalarColorbarLegends({
        colorPalette: "viridis",
        fieldModel: {
          scalarColors: null,
          scalarColorsByMode: new Map(),
          scalarColorsByPartAndMode: new Map([
            [
              "part-a",
              new Map([["x", scalarColorBuffer("x", { max: 1, min: -1 })]]),
            ],
            [
              "part-b",
              new Map([
                ["y", scalarColorBuffer("y", { max: 4, min: -2 }, "inferno")],
              ]),
            ],
          ]),
        },
        parts: [
          scalarColorbarPart("part-a", {
            label: "Permalloy",
            source: "component_x",
            visible: true,
          }),
          scalarColorbarPart("part-b", {
            label: "CoFeB",
            palette: "inferno",
            source: "component_y",
            visible: true,
          }),
        ],
        quantityId: "m",
        surfaceColorMode: "x",
        unit: "1",
        vectorColorMode: "orientation",
      }).map(({ legend }) => ({
        label: legend.label,
        maxLabel: legend.maxLabel,
        minLabel: legend.minLabel,
      })),
    ).toEqual([
      { label: "Permalloy: m x [1]", maxLabel: "1", minLabel: "-1" },
      { label: "CoFeB: m y [1]", maxLabel: "4", minLabel: "-2" },
    ]);
  });

  it("does not use global scalar range for a target-pass colorbar while target colors are pending", () => {
    expect(
      resolveViewport3DScalarColorbarLegends({
        colorPalette: "viridis",
        fieldModel: {
          scalarColors: null,
          scalarColorsByMode: new Map([
            ["x", scalarColorBuffer("x", { max: 1, min: -1 })],
          ]),
          scalarColorsByPartAndMode: new Map(),
          targetPasses: new Map([
            [
              "part-a",
              {
                fieldBuffer: null,
                fieldBufferState: "target-buffer",
                surface: {
                  degradation: "surface-colors-unavailable",
                  passId: "part-a:surface",
                  scalarColorMode: "x",
                  scalarColors: null,
                },
                vectors: {
                  buildReference: null,
                  degradation: null,
                  passId: "part-a:vector-glyph",
                  segments: null,
                },
              },
            ],
          ]),
        },
        parts: [
          scalarColorbarPart("part-a", {
            label: "Permalloy",
            source: "component_x",
            visible: true,
          }),
        ],
        quantityId: "m",
        surfaceColorMode: "x",
        unit: "1",
        vectorColorMode: "orientation",
      })[0]?.legend,
    ).toMatchObject({
      maxLabel: "pending",
      minLabel: "pending",
    });
  });

  it("keeps viewport colorbar keys stable when only the scalar range updates", () => {
    const first = resolveViewport3DScalarColorbarLegends({
      colorPalette: "viridis",
      fieldModel: {
        scalarColors: null,
        scalarColorsByMode: new Map(),
        scalarColorsByPartAndMode: new Map([
          [
            "part-a",
            new Map([["x", scalarColorBuffer("x", { max: 1, min: -1 })]]),
          ],
        ]),
      },
      parts: [
        scalarColorbarPart("part-a", {
          label: "Permalloy",
          source: "component_x",
          visible: true,
        }),
      ],
      quantityId: "m",
      surfaceColorMode: "x",
      unit: "1",
      vectorColorMode: "orientation",
    });
    const updated = resolveViewport3DScalarColorbarLegends({
      colorPalette: "viridis",
      fieldModel: {
        scalarColors: null,
        scalarColorsByMode: new Map(),
        scalarColorsByPartAndMode: new Map([
          [
            "part-a",
            new Map([["x", scalarColorBuffer("x", { max: 0.5, min: -0.25 })]]),
          ],
        ]),
      },
      parts: [
        scalarColorbarPart("part-a", {
          label: "Permalloy",
          source: "component_x",
          visible: true,
        }),
      ],
      quantityId: "m",
      surfaceColorMode: "x",
      unit: "1",
      vectorColorMode: "orientation",
    });

    expect(updated[0]?.key).toBe(first[0]?.key);
    expect(updated[0]?.legend).toMatchObject({
      maxLabel: "0.5",
      minLabel: "-0.25",
    });
  });

  it("keeps the last viewport colorbar visible while a replacement scale is building", () => {
    const previous = [
      {
        key: "part-a:m:x:viridis",
        legend: {
          label: "Permalloy: m x [1]",
          maxLabel: "1",
          minLabel: "-1",
          paletteGradient: "linear-gradient(90deg, black, white)",
        },
      },
    ];
    const current = [
      {
        key: "part-b:m:y:viridis",
        legend: {
          label: "CoFeB: m y [1]",
          maxLabel: "0.5",
          minLabel: "-0.5",
          paletteGradient: "linear-gradient(90deg, black, white)",
        },
      },
    ];

    expect(
      resolveRetainedViewport3DScalarColorbarLegends({
        current: [],
        previous,
        requested: true,
      }),
    ).toBe(previous);
    expect(
      resolveRetainedViewport3DScalarColorbarLegends({
        current: [],
        previous,
        requested: false,
      }),
    ).toEqual([]);
    expect(
      resolveRetainedViewport3DScalarColorbarLegends({
        current,
        previous,
        requested: true,
        requestedGroupKeys: new Set([
          "part-a:m:x:viridis",
          "part-b:m:y:viridis",
        ]),
      }),
    ).toEqual([...previous, ...current]);
    expect(
      resolveRetainedViewport3DScalarColorbarLegends({
        current,
        previous,
        requested: true,
        requestedGroupKeys: new Set(["part-b:m:y:viridis"]),
      }),
    ).toEqual(current);
    expect(
      resolveRetainedViewport3DScalarColorbarLegends({
        current: [
          {
            key: "part-a:m:y:viridis",
            legend: {
              label: "Permalloy: m y [1]",
              maxLabel: "0.75",
              minLabel: "-0.75",
              paletteGradient: "linear-gradient(90deg, black, white)",
            },
          },
        ],
        previous,
        requested: true,
        requestedGroupKeys: new Set(["part-a:m:y:viridis"]),
      }),
    ).toEqual([
      {
        key: "part-a:m:y:viridis",
        legend: {
          label: "Permalloy: m y [1]",
          maxLabel: "0.75",
          minLabel: "-0.75",
          paletteGradient: "linear-gradient(90deg, black, white)",
        },
      },
    ]);
  });

  it("uses the inherited palette when retaining viewport colorbar groups", () => {
    expect(
      resolveViewport3DRequestedColorbarGroupKeys(
        [
          scalarColorbarPart("part-a", {
            paletteInherited: true,
            source: "component_x",
            visible: true,
          }),
        ],
        "inferno",
      ),
    ).toEqual(new Set(["part-a:m:x:inferno"]));
    expect(
      resolveViewport3DRequestedColorbarGroupKeys([], "viridis", {
        fdmColorbarRequested: true,
      }),
    ).toEqual(new Set(["fdm"]));
  });

  it("includes surface projection mode when retaining viewport colorbar groups", () => {
    expect(
      resolveViewport3DRequestedColorbarGroupKeys(
        [
          scalarColorbarPart("part-a", {
            projectionMode: "surface_faces",
            source: "component_x",
            visible: true,
          }),
        ],
        "viridis",
      ),
    ).toEqual(new Set(["part-a:m:x:viridis:projection=surface_faces"]));
  });

  it("does not clear retained viewport colorbars while the render surface is unavailable", () => {
    expect(
      shouldClearRetainedViewport3DScalarColorbarLegends({
        fdmColorbarRequested: false,
        renderSurfaceAvailable: false,
        viewportColorbarRequested: false,
      }),
    ).toBe(false);
    expect(
      shouldClearRetainedViewport3DScalarColorbarLegends({
        fdmColorbarRequested: false,
        renderSurfaceAvailable: true,
        viewportColorbarRequested: false,
      }),
    ).toBe(true);
    expect(
      shouldClearRetainedViewport3DScalarColorbarLegends({
        fdmColorbarRequested: false,
        renderSurfaceAvailable: true,
        viewportColorbarRequested: true,
      }),
    ).toBe(false);
    expect(
      shouldRetainViewport3DScalarColorbarLegends({
        fdmColorbarRequested: false,
        renderSurfaceAvailable: false,
        viewportColorbarRequested: false,
      }),
    ).toBe(true);
    expect(
      resolveRetainedViewport3DScalarColorbarLegends({
        current: [],
        previous: [
          {
            key: "part-a:m:x:viridis",
            legend: {
              label: "Permalloy: m x [1]",
              maxLabel: "1",
              minLabel: "-1",
              paletteGradient: "linear-gradient(90deg, black, white)",
            },
          },
        ],
        requested: shouldRetainViewport3DScalarColorbarLegends({
          fdmColorbarRequested: false,
          renderSurfaceAvailable: false,
          viewportColorbarRequested: false,
        }),
      }),
    ).toHaveLength(1);
    expect(
      shouldRetainViewport3DScalarColorbarLegends({
        fdmColorbarRequested: false,
        renderSurfaceAvailable: true,
        viewportColorbarRequested: false,
      }),
    ).toBe(false);
  });

  it("keeps retained viewport colorbar plans during transient empty target refreshes", () => {
    const retainedPlan = planViewport3DColorbars({
      rangeStatesByGroupKey: new Map([
        [
          "m:x:viridis:part:part-a:range=auto=linear=asymmetric=min:auto=max:auto",
          {
            range: { max: 1, min: -1 },
            state: "current",
          },
        ],
      ]),
      targets: buildViewport3DColorbarTargetPlans({
        parts: [
          {
            id: "part-a",
            label: "Permalloy",
            settings: visualizationSettings({
              surfaceColorSource: "component_x",
              viewportColorbarVisible: true,
            }),
            targetKind: "part",
          },
        ],
      }),
    });

    expect(
      resolveViewport3DColorbarPlansForRender({
        planned: [],
        renderSurfaceAvailable: true,
        retained: retainedPlan,
        targetPlanAvailable: false,
        viewportColorbarRequested: false,
      }),
    ).toBe(retainedPlan);
    expect(
      resolveRetainedViewport3DColorbarPlansForStore({
        planned: [],
        renderSurfaceAvailable: true,
        retained: retainedPlan,
        targetPlanAvailable: false,
        viewportColorbarRequested: false,
      }),
    ).toBe(retainedPlan);
  });

  it("clears retained FDM colorbar ranges when field identity is incompatible", () => {
    const retainedPlan = planViewport3DColorbars({
      rangeStatesByGroupKey: new Map(),
      targets: buildViewport3DColorbarTargetPlans({
        fdmSettings: visualizationSettings({ viewportColorbarVisible: true }),
        parts: [],
      }),
    });

    expect(
      resolveViewport3DColorbarPlansForRender({
        fieldIdentityCompatible: false,
        planned: [],
        renderSurfaceAvailable: true,
        retained: retainedPlan,
        targetPlanAvailable: true,
        viewportColorbarRequested: true,
      }),
    ).toEqual([]);
    expect(
      resolveRetainedViewport3DColorbarPlansForStore({
        fieldIdentityCompatible: false,
        planned: [],
        renderSurfaceAvailable: true,
        retained: retainedPlan,
        targetPlanAvailable: true,
        viewportColorbarRequested: true,
      }),
    ).toEqual([]);
  });

  it("does not carry retained per-part colorbars into FDM colorbar mode", () => {
    const previous = [
      {
        key: "part-a:m:x:viridis",
        legend: {
          label: "Permalloy: m x [1]",
          maxLabel: "1",
          minLabel: "-1",
          paletteGradient: "linear-gradient(90deg, black, white)",
        },
      },
    ];
    const current = [
      {
        key: "fdm",
        legend: {
          label: "m x [1]",
          maxLabel: "0.5",
          minLabel: "-0.5",
          paletteGradient: "linear-gradient(90deg, black, white)",
        },
      },
    ];

    expect(
      resolveRetainedViewport3DScalarColorbarLegends({
        current,
        previous,
        requested: true,
        requestedGroupKeys: new Set(["fdm"]),
      }),
    ).toEqual(current);
  });

  it("plans viewport colorbars from target demand before scalar buffers are ready", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "part-a",
          label: "Permalloy",
          settings: visualizationSettings({
            surfaceColorSource: "component_x",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
      ],
    });
    const requested = planViewport3DColorbars({ targets });
    const rangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map(),
        scalarColorsByPartAndMode: new Map(),
      },
      plans: requested,
    });
    const plans = planViewport3DColorbars({
      rangeStatesByGroupKey: rangeStates,
      targets,
    });
    const legends = resolveViewport3DColorbarLegendsFromPlans({
      labelByTargetId: new Map([["part-a", "Permalloy"]]),
      plans,
    });

    expect(plans).toHaveLength(1);
    expect(plans[0]).toMatchObject({
      range: null,
      rangeState: "pending",
      targetIds: ["part-a"],
    });
    expect(legends).toEqual([
      {
        key: plans[0]?.renderKey,
        legend: expect.objectContaining({
          label: "Permalloy: m x [1]",
          maxLabel: "pending",
          minLabel: "pending",
        }),
      },
    ]);
  });

  it("shows the displayed modal glyph range instead of the magnetic target's live quantity", () => {
    const modalQuantityId = "analysis:eigen:mode";
    const modalRange = { min: -5, max: 5 };
    const parts = [
      {
        id: "film",
        label: "Film",
        settings: visualizationSettings({
          activeQuantityId: "m",
          shaderVisible: false,
          surfaceColorSource: "solid",
          vectorBudget: 48,
          vectorColorMode: "z",
          vectorsVisible: true,
        }),
        targetKind: "part" as const,
      },
      {
        id: "air",
        label: "Airbox",
        settings: visualizationSettings({ activeQuantityId: "H_demag" }),
        targetKind: "airbox" as const,
      },
    ];
    const availableQuantityIds = new Set(["m", "H_demag"]);
    const targets = buildViewport3DColorbarTargetPlans({
      analysisOverlayQuantityId: modalQuantityId,
      availableQuantityIds,
      parts,
    });
    const rangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map(),
        scalarColorsByPartAndMode: new Map(),
        targetPasses: new Map([
          [
            "film",
            {
              surface: { scalarColorMode: null, scalarColors: null },
              vectors: {
                colorScale: {
                  colorMode: "z",
                  colorPalette: "viridis",
                  quantityId: modalQuantityId,
                  range: modalRange,
                },
              },
            },
          ],
        ]),
      },
      plans: planViewport3DColorbars({ targets }),
    });
    const plans = planViewport3DColorbars({
      rangeStatesByGroupKey: rangeStates,
      targets,
    });
    const legends = resolveViewport3DColorbarLegendsFromPlans({
      labelByTargetId: new Map([["film", "Film"], ["air", "Airbox"]]),
      plans,
    });

    expect(legends.find(({ legend }) => legend.quantityId === modalQuantityId)?.legend)
      .toMatchObject({ colorMode: "z", range: modalRange, rangeState: "current" });
    expect(targets.find(({ targetId }) => targetId === "air")?.quantityId).toBe("H_demag");
    expect(buildViewport3DColorbarTargetPlans({ availableQuantityIds, parts })[0]?.quantityId)
      .toBe("m");
  });

  it("merges parent and inherited region legends when their effective scale is identical", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "part:film",
          label: "Film",
          settings: visualizationSettings({
            surfaceColorSource: "component_z",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
        {
          id: "part:film:r1",
          label: "Film: r1",
          settings: visualizationSettings({
            surfaceColorSource: "component_z",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
      ],
    });
    const requested = planViewport3DColorbars({ targets });
    const rangeStates = new Map(
      requested.map((plan) => [
        plan.groupKey,
        { range: { max: 0.05868, min: -0.05923 }, state: "current" as const },
      ]),
    );
    const plans = planViewport3DColorbars({
      rangeStatesByGroupKey: rangeStates,
      targets,
    });

    const legends = resolveViewport3DColorbarLegendsFromPlans({
      labelByTargetId: new Map([
        ["part:film", "Film"],
        ["part:film:r1", "Film: r1"],
      ]),
      plans,
    });

    expect(plans).toHaveLength(2);
    expect(legends).toHaveLength(1);
    expect(legends[0]?.legend.label).toBe("2 targets: m z [1]");
  });

  it("keeps separate legends when targets have different effective ranges", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "part:a",
          label: "A",
          settings: visualizationSettings({ surfaceColorSource: "component_z" }),
          targetKind: "part",
        },
        {
          id: "part:b",
          label: "B",
          settings: visualizationSettings({ surfaceColorSource: "component_z" }),
          targetKind: "part",
        },
      ],
    });
    const requested = planViewport3DColorbars({ targets });
    const plans = planViewport3DColorbars({
      rangeStatesByGroupKey: new Map(
        requested.map((plan, index) => [
          plan.groupKey,
          {
            range: { max: index + 1, min: -(index + 1) },
            state: "current" as const,
          },
        ]),
      ),
      targets,
    });

    expect(
      resolveViewport3DColorbarLegendsFromPlans({
        labelByTargetId: new Map(),
        plans,
      }),
    ).toHaveLength(2);
  });

  it("includes numeric vector-only Airbox targets in viewport colorbar planning", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "airbox",
          label: "Airbox",
          role: "airbox",
          settings: visualizationSettings({
            activeQuantityId: "H_demag",
            shaderVisible: false,
            surfaceColorSource: "solid",
            vectorColorMode: "x",
            vectorsVisible: true,
            viewportColorbarVisible: true,
          }),
          targetKind: "airbox",
        },
      ],
    });

    expect(planViewport3DColorbars({ targets })).toMatchObject([
      {
        colorMode: "x",
        quantityId: "H_demag",
        scopeKind: "airbox",
        targetIds: ["airbox"],
      },
    ]);
  });

  it("keeps FDM target-view colorbars on the full-domain field scope", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");
    const targetViewsStart = source.indexOf(
      "...sceneProps.fdmTargetViews.map((view) => ({",
    );
    const targetViewsEnd = source.indexOf(
      "      })),\n    ],",
      targetViewsStart,
    );
    const targetViewsSource = source.slice(targetViewsStart, targetViewsEnd);

    expect(targetViewsSource).toContain("objectScopeId: null");
    expect(targetViewsSource).toContain('targetKind: "fdm-domain"');
  });

  it("does not plan a colorbar for a quantity missing from the FDM catalog", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      availableQuantityIds: new Set(["m"]),
      fdmSettings: visualizationSettings({
        activeQuantityId: "H_demag",
        viewportColorbarVisible: true,
      }),
      parts: [
        {
          id: "airbox",
          label: "Airbox",
          role: "airbox",
          settings: visualizationSettings({
            activeQuantityId: "H_demag",
            viewportColorbarVisible: true,
          }),
          targetKind: "airbox",
        },
      ],
    });

    expect(targets).toEqual([]);
  });

  it("does not plan a second viewport colorbar for air-interface parts", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "part:permalloy_layer",
          label: "permalloy_layer",
          settings: visualizationSettings({
            surfaceColorSource: "component_x",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
        {
          id: "part:air-permalloy-interface",
          label: "Air ↔ permalloy_layer_geom",
          role: "interface",
          settings: visualizationSettings({
            surfaceColorSource: "component_x",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
      ],
    });

    const plans = planViewport3DColorbars({ targets });

    expect(plans).toHaveLength(1);
    expect(plans[0]).toMatchObject({
      scopeKind: "part",
      targetIds: ["part:permalloy_layer"],
    });
  });

  it("updates viewport colorbar range without changing the render key", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "part-a",
          label: "Permalloy",
          settings: visualizationSettings({
            surfaceColorSource: "component_x",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
      ],
    });
    const requested = planViewport3DColorbars({ targets });
    const firstRangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map(),
        scalarColorsByPartAndMode: new Map([
          [
            "part-a",
            new Map([["x", scalarColorBuffer("x", { max: 1, min: -1 })]]),
          ],
        ]),
      },
      plans: requested,
    });
    const first = planViewport3DColorbars({
      rangeStatesByGroupKey: firstRangeStates,
      targets,
    });
    const secondRangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map(),
        scalarColorsByPartAndMode: new Map([
          [
            "part-a",
            new Map([
              ["x", scalarColorBuffer("x", { max: 0.25, min: -0.75 })],
            ]),
          ],
        ]),
      },
      plans: requested,
    });
    const second = planViewport3DColorbars({
      previousPlans: new Map(first.map((plan) => [plan.groupKey, plan])),
      rangeStatesByGroupKey: secondRangeStates,
      targets,
    });

    expect(second[0]?.renderKey).toBe(first[0]?.renderKey);
    expect(second[0]?.range).toEqual({ max: 0.25, min: -0.75 });
    expect(second[0]?.rangeState).toBe("current");
  });

  it("uses target-pass scalar ranges for mixed target viewport colorbars", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "part-a",
          label: "Permalloy",
          settings: visualizationSettings({
            surfaceColorSource: "component_x",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
        {
          id: "part-b",
          label: "CoFeB",
          settings: visualizationSettings({
            surfaceColorSource: "orientation",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
        {
          id: "part-c",
          label: "Vectors",
          settings: visualizationSettings({
            shaderVisible: false,
            surfaceColorSource: "solid",
            vectorBudget: 512,
            vectorsVisible: true,
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
      ],
    });
    const requested = planViewport3DColorbars({ targets });
    const rangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map([
          ["x", scalarColorBuffer("x", { max: 1, min: -1 }, "viridis", "m")],
        ]),
        scalarColorsByPartAndMode: new Map(),
        targetPasses: new Map([
          [
            "part-a",
            {
              fieldBuffer: null,
              fieldBufferState: "target-buffer",
              surface: {
                passId: "test:surface",
degradation: null,
                scalarColorMode: "x",
                scalarColors: scalarColorBuffer(
                  "x",
                  { max: 0.25, min: -0.75 },
                  "viridis",
                  "m",
                ),
              },
              vectors: {
                passId: "test:vector-glyph",
buildReference: null,
                degradation: null,
                segments: null,
              },
            },
          ],
        ]),
      },
      plans: requested,
    });
    const plans = planViewport3DColorbars({
      rangeStatesByGroupKey: rangeStates,
      targets,
    });

    expect(plans).toHaveLength(2);
    expect(plans.find((plan) => plan.targetIds.includes("part-a"))).toMatchObject({
      colorMode: "x",
      range: { max: 0.25, min: -0.75 },
      rangeState: "current",
      targetIds: ["part-a"],
    });
    expect(plans.find((plan) => plan.targetIds.includes("part-c"))).toMatchObject({
      colorMode: "magnitude",
      range: null,
      rangeState: "pending",
      targetIds: ["part-c"],
    });
  });

  it("does not use a global colorbar range when a target-pass surface rejects the mode", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "part-a",
          label: "Permalloy",
          settings: visualizationSettings({
            surfaceColorSource: "component_x",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
      ],
    });
    const requested = planViewport3DColorbars({ targets });
    const rangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map([
          ["x", scalarColorBuffer("x", { max: 1, min: -1 }, "viridis", "m")],
        ]),
        scalarColorsByPartAndMode: new Map(),
        targetPasses: new Map([
          [
            "part-a",
            {
              fieldBuffer: null,
              fieldBufferState: "target-buffer",
              surface: {
                passId: "test:surface",
degradation: "sampled-buffer-not-surface-capable",
                scalarColorMode: "x",
                scalarColors: null,
              },
              vectors: {
                passId: "test:vector-glyph",
buildReference: null,
                degradation: null,
                segments: null,
              },
            },
          ],
        ]),
      },
      plans: requested,
    });
    const plans = planViewport3DColorbars({
      rangeStatesByGroupKey: rangeStates,
      targets,
    });

    expect(plans[0]).toMatchObject({
      range: null,
      rangeState: "pending",
      targetIds: ["part-a"],
    });
  });

  it("uses the full-domain target-pass range before global colorbar buffers", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      fdmSettings: visualizationSettings({
        surfaceColorSource: "component_x",
        viewportColorbarVisible: true,
      }),
      parts: [],
    });
    const requested = planViewport3DColorbars({ targets });
    const rangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map([
          ["x", scalarColorBuffer("x", { max: 1, min: -1 }, "viridis", "m")],
        ]),
        scalarColorsByPartAndMode: new Map(),
        targetPasses: new Map([
          [
            "full",
            {
              fieldBuffer: null,
              fieldBufferState: "derived-global",
              surface: {
                degradation: null,
                passId: "full:surface",
                scalarColorMode: "x",
                scalarColors: scalarColorBuffer(
                  "x",
                  { max: 0.25, min: -0.75 },
                  "viridis",
                  "m",
                ),
              },
              vectors: {
                buildReference: null,
                degradation: null,
                passId: "full:vector-glyph",
                segments: null,
              },
            },
          ],
        ]),
      },
      plans: requested,
    });
    const plans = planViewport3DColorbars({
      rangeStatesByGroupKey: rangeStates,
      targets,
    });

    expect(plans[0]).toMatchObject({
      range: { max: 0.25, min: -0.75 },
      rangeState: "current",
      scopeKind: "full",
      targetIds: ["fdm"],
    });
  });

  it("does not use global full-domain colorbar buffers when target-pass model is authoritative but missing the full target", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      fdmSettings: visualizationSettings({
        surfaceColorSource: "component_x",
        viewportColorbarVisible: true,
      }),
      parts: [],
    });
    const requested = planViewport3DColorbars({ targets });
    const rangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map([
          ["x", scalarColorBuffer("x", { max: 1, min: -1 }, "viridis", "m")],
        ]),
        scalarColorsByPartAndMode: new Map(),
        targetPasses: new Map([
          [
            "part-a",
            {
              fieldBuffer: null,
              fieldBufferState: "target-buffer",
              surface: {
                degradation: null,
                passId: "part-a:surface",
                scalarColorMode: "x",
                scalarColors: scalarColorBuffer(
                  "x",
                  { max: 0.25, min: -0.75 },
                  "viridis",
                  "m",
                ),
              },
              vectors: {
                buildReference: null,
                degradation: null,
                passId: "part-a:vector-glyph",
                segments: null,
              },
            },
          ],
        ]),
      },
      plans: requested,
    });
    const plans = planViewport3DColorbars({
      rangeStatesByGroupKey: rangeStates,
      targets,
    });

    expect(plans[0]).toMatchObject({
      range: null,
      rangeState: "pending",
      scopeKind: "full",
      targetIds: ["fdm"],
    });
  });

  it("retains the previous compatible colorbar range while the next range is pending", () => {
    const targets = buildViewport3DColorbarTargetPlans({
      parts: [
        {
          id: "part-a",
          label: "Permalloy",
          settings: visualizationSettings({
            surfaceColorSource: "component_x",
            viewportColorbarVisible: true,
          }),
          targetKind: "part",
        },
      ],
    });
    const requested = planViewport3DColorbars({ targets });
    const readyRangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map(),
        scalarColorsByPartAndMode: new Map([
          [
            "part-a",
            new Map([["x", scalarColorBuffer("x", { max: 1, min: -1 })]]),
          ],
        ]),
      },
      plans: requested,
    });
    const ready = planViewport3DColorbars({
      rangeStatesByGroupKey: readyRangeStates,
      targets,
    });
    const pendingRangeStates = resolveViewport3DColorbarRangeStates({
      fieldModel: {
        scalarColorsByMode: new Map(),
        scalarColorsByPartAndMode: new Map(),
      },
      plans: requested,
    });
    const pending = planViewport3DColorbars({
      previousPlans: new Map(ready.map((plan) => [plan.groupKey, plan])),
      rangeStatesByGroupKey: pendingRangeStates,
      targets,
    });
    const legends = resolveViewport3DColorbarLegendsFromPlans({
      labelByTargetId: new Map([["part-a", "Permalloy"]]),
      plans: pending,
    });

    expect(pending[0]?.rangeState).toBe("stale-compatible");
    expect(pending[0]?.range).toEqual({ max: 1, min: -1 });
    expect(legends[0]?.legend).toMatchObject({
      maxLabel: "1",
      minLabel: "-1",
    });
  });
});

describe("formatHysteresisReplayLabel", () => {
  it("labels the loaded hysteresis point snapshot in the 3D HUD", () => {
    expect(
      formatHysteresisReplayLabel({
        fieldOrientation: "in_plane_y",
        fieldRevision: 41,
        measurementAxis: "field_axis",
        meshIdentity: "study_domain",
        pointId: 4,
        quantityId: "m",
        resourceRef: null,
        snapshotId: "hysteresis_point_005",
        stageId: "hysteresis-1",
        targetId: "hysteresis-step:hysteresis-1:4",
      }),
    ).toBe("Replay Hysteresis point 4 · hysteresis_point_005");
    expect(formatHysteresisReplayLabel(null)).toBeNull();
  });
});

describe("formatHysteresisReplayGlyphVector", () => {
  it("serializes normalized replay glyph vectors for viewport frame diagnostics", () => {
    expect(formatHysteresisReplayGlyphVector([0, 0.6, 0.8])).toBe(
      "0.000000 0.600000 0.800000",
    );
    expect(formatHysteresisReplayGlyphVector(null)).toBe("");
  });
});

describe("notifyMeshTopologyRendered", () => {
  it("emits one topology-rendered event per mesh revision", () => {
    const emit = vi.fn();
    const lastRevision = { current: null as string | number | null };

    notifyMeshTopologyRendered({
      bus: { emit },
      lastRevision,
      meshRevision: 7,
      rendererId: "viewport-3d-main",
    });
    notifyMeshTopologyRendered({
      bus: { emit },
      lastRevision,
      meshRevision: 7,
      rendererId: "viewport-3d-main",
    });
    notifyMeshTopologyRendered({
      bus: { emit },
      lastRevision,
      meshRevision: "8",
      rendererId: "viewport-3d-main",
    });

    expect(emit).toHaveBeenCalledTimes(2);
    expect(emit).toHaveBeenNthCalledWith(1, "mesh:topology-rendered", {
      meshRevision: 7,
      rendererId: "viewport-3d-main",
    });
    expect(emit).toHaveBeenNthCalledWith(2, "mesh:topology-rendered", {
      meshRevision: "8",
      rendererId: "viewport-3d-main",
    });
  });

  it("does not emit before a real topology revision is known", () => {
    const emit = vi.fn();

    notifyMeshTopologyRendered({
      bus: { emit },
      lastRevision: { current: null },
      meshRevision: null,
      rendererId: "viewport-3d-main",
    });

    expect(emit).not.toHaveBeenCalled();
  });

  it("stores a sticky viewport delivery confirmation per session and resets cleanly", async () => {
    const modelMod = await import("./Viewport3DModule.model");
    expect(typeof modelMod.getLatestMeshTopologyRenderedConfirmation).toBe("function");
    expect(typeof modelMod.resetMeshTopologyRenderedConfirmations).toBe("function");

    modelMod.resetMeshTopologyRenderedConfirmations();
    const emit = vi.fn();
    notifyMeshTopologyRendered({
      bus: { emit },
      lastRevision: { current: null },
      meshRevision: 42,
      rendererId: "viewport-3d-main",
      sessionId: "sess-a",
    });

    expect(modelMod.getLatestMeshTopologyRenderedConfirmation("sess-a")).toEqual({
      meshRevision: 42,
      rendererId: "viewport-3d-main",
    });
    expect(modelMod.getLatestMeshTopologyRenderedConfirmation("sess-b")).toBeNull();

    modelMod.resetMeshTopologyRenderedConfirmations();
    expect(modelMod.getLatestMeshTopologyRenderedConfirmation("sess-a")).toBeNull();
  });
});

describe("Viewport3DModule scene wiring", () => {
  it("keeps worker ownership in both the DOM viewport and the separate renderer", () => {
    const viewportSource = readFileSync(new URL("./Viewport3DModule.tsx", import.meta.url), "utf8");
    const sceneSource = readFileSync(new URL("./layers/Viewport3DScene.tsx", import.meta.url), "utf8");

    expect(viewportSource).toContain("useViewport3DWorkerRuntime(reportWorkerRuntimeCounts)");
    expect(sceneSource).toContain("useViewport3DWorkerRuntime();");
  });

  it("publishes target-specific FDM Airbox render evidence", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");

    expect(source).toContain(
      'data-fdm-airbox-target={airboxRenderView?.target.id ?? "airbox"}',
    );
    expect(source).toContain("data-fdm-airbox-model-count");
    expect(source).toContain("data-fdm-airbox-vector-segment-count");
    expect(source).toContain("data-fdm-airbox-points-visible");
    expect(source).toContain("airboxDisplaySettings.pointsVisible");
    expect(source).toContain("data-fdm-airbox-wireframe-visible");
    expect(source).toContain("data-fdm-airbox-vectors-visible");
  });

  it("keeps ordinary camera gestures local while committing the latest pose to the registry", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );
    const patchCameraStart = source.indexOf("const patchCameraState = useCallback");
    const saveCameraStart = source.indexOf("const saveCameraState = useCallback");
    const renderStart = source.indexOf("\n  return (", saveCameraStart);

    expect(patchCameraStart).toBeGreaterThanOrEqual(0);
    expect(saveCameraStart).toBeGreaterThan(patchCameraStart);
    expect(renderStart).toBeGreaterThan(saveCameraStart);

    const patchCameraStateSource = source.slice(patchCameraStart, saveCameraStart);
    const saveCameraStateSource = source.slice(saveCameraStart, renderStart);

    expect(patchCameraStateSource).toContain(
      "kernel.cameraRegistry.patchCamera(patch);",
    );
    expect(patchCameraStateSource).not.toContain("visualizationSync.queuePatch");
    expect(saveCameraStateSource).toContain("const accepted =");
    expect(saveCameraStateSource).toContain("if (accepted) {");
    expect(saveCameraStateSource).toContain("viewport3dStore.setCameraView(");
    expect(saveCameraStateSource).toContain("kernel.cameraRegistry.patchCamera(");
    expect(saveCameraStateSource).toContain(
      "buildViewport3DCameraRegistryPatch(camera),",
    );
    expect(saveCameraStateSource).toContain("epoch,");
    expect(saveCameraStateSource).not.toContain("visualizationSync.queuePatch");
    expect(saveCameraStateSource).not.toContain("queuePatch({ camera: nextCamera })");
    expect(source).toContain("kernel.cameraRegistry.beginInteraction(epoch);");
    expect(source).toContain("kernel.cameraRegistry.endInteraction(epoch);");
    expect(source).toContain(
      "onCameraInteractionStart={beginCameraInteraction}",
    );
    expect(source).toContain("onCameraInteractionEnd={endCameraInteraction}");
  });

  it("installs the Three console policy before mounting the R3F canvas", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );
    const installCall = source.indexOf("installViewport3DThreeConsolePolicy();");
    const canvasStart = source.indexOf("<Viewport3DCanvas");

    expect(source).toContain(
      'import { installViewport3DThreeConsolePolicy } from "./viewport3dThreeConsolePolicy";',
    );
    expect(installCall).toBeGreaterThanOrEqual(0);
    expect(canvasStart).toBeGreaterThan(installCall);
  });

  it("forwards dimension-frame widget state into the scene", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain(
      "dimensionFrameMode={commandState.widgets.dimensionFrameMode}",
    );
    expect(source).toContain(
      "dimensionFrameDensity={commandState.widgets.dimensionFrameDensity}",
    );
    expect(source).toContain(
      "scaleLabelsVisible={commandState.widgets.scaleLabelsVisible}",
    );
    expect(source).toContain("scaleUnitMode={commandState.widgets.scaleUnitMode}");
  });

  it("does not remount the native canvas for visual-profile-only changes", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("canvasContextKey");
    expect(source).toContain("Viewport3DRendererProfile");
    expect(source).not.toContain("key={`viewport-3d-canvas-${visualProfile.id}`}");
    expect(source).not.toContain("${effectAntialias ? \"aa\" : \"no-aa\"}");
  });

  it("captures screenshots after a committed viewport frame instead of a fixed timeout", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("pendingCaptureRevisionRef");
    expect(source).toContain("completePendingViewport3DCapture");
    expect(source).not.toContain("window.setTimeout(captureFrame, 80)");
  });

  it("keeps canvas DPR fixed during camera gestures to avoid zoom flicker", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );
    const canvasStart = source.indexOf("<Viewport3DCanvas");
    const canvasEnd = source.indexOf("<Viewport3DRendererProfile", canvasStart);
    expect(canvasEnd).toBeGreaterThan(canvasStart);
    const canvasBlock = source.slice(canvasStart, canvasEnd);

    expect(canvasBlock).toContain("dpr={canvasDpr}");
    expect(source).not.toContain('import { AdaptiveDpr } from "@react-three/drei";');
    expect(source).not.toContain("<AdaptiveDpr");
    expect(source).not.toContain("interactionActive: sceneProps.interactionActive");
  });

  it("keeps R3F Canvas configuration props referentially stable", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );
    const canvasStart = source.indexOf("<Viewport3DCanvas");
    const canvasEnd = source.indexOf("<Viewport3DRendererProfile", canvasStart);
    expect(canvasEnd).toBeGreaterThan(canvasStart);
    const canvasBlock = source.slice(canvasStart, canvasEnd);

    expect(source).toContain("const canvasCamera = useMemo");
    expect(source).toContain('import { Viewport3DCanvas } from "./Viewport3DCanvas";');
    expect(source).not.toContain('import { Canvas, useThree } from "@react-three/fiber";');
    expect(source).toContain("VIEWPORT_3D_CANVAS_GL_NO_ANTIALIAS");
    expect(source).toContain("VIEWPORT_3D_CANVAS_GL_ANTIALIAS");
    expect(source).toContain("VIEWPORT_3D_CANVAS_GL_CAPTURE");
    expect(source).toContain("VIEWPORT_3D_CANVAS_GL_CAPTURE_NO_ANTIALIAS");
    expect(source).toContain("resolveStableViewport3DCanvasGlOptions");
    expect(source.replace(/\r\n/g, "\n")).toContain(
      "const canvasGlOptions = resolveStableViewport3DCanvasGlOptions(\n    getViewport3DVisualProfile(canvasContextProfileId),\n    effectAntialias,\n  );",
    );
    expect(source).toContain("const handleCanvasCreated = useCallback");
    expect(source).toContain("const handleCanvasPointerMissed = useCallback");
    expect(canvasBlock).toContain("camera={canvasCamera}");
    expect(canvasBlock).toContain("gl={canvasGlOptions}");
    expect(canvasBlock).toContain("onCreated={handleCanvasCreated}");
    expect(source).toContain("<Viewport3DExportMenu onCommand={onViewCommand}>");
    expect(canvasBlock).toContain("onPointerMissed={handleCanvasPointerMissed}");
    expect(canvasBlock).not.toContain("camera={{");
    expect(canvasBlock).not.toContain("onCreated={({ gl }) =>");
  });

  it("holds transport only for a real camera interaction", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("const beginCameraInteraction = useCallback");
    expect(source).toContain(
      "const cameraFieldUpdateHold = useMemo(() => createViewport3DInteractionFieldHold(), []);",
    );
    expect(source).toContain("cameraFieldUpdateHold.begin(epoch);");
    expect(source).toContain("cameraFieldUpdateHold.end(epoch);");
    expect(source).toContain("kernel.cameraRegistry.beginInteraction(epoch);");
    expect(source).toContain("kernel.cameraRegistry.endInteraction(epoch);");
    expect(source).toContain("cameraFieldUpdateHold.begin(epoch);");
    expect(source).not.toContain("onPointerDownCapture={holdFieldUpdatesForPointerGesture}");
    expect(source).not.toContain("onPointerUpCapture={releaseFieldUpdatePointerHold}");
  });

  it("exposes camera diagnostics for browser smoke checks", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain(
      'data-camera-position={sceneProps.cameraState.position.join(" ")}',
    );
    expect(source).toContain('data-camera-projection={sceneProps.cameraProjection}');
    expect(source).toContain(
      'data-camera-target={sceneProps.cameraState.target.join(" ")}',
    );
    expect(source).toContain(
      'data-camera-up={sceneProps.cameraState.up.join(" ")}',
    );
    expect(source).toContain(
      'data-hysteresis-replay-snapshot-id={hysteresisReplayTarget?.snapshotId ?? ""}',
    );
    expect(source).toContain(
      'data-hysteresis-replay-stage-id={hysteresisReplayTarget?.stageId ?? ""}',
    );
  });

  it("mounts an explicit field-data issue dialog for missing shader or vector data", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("Viewport3DResourceIssueDialog");
    expect(source).toContain("fieldDataIssue");
    expect(source).toContain("data unavailable");
    expect(source).toContain("fm-viewport-3d__issue-banner");
  });

  it("keeps informational HUD pills in one truncating lane with tooltips", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );
    const css = readFileSync("src/design/styles/viewport-3d.css", "utf8");
    const lane = source.slice(
      source.indexOf('<div className="fm-viewport-3d__hud-info">'),
      source.indexOf("</div>", source.indexOf('<div className="fm-viewport-3d__hud-info">')),
    );

    expect(lane).toContain("<Viewport3DFieldLabel");
    expect(lane).toContain("<span title={status || undefined}>{status}</span>");
    expect(lane).toContain("<span title={hudSampleSummary}>{hudSampleSummary}</span>");
    // Interactive controls stay outside the truncating lane.
    expect(lane).not.toContain("<Select");
    expect(lane).not.toContain("<Button");
    expect(css).toMatch(/\.fm-viewport-3d__hud-info \{[^}]*flex-wrap: nowrap;[^}]*overflow: hidden;/);
    expect(css).toMatch(/\.fm-viewport-3d__issue-banner-text \{[^}]*white-space: nowrap;/);
    // Annotated image export still draws the pills that moved into the lane.
    expect(
      readFileSync(new URL("./viewport3dImageExport.ts", import.meta.url), "utf8"),
    ).toContain(":scope > span, :scope > .fm-viewport-3d__hud-info > span");
  });

  it("gates the temporary azimuth and polar controls behind an explicit browser debug flag", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");

    expect(source).toContain("viewport3DOrbitDebugEnabledFromBrowserConfig()");
    expect(source).toContain("const orbitDebugEnabled =");
    expect(source).toContain("orbitDebugEnabled && clientReady && colors");
    expect(source).toContain(
      "orbitDebugStore={orbitDebugEnabled ? orbitDebugStore : undefined}",
    );
    expect(source).toContain("Viewport3DOrbitDebugPanel");
    expect(source).toContain('aria-label="Temporary orbit controls"');
    expect(source).toContain('label="Azimuth"');
    expect(source).toContain('label="Polar"');
    expect(source).toContain("orbitDebugRevision");
    expect(source).toContain("orbitDebugCommitRevision");
    expect(source).toContain("onAnglesChange={orbitDebugStore.applyAngles}");
    expect(source).toContain("onAnglesCommit={orbitDebugStore.commitAngles}");
  });

  it("keeps diagnostic region visibility off by default and source selection separate", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("DEFAULT_REGION_DIAGNOSTIC_OVERLAY_STATE");
    expect(source).toContain('aria-label="Region overlays"');
    expect(source).toContain("Regions");
    expect(source).toContain("regionDiagnosticOverlayState.visible");
    expect(source).toContain("Auto");
    expect(source).toContain("Authored");
    expect(source).toContain("Realized");
    expect(source).toContain("Both");

    const styles = readFileSync(
      new URL("../../design/styles/viewport-3d.css", import.meta.url),
      "utf8",
    );
    expect(styles).toMatch(
      /\.fm-viewport-3d__region-modes\s*\{[\s\S]*?pointer-events:\s*auto;/,
    );
  });

  it("exposes the FDM universe carrier through the canonical Airbox display target", () => {
    const source = readFileSync(
      new URL("./Viewport3DModule.tsx", import.meta.url),
      "utf8",
    ).replace(/\r\n/g, "\n");

    expect(source).toContain('aria-label="Airbox overlay"');
    expect(source).toMatch(/\n\s+Airbox\n/);
    expect(source).toContain("sceneProps.airboxSettings.visible");
    expect(source).toContain("patchTarget(AIRBOX_VISUALIZATION_TARGET");
    expect(source).not.toContain(
      "patchTarget(FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET",
    );
    expect(source).toContain("legend.magneticSupport");
    expect(source).toContain("legend.outsideSupport");
    expect(source).toContain('className="fm-viewport-3d__airbox-legend"');
    expect(source).toContain("viewportSelectionForFdmUniverseOutsideSupport");
    expect(source).toContain(
      "onSelectFdmUniverseOutsideSupport={onSelectFdmUniverseOutsideSupport}",
    );
    expect(source).not.toContain("FDM Airbox mesh");

    const styles = readFileSync(
      new URL("../../design/styles/viewport-3d.css", import.meta.url),
      "utf8",
    );
    expect(styles).toMatch(
      /\.fm-viewport-3d__airbox-legend\s*\{[\s\S]*?text-overflow:\s*ellipsis;/,
    );
  });
});

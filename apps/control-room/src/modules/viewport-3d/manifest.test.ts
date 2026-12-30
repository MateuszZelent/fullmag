import { describe, expect, it, vi } from "vitest";

import { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import { VISUALIZATION_STATE_PATH } from "@/kernel/api/apiPaths";
import { ALL_MODULES } from "@/modules/registry";

import { registerViewport3DProjectionOwner } from "./viewport3dCameraCommands";
import { viewport3dManifest } from "./manifest";
import { getViewport3DInspectorSnapshot, setViewport3DInspectorContext } from "./viewport3dInspectorState";
import { viewport3dStore } from "./viewport3dStore";
import { VIEWPORT_3D_FRAMELOOP } from "./viewport3dTypes";

describe("viewport3dManifest", () => {
  function registerViewportCommands() {
    const registry = new CommandRegistry();
    for (const command of viewport3dManifest.contributes?.commands ?? []) {
      registry.register(command);
    }
    return registry;
  }

  it("registers the 3D viewport as the viewport-main module", () => {
    expect(ALL_MODULES.find((manifest) => manifest.id === "viewport-3d"))
      .toBe(viewport3dManifest);
    expect(viewport3dManifest.slots).toContain("viewport-main");
    expect(viewport3dManifest.listens).toContain("resource:invalidated");
    expect(viewport3dManifest.emits).toContain("workspace:selection-changed");
  });

  it("keeps an Inspector fit separate from a subsequent scene fit", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();
    const before = viewport3dStore.getSnapshot().fitRevision;
    await registry.execute("viewport-3d.fit-selection", { source: "inspector" });
    expect(viewport3dStore.getSnapshot()).toMatchObject({
      fitRevision: before + 1,
      fitTarget: "selection",
    });
    await registry.execute("viewport-3d.fit", { source: "test" });
    expect(viewport3dStore.getSnapshot()).toMatchObject({
      fitRevision: before + 2,
      fitTarget: "scene",
    });
  });

  it("contributes executable viewport camera commands", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();
    const before = viewport3dStore.getSnapshot();

    await expect(
      registry.execute("viewport-3d.fit", { source: "test" }),
    ).resolves.toMatchObject({ status: "completed" });
    await expect(
      registry.execute("viewport-3d.reset-camera", { source: "test" }),
    ).resolves.toMatchObject({ status: "completed" });
    await expect(
      registry.execute("viewport-3d.capture-frame", { source: "test" }),
    ).resolves.toMatchObject({ status: "completed" });

    expect(viewport3dStore.getSnapshot().fitRevision).toBe(
      before.fitRevision + 1,
    );
    expect(viewport3dStore.getSnapshot().resetCameraRevision).toBe(
      before.resetCameraRevision + 1,
    );
    expect(viewport3dStore.getSnapshot().captureRevision).toBe(
      before.captureRevision + 1,
    );
    expect(viewport3dStore.getSnapshot().visualProfileId).toBe("capture");
    expect(viewport3dStore.getSnapshot().captureReturnProfileId).toBe(
      "interactive",
    );
  });

  it("opens the active 3D model export dialog through the command registry", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();

    await expect(registry.execute("viewport-3d.export-model", { source: "menu" }))
      .resolves.toMatchObject({ status: "completed" });
    expect(viewport3dStore.getSnapshot().widgets.export3dDialogOpen).toBe(true);
    viewport3dStore.resetForTest();
  });

  it("opens viewport settings and resets appearance sections through commands", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();

    expect(registry.get("viewport-3d.open-settings")).toBeDefined();
    expect(registry.get("workspace.visualization-settings")).toBeDefined();
    for (const section of ["background", "frame", "lighting", "effects", "all"]) {
      expect(registry.get(`viewport-3d.reset-appearance-${section}`)).toBeDefined();
    }

    await registry.execute("viewport-3d.open-settings", { source: "test" });
    expect(getViewport3DInspectorSnapshot().context).toBe("view");
    await registry.execute("viewport-3d.open-camera-dialog", { source: "test" });
    expect(getViewport3DInspectorSnapshot().section).toBe("view");
    await registry.execute("viewport-3d.toggle-settings", { source: "test" });
    expect(getViewport3DInspectorSnapshot().context).toBe("selection");
    setViewport3DInspectorContext("selection");

    viewport3dStore.setAppearance({ backgroundMode: "solid" });
    await registry.execute("viewport-3d.reset-appearance-background", {
      source: "test",
    });
    expect(viewport3dStore.getSnapshot().appearance.backgroundMode).toBe("gradient");
  });

  it("contributes orientation widget commands for ribbon and palette", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();

    expect(registry.get("viewport-3d.toggle-viewcube")).toBeDefined();
    expect(registry.get("viewport-3d.hsl-reference-auto")).toBeDefined();
    expect(registry.get("viewport-3d.hsl-reference-on")).toBeDefined();
    expect(registry.get("viewport-3d.hsl-reference-off")).toBeDefined();
    expect(registry.get("viewport-3d.rotation-camera")).toBeDefined();
    expect(registry.get("viewport-3d.rotation-object")).toBeDefined();
    expect(registry.get("viewport-3d.profile-figure")).toBeDefined();
    expect(registry.get("viewport-3d.profile-interactive-lite")).toMatchObject({
      title: "Use Fast quality profile",
    });
    expect(registry.get("viewport-3d.profile-interactive")).toMatchObject({
      title: "Use Standard quality profile",
    });
    expect(registry.get("viewport-3d.profile-balanced")).toMatchObject({
      title: "Use Detailed quality profile",
    });
    expect(registry.get("viewport-3d.profile-figure")).toMatchObject({
      title: "Use Figure quality profile",
    });
    expect(registry.get("viewport-3d.fdm-topography-toggle")).toBeDefined();
    expect(registry.get("viewport-3d.inspect-toggle")).toBeDefined();
    expect(registry.get("viewport-3d.fdm-topography-component-magnitude"))
      .toBeDefined();

    await registry.execute("viewport-3d.toggle-viewcube", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.viewCubeVisible).toBe(false);
    expect(registry.isActive("viewport-3d.toggle-viewcube", { source: "test" }))
      .toBe(false);

    await registry.execute("viewport-3d.hsl-reference-on", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.hslReferenceMode).toBe("on");
    expect(registry.isActive("viewport-3d.hsl-reference-on", { source: "test" }))
      .toBe(true);

    await registry.execute("viewport-3d.hsl-reference-off", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.hslReferenceMode).toBe("off");
    expect(registry.isActive("viewport-3d.hsl-reference-off", { source: "test" }))
      .toBe(true);

    expect(registry.isActive("viewport-3d.rotation-object", { source: "test" }))
      .toBe(true);
    await registry.execute("viewport-3d.rotation-camera", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.rotationMode).toBe("camera");
    expect(registry.isActive("viewport-3d.rotation-camera", { source: "test" }))
      .toBe(true);

    await registry.execute("viewport-3d.fdm-topography-toggle", {
      resourceData: {
        "session:status": {
          capabilities: { explicit_topology: false, structured_grid: true },
          domain: { discretization: "fdm" },
        },
      },
      source: "test",
    });
    expect(viewport3dStore.getSnapshot().widgets.fdmTopographyEnabled).toBe(true);

    expect(
      registry.isActive("viewport-3d.inspect-toggle", { source: "test" }),
    ).toBe(false);
    await registry.execute("viewport-3d.inspect-toggle", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.inspectEnabled).toBe(true);
    expect(
      registry.isActive("viewport-3d.inspect-toggle", { source: "test" }),
    ).toBe(true);

    await registry.execute(
      "viewport-3d.fdm-topography-component-magnitude",
      {
        resourceData: {
          "session:status": {
            capabilities: { explicit_topology: false, structured_grid: true },
            domain: { discretization: "fdm" },
          },
        },
        source: "test",
      },
    );
    expect(viewport3dStore.getSnapshot().widgets.fdmTopographyComponent).toBe(
      "magnitude",
    );
  });

  it("limits FDM topography commands to structured-grid sessions with a reason", () => {
    const registry = registerViewportCommands();
    const commandId = "viewport-3d.fdm-topography-toggle";
    const femContext = {
      resourceData: {
        "session:status": {
          capabilities: { explicit_topology: true, structured_grid: false },
          domain: { discretization: "fem" },
        },
      },
      source: "test" as const,
    };
    const fdmContext = {
      resourceData: {
        "session:status": {
          capabilities: { explicit_topology: false, structured_grid: true },
          domain: { discretization: "fdm" },
        },
      },
      source: "test" as const,
    };

    expect(registry.isEnabled(commandId, femContext)).toBe(false);
    expect(registry.get(commandId)?.disabledReason?.(femContext)).toContain(
      "not applicable to a FEM explicit-topology session",
    );
    expect(registry.isEnabled(commandId, fdmContext)).toBe(true);
    expect(registry.get(commandId)?.disabledReason?.(fdmContext)).toBeNull();
  });

  it("contributes dimension frame commands for the ribbon and palette", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();

    expect(registry.get("viewport-3d.dimension-frame-off")).toBeDefined();
    expect(registry.get("viewport-3d.dimension-frame-floor")).toBeDefined();
    expect(registry.get("viewport-3d.dimension-frame-cage")).toBeDefined();
    expect(registry.get("viewport-3d.dimension-density-auto")).toBeDefined();
    expect(registry.get("viewport-3d.dimension-density-coarse")).toBeDefined();
    expect(registry.get("viewport-3d.dimension-density-fine")).toBeDefined();
    expect(registry.get("viewport-3d.scale-labels-toggle")).toBeDefined();
    expect(registry.get("viewport-3d.scale-unit-auto")).toBeDefined();
    expect(registry.get("viewport-3d.scale-unit-nm")).toBeDefined();
    expect(registry.get("viewport-3d.scale-unit-um")).toBeDefined();
    expect(registry.get("viewport-3d.scale-unit-mm")).toBeDefined();
    expect(registry.get("viewport-3d.scale-unit-m")).toBeDefined();

    expect(
      registry.isActive("viewport-3d.dimension-frame-floor", { source: "test" }),
    ).toBe(true);
    await registry.execute("viewport-3d.dimension-frame-cage", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.dimensionFrameMode).toBe("cage");
    expect(
      registry.isActive("viewport-3d.dimension-frame-cage", { source: "test" }),
    ).toBe(true);

    await registry.execute("viewport-3d.dimension-density-fine", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.dimensionFrameDensity).toBe("fine");

    expect(
      registry.isActive("viewport-3d.dimension-annotation-ticks", { source: "test" }),
    ).toBe(true);
    await registry.execute("viewport-3d.dimension-annotation-extents", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.dimensionFrameAnnotation).toBe("extents");

    expect(
      registry.isActive("viewport-3d.scale-labels-toggle", { source: "test" }),
    ).toBe(true);
    await registry.execute("viewport-3d.scale-labels-toggle", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.scaleLabelsVisible).toBe(false);

    await registry.execute("viewport-3d.scale-unit-nm", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.scaleUnitMode).toBe("nm");
  });

  it("sends projection to the mounted camera owner without a separate live registry write", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();
    const patchOwner = vi.fn();
    const patchLiveCamera = vi.fn();
    const release = registerViewport3DProjectionOwner("perspective", patchOwner);
    try {
      await expect(registry.execute("view-projection", { source: "test", cameraRegistry: { patchCamera: patchLiveCamera } as never })).resolves.toMatchObject({ status: "completed" });
      expect(patchOwner).toHaveBeenCalledWith({ projection: "orthographic" });
      expect(patchLiveCamera).not.toHaveBeenCalled();
      expect(viewport3dStore.getSnapshot().widgets.cameraProjection).toBe("perspective");
    } finally { release(); }
  });

  it("toggles the active owner repeatedly even when resource data is stale", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();
    const patchOwner = vi.fn();
    const release = registerViewport3DProjectionOwner("perspective", patchOwner);
    const context = { source: "test", resourceData: { [VISUALIZATION_STATE_PATH]: { camera: { projection: "perspective" } } } } as never;
    try {
      await registry.execute("view-projection", context);
      expect(registry.isActive("view-projection", context)).toBe(true);
      await registry.execute("view-projection", context);
      expect(registry.isActive("view-projection", context)).toBe(false);
      expect(patchOwner.mock.calls).toEqual([[{ projection: "orthographic" }], [{ projection: "perspective" }]]);
    } finally { release(); }
    expect(registry.get("view-projection")?.isEnabled?.(context)).toBe(false);
  });

  it("contributes visual quality profile commands", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();

    expect(viewport3dStore.getSnapshot().visualProfileId).toBe("interactive");

    await expect(
      registry.execute("viewport-3d.profile-figure", { source: "test" }),
    ).resolves.toMatchObject({ status: "completed" });

    expect(viewport3dStore.getSnapshot().visualProfileId).toBe("figure");
    expect(registry.isActive("viewport-3d.profile-figure", { source: "test" }))
      .toBe(true);
    expect(registry.isActive("viewport-3d.profile-interactive", { source: "test" }))
      .toBe(false);

    await registry.execute("viewport-3d.profile-capture", { source: "test" });
    expect(viewport3dStore.getSnapshot().visualProfileId).toBe("capture");
    expect(viewport3dStore.getSnapshot().captureReturnProfileId).toBeNull();
  });

  it("restores the previous visual profile after one-shot capture", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();

    await registry.execute("viewport-3d.profile-figure", { source: "test" });
    await registry.execute("viewport-3d.capture-frame", { source: "test" });

    expect(viewport3dStore.getSnapshot().visualProfileId).toBe("capture");
    expect(viewport3dStore.getSnapshot().captureReturnProfileId).toBe("figure");

    viewport3dStore.completeCapture();

    expect(viewport3dStore.getSnapshot().visualProfileId).toBe("figure");
    expect(viewport3dStore.getSnapshot().captureReturnProfileId).toBeNull();

    await registry.execute("viewport-3d.profile-capture", { source: "test" });
    await registry.execute("viewport-3d.capture-frame", { source: "test" });
    viewport3dStore.completeCapture();

    expect(viewport3dStore.getSnapshot().visualProfileId).toBe("capture");
    expect(viewport3dStore.getSnapshot().captureReturnProfileId).toBeNull();
  });

  it("uses demand rendering instead of an always-on R3F loop", () => {
    expect(VIEWPORT_3D_FRAMELOOP).toBe("demand");
  });

  it("contributes 3D trim cutaway and dynamic camera peel commands", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();

    expect(registry.isActive("viewport-3d.trim-toggle", { source: "test" })).toBe(false);
    await registry.execute("viewport-3d.trim-toggle", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("plane");
    expect(registry.isActive("viewport-3d.trim-toggle", { source: "test" })).toBe(true);

    await registry.execute("viewport-3d.trim-preset-octant", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("corner");

    await registry.execute("viewport-3d.trim-reset", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("off");

    expect(registry.isActive("viewport-3d.dynamic-camera-peel-toggle", { source: "test" })).toBe(false);
    await registry.execute("viewport-3d.dynamic-camera-peel-toggle", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.enabled).toBe(true);
    expect(registry.isActive("viewport-3d.dynamic-camera-peel-toggle", { source: "test" })).toBe(true);

    await registry.execute("viewport-3d.dynamic-camera-peel-reset", { source: "test" });
    expect(viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.enabled).toBe(false);
  });

  it("bridges axis-aligned 3D trim planes into 2D View and supports ribbon box-axis commands", async () => {
    viewport3dStore.resetForTest();
    const registry = registerViewportCommands();
    const patches: unknown[] = [];
    let activeModule: string | null = null;
    const layout = {
      setActiveViewportMainModule: (id: string) => {
        activeModule = id;
      },
      setFocusedSlot: () => undefined,
    };
    const visualizationSync = {
      flushNow: async () => undefined,
      queuePatch: (patch: unknown) => {
        patches.push(patch);
      },
    };

    // Disabled when trim is off
    expect(registry.isEnabled("viewport-3d.trim-open-in-2d", { source: "test" })).toBe(false);

    // Enable Half X -> bridges to YZ at 0.5
    await registry.execute("viewport-3d.trim-preset-half-x", { source: "test" });
    expect(registry.isActive("viewport-3d.trim-preset-half-x", { source: "test" })).toBe(true);
    expect(registry.isEnabled("viewport-3d.trim-open-in-2d", { source: "test" })).toBe(true);
    const result = await registry.execute("viewport-3d.trim-open-in-2d", {
      layout: layout as never,
      source: "test",
      visualizationSync: visualizationSync as never,
    });
    expect(result.status).toBe("completed");
    expect(activeModule).toBe("field-map");
    expect(patches).toEqual([
      {
        planar: {
          crop: null,
          default_slice: {
            operator: { kind: "plane_sample" },
            plane: "yz",
            position_fraction: 0.5,
          },
          source: { kind: "default" },
        },
      },
    ]);

    // Ribbon box-axis toggle, bound update, and axis reset
    await registry.execute("viewport-3d.trim-toggle-axis", {
      input: { axis: "y" },
      source: "ribbon",
    });
    expect(viewport3dStore.getSnapshot().widgets.trim.mode).toBe("box");
    expect(viewport3dStore.getSnapshot().widgets.trim.boxMax[1]).toBeCloseTo(0.5, 5);
    await registry.execute("viewport-3d.trim-set-box-bound", {
      input: { axis: "y", bound: "min", percent: 20 },
      source: "ribbon",
    });
    expect(viewport3dStore.getSnapshot().widgets.trim.boxMin[1]).toBeCloseTo(0.2, 5);
    await registry.execute("viewport-3d.trim-reset-axis", {
      input: { axis: "y" },
      source: "ribbon",
    });
    expect(viewport3dStore.getSnapshot().widgets.trim.boxMin[1]).toBe(0);
    expect(viewport3dStore.getSnapshot().widgets.trim.boxMax[1]).toBe(1);
  });
});

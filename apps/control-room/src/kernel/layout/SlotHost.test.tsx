import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { ControlRoomApi } from "../api/ControlRoomApi";
import { RequestDiagnosticsController } from "../api/RequestDiagnosticsController";
import { CommandDiagnosticsController } from "../commands/CommandDiagnosticsController";
import { CommandRegistry } from "../commands/CommandRegistry";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { KernelContext } from "../KernelContext";
import { LayoutController } from "./LayoutController";
import { ModuleRegistry } from "../module/ModuleRegistry";
import { DiagnosticRecorderController } from "../performance/diagnostic-recorder/DiagnosticRecorderController";
import { RealtimeConnectionController } from "../realtime/RealtimeConnectionController";
import { RealtimeInvalidationBridge } from "../realtime/RealtimeInvalidationBridge";
import { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import { SelectionController } from "../selection/SelectionController";
import { ObjectMoveToolController } from "../authoring/ObjectMoveToolController";
import { ObjectEditSessionController } from "../authoring/object-edit/ObjectEditSessionController";
import type { KernelApi, ModuleManifest } from "../types";
import { AnalysisFieldOverlayController } from "../visualization/AnalysisFieldOverlayController";
import { ModeCompositionController } from "../visualization/ModeCompositionController";
import { ChartViewportHandoffController } from "@/kernel/visualization/ChartViewportHandoffController";
import { CameraRegistryController } from "../visualization/CameraRegistryController";
import { ObjectVisualizationController } from "../visualization/ObjectVisualizationController";
import { VisualizationDebugController } from "../visualization/VisualizationDebugController";
import { VisualizationRegistrySyncController } from "../visualization/VisualizationRegistrySyncController";
import { viewport3dManifest } from "@/modules/viewport-3d/manifest";

import { isChunkLoadError, SlotHost } from "./SlotHost";
import { resolveSlotModuleManifest } from "./SlotHost.model";
import { installSimulationPreparationTestDom } from "./simulationPreparationTestDom.test-support";

function TestModule() {
  return <div>Auto-discovered module</div>;
}

function makeKernel(): KernelApi {
  const bus = new EventBus<KernelEventMap>();
  const resources = new ResourceInvalidationController(bus);
  const api = new ControlRoomApi({ fetchImpl: async () => new Response("{}") });
  return {
    api,
    analysisFieldOverlay: new AnalysisFieldOverlayController(),
  chartViewportHandoff: new ChartViewportHandoffController(),
    bus,
    cameraRegistry: new CameraRegistryController({ api: api.visualization }),
    commandDiagnostics: new CommandDiagnosticsController(),
    commands: new CommandRegistry(),
    diagnostics: new RequestDiagnosticsController(),
    diagnosticRecorder: new DiagnosticRecorderController({
      config: { enabled: false },
    }),
    modules: new ModuleRegistry(),
    objectEditSession: new ObjectEditSessionController(),
    objectMoveTool: new ObjectMoveToolController(),
    realtime: new RealtimeInvalidationBridge(resources),
    realtimeConnection: new RealtimeConnectionController(),
    resources,
    selection: new SelectionController(bus),
    layout: new LayoutController(bus),
    modeComposition: new ModeCompositionController({
      getActiveModeComposition: (options) =>
        api.visualization.modeComposition.active(options),
      patchActiveModeComposition: (patch, options) =>
        api.visualization.modeComposition.patch(patch, options),
    }),
    visualization: new ObjectVisualizationController(),
    visualizationDebug: new VisualizationDebugController(),
    visualizationSync: new VisualizationRegistrySyncController({
      api: api.visualization,
      resources,
    }),
  };
}

describe("SlotHost", () => {
  it("keeps Explorer mounted on panel-left when the canonical Results ribbon tab is active", () => {
    const explorer: ModuleManifest = {
      id: "explorer",
      title: "Explorer",
      version: "0.1.0",
      slots: ["panel-left"],
      component: async () => ({ default: TestModule }),
    };
    const results: ModuleManifest = {
      ...explorer,
      activationTab: "results" as const,
      id: "results-navigator",
      title: "Results",
    };

    expect(resolveSlotModuleManifest([explorer, results], "results")?.id).toBe(
      "explorer",
    );
    expect(resolveSlotModuleManifest([explorer, results], "home")?.id).toBe(
      "explorer",
    );
  });

  it("renders an empty slot fallback when no module is active", () => {
    const kernel = makeKernel();
    const html = renderToStaticMarkup(
      <KernelContext.Provider value={kernel}>
        <SlotHost slotId="panel-left" moduleManifest={null} />
      </KernelContext.Provider>,
    );

    expect(html).toContain("data-slot-id=\"panel-left\"");
    expect(html).toContain("No module mounted");
  });

  it("auto-discovers the first module registered for a slot", () => {
    const kernel = makeKernel();
    kernel.modules.register({
      id: "auto-test",
      title: "Auto Test",
      version: "0.1.0",
      slots: ["panel-left"],
      component: async () => ({ default: TestModule }),
    });

    const html = renderToStaticMarkup(
      <KernelContext.Provider value={kernel}>
        <SlotHost slotId="panel-left" />
      </KernelContext.Provider>,
    );

    expect(html).toContain("data-slot-id=\"panel-left\"");
    expect(html).toContain("Loading");
    expect(html).not.toContain("No module mounted");
  });

  it("auto-discovers the registered 3D viewport module for viewport-main", () => {
    const kernel = makeKernel();
    kernel.modules.register(viewport3dManifest);

    const html = renderToStaticMarkup(
      <KernelContext.Provider value={kernel}>
        <SlotHost slotId="viewport-main" />
      </KernelContext.Provider>,
    );

    expect(html).toContain("data-slot-id=\"viewport-main\"");
    expect(html).toContain("Loading");
    expect(html).not.toContain("No module mounted");
  });

  it("auto-discovers a module registered only for viewport-aux", () => {
    const kernel = makeKernel();
    kernel.modules.register({
      id: "viewport-aux-test",
      title: "2D Test",
      version: "0.1.0",
      slots: ["viewport-aux"],
      component: async () => ({ default: TestModule }),
    });

    const html = renderToStaticMarkup(
      <KernelContext.Provider value={kernel}>
        <SlotHost slotId="viewport-aux" />
      </KernelContext.Provider>,
    );

    expect(html).toContain("data-slot-id=\"viewport-aux\"");
    expect(html).toContain("Loading");
    expect(html).not.toContain("No module mounted");
  });

  it("identifies ChunkLoadError by name or webpack message", () => {
    const byName = new Error("something failed");
    byName.name = "ChunkLoadError";
    expect(isChunkLoadError(byName)).toBe(true);
    expect(
      isChunkLoadError(new Error("Loading chunk 42 failed. (error: /_next/static/chunks/42.js)")),
    ).toBe(true);
    expect(isChunkLoadError(new Error("ChunkLoadError: timeout"))).toBe(true);
    expect(isChunkLoadError(new Error("Regular runtime error"))).toBe(false);
    expect(isChunkLoadError(null)).toBe(false);
  });

  it("auto-retries transient ChunkLoadError and mounts without showing the error boundary", async () => {
    vi.useFakeTimers();
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();
    let calls = 0;

    const manifest: ModuleManifest = {
      id: "chunk-auto-retry-module",
      title: "Ribbon",
      version: "0.1.0",
      slots: ["toolbar-top"],
      component: async () => {
        calls += 1;
        if (calls <= 2) {
          const err = new Error("Loading chunk ribbon failed.");
          err.name = "ChunkLoadError";
          throw err;
        }
        return { default: () => <div data-testid="recovered-ribbon">Ribbon Ready</div> };
      },
    };

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <SlotHost slotId="toolbar-top" moduleManifest={manifest} />
          </KernelContext.Provider>,
        );
      });

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_000);
      });

      expect(calls).toBe(3);
      expect(container.textContent).toContain("Ribbon Ready");
      expect(container.querySelector('[role="alert"]')).toBeNull();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
      vi.useRealTimers();
    }
  });

  it("evicts lazyCache on Retry and offers Reload page when ChunkLoadError persists", async () => {
    vi.useFakeTimers();
    const consoleErrorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();
    let calls = 0;

    const manifest: ModuleManifest = {
      id: "chunk-manual-retry-module",
      title: "Ribbon",
      version: "0.1.0",
      slots: ["toolbar-top"],
      component: async () => {
        calls += 1;
        // First mount exhausts initial attempt + 2 auto-retries (= 3 calls).
        if (calls <= 3) {
          const err = new Error("Loading chunk ribbon failed.");
          err.name = "ChunkLoadError";
          throw err;
        }
        return { default: () => <div data-testid="manual-recovered">Manual Retry Succeeded</div> };
      },
    };

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <SlotHost slotId="toolbar-top" moduleManifest={manifest} />
          </KernelContext.Provider>,
        );
      });

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_000);
      });

      expect(calls).toBe(3);
      const alert = container.querySelector('[role="alert"]');
      expect(alert).not.toBeNull();
      expect(alert?.textContent).toContain("Ribbon failed to mount");

      const buttons = Array.from(container.querySelectorAll<HTMLButtonElement>("button"));
      const retryButton = buttons.find((b) => b.textContent?.trim() === "Retry");
      const reloadButton = buttons.find((b) => b.textContent?.trim() === "Reload page");
      expect(retryButton).toBeDefined();
      expect(reloadButton).toBeDefined();

      await act(async () => {
        retryButton?.click();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(50);
      });

      expect(calls).toBe(4);
      expect(container.textContent).toContain("Manual Retry Succeeded");
      expect(container.querySelector('[role="alert"]')).toBeNull();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
      consoleErrorSpy.mockRestore();
      vi.useRealTimers();
    }
  });

  it("does not auto-retry non-chunk errors, hides Reload page, and still recovers on manual Retry", async () => {
    const consoleErrorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();
    let calls = 0;

    const manifest: ModuleManifest = {
      id: "non-chunk-retry-module",
      title: "Inspector",
      version: "0.1.0",
      slots: ["panel-right"],
      component: async () => {
        calls += 1;
        if (calls === 1) {
          throw new Error("Module initialization crashed");
        }
        return { default: () => <div>Recovered Inspector</div> };
      },
    };

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <SlotHost slotId="panel-right" moduleManifest={manifest} />
          </KernelContext.Provider>,
        );
      });

      expect(calls).toBe(1);
      expect(container.querySelector('[role="alert"]')?.textContent).toContain(
        "Module initialization crashed",
      );
      const buttons = Array.from(container.querySelectorAll<HTMLButtonElement>("button"));
      expect(buttons.find((b) => b.textContent?.trim() === "Reload page")).toBeUndefined();
      const retryButton = buttons.find((b) => b.textContent?.trim() === "Retry");
      expect(retryButton).toBeDefined();

      await act(async () => {
        retryButton?.click();
      });

      expect(calls).toBe(2);
      expect(container.textContent).toContain("Recovered Inspector");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
      consoleErrorSpy.mockRestore();
    }
  });
});

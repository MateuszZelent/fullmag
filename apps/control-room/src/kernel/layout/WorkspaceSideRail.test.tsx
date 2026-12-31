import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import { ControlRoomApi } from "../api/ControlRoomApi";
import { RequestDiagnosticsController } from "../api/RequestDiagnosticsController";
import { ObjectEditSessionController } from "../authoring/object-edit/ObjectEditSessionController";
import { ObjectMoveToolController } from "../authoring/ObjectMoveToolController";
import { CommandDiagnosticsController } from "../commands/CommandDiagnosticsController";
import { CommandRegistry } from "../commands/CommandRegistry";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { KernelContext } from "../KernelContext";
import { ModuleRegistry } from "../module/ModuleRegistry";
import { DiagnosticRecorderController } from "../performance/diagnostic-recorder/DiagnosticRecorderController";
import { RealtimeConnectionController } from "../realtime/RealtimeConnectionController";
import { RealtimeInvalidationBridge } from "../realtime/RealtimeInvalidationBridge";
import { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import { SelectionController } from "../selection/SelectionController";
import type { KernelApi } from "../types";
import { AnalysisFieldOverlayController } from "../visualization/AnalysisFieldOverlayController";
import { CameraRegistryController } from "../visualization/CameraRegistryController";
import { ChartViewportHandoffController } from "../visualization/ChartViewportHandoffController";
import { ModeCompositionController } from "../visualization/ModeCompositionController";
import { ObjectVisualizationController } from "../visualization/ObjectVisualizationController";
import { VisualizationDebugController } from "../visualization/VisualizationDebugController";
import { VisualizationRegistrySyncController } from "../visualization/VisualizationRegistrySyncController";
import { liveChartsUiStore } from "@/modules/live-charts/public";
import { setViewport3DInspectorContext } from "@/modules/viewport-3d/public";
import { resetExplorerStoreForTests } from "@/modules/explorer/explorerStore";
import { sessionErrorStore } from "../diagnostics/sessionErrorStore";
import { analyzeShellState } from "./analyzeShellState";

import { LayoutController } from "./LayoutController";
import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
} from "./simulationPreparationTestDom.test-support";
import { WorkspaceSideRail } from "./WorkspaceSideRail";
import { workspaceNavigation } from "./workspaceNavigation";
import { readWorkspaceLocation } from "./workspaceLocation";
import { MESHING_BUILDS_CURRENT_PATH, SESSIONS_PATH } from "../api/apiPaths";
import { resourceRuntimeKeyForClientScope } from "../resources/resourceClientScope";
import { sharedResourceRuntimeStore } from "../resources/ResourceRuntimeStore";
import { sessionScopedResourceKey } from "../resources/sessionResourceIdentity";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";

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
    layout: new LayoutController(bus),
    modules: new ModuleRegistry(),
    objectEditSession: new ObjectEditSessionController(),
    objectMoveTool: new ObjectMoveToolController(),
    modeComposition: new ModeCompositionController({
      getActiveModeComposition: (options) =>
        api.visualization.modeComposition.active(options),
      patchActiveModeComposition: (patch, options) =>
        api.visualization.modeComposition.patch(patch, options),
    }),
    realtime: new RealtimeInvalidationBridge(resources),
    realtimeConnection: new RealtimeConnectionController(),
    resources,
    selection: new SelectionController(bus),
    visualization: new ObjectVisualizationController(),
    visualizationDebug: new VisualizationDebugController(),
    visualizationSync: new VisualizationRegistrySyncController({
      api: api.visualization,
      resources,
    }),
  };
}

afterEach(() => {
  setViewport3DInspectorContext("selection");
  resetExplorerStoreForTests();
  liveChartsUiStore.reset();
  analyzeShellState.resetForTests();
  sessionErrorStore.resetForTests();
});

describe("WorkspaceSideRail (right)", () => {
  it("exposes Selection, 3D View and Export tabs and toggles the right panel", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <WorkspaceSideRail side="right" />
          </KernelContext.Provider>,
        );
      });

      const items = findElements(
        container,
        (element) => element.getAttribute("data-rail-item") !== null,
      ).map((element) => element.getAttribute("data-rail-item"));
      expect(items.slice(0, 3)).toEqual(["selection", "view", "export"]);

      const exportButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "export",
        "export rail item",
      );
      expect(exportButton.getAttribute("aria-label")).toBe("Export");
      expect(exportButton.getAttribute("aria-pressed")).toBe("false");

      await act(async () => {
        exportButton.click();
      });
      expect(exportButton.getAttribute("data-active")).toBe("true");
      expect(exportButton.getAttribute("aria-pressed")).toBe("true");
      expect(kernel.layout.get().panelVisible.right).toBe(true);

      // Clicking the active rail item collapses the panel; clicking again reopens it.
      await act(async () => {
        exportButton.click();
      });
      expect(kernel.layout.get().panelVisible.right).toBe(false);
      expect(exportButton.getAttribute("aria-pressed")).toBe("false");

      await act(async () => {
        exportButton.click();
      });
      expect(kernel.layout.get().panelVisible.right).toBe(true);
      expect(exportButton.getAttribute("aria-pressed")).toBe("true");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

describe("WorkspaceSideRail (left)", () => {
  it("exposes Helper and Errors tabs and displays a live badge when errors are recorded", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <WorkspaceSideRail side="left" />
          </KernelContext.Provider>,
        );
      });

      const items = findElements(
        container,
        (element) => element.getAttribute("data-rail-item") !== null,
      ).map((element) => element.getAttribute("data-rail-item"));
      expect(items).toEqual([
        "model",
        "resources",
        "live-charts",
        "helper",
        "script-outline",
        "session-files",
        "jobs",
        "diagnostics",
        "errors",
      ]);

      const errorsButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "errors",
        "errors rail item",
      );
      expect(errorsButton.getAttribute("data-error-count")).toBeNull();

      await act(async () => {
        sessionErrorStore.record({
          category: "backend",
          code: "COMMAND_FAILED",
          message: "Air domain required",
          source: "backend:mesh_build",
          title: "mesh_build failed",
        });
      });

      expect(errorsButton.getAttribute("data-error-count")).toBe("1");
      expect(errorsButton.getAttribute("aria-label")).toBe(
        "Errors (1 error recorded)",
      );

      const helperButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "helper",
        "helper rail item",
      );
      await act(async () => {
        helperButton.click();
      });
      expect(helperButton.getAttribute("data-active")).toBe("true");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("ignores stale errors from another session and folds live Problems errors for the active session", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();
    const clientScope = kernel.api.resourceCacheScope;
    const sessionIdentity = {
      requestScopeEpoch: "r1",
      sessionEpoch: "e1",
      sessionId: "session-b",
    };

    // Seed active session-b in shared runtime store with 0 problems initially.
    sharedResourceRuntimeStore.updateData(
      resourceRuntimeKeyForClientScope(SESSIONS_PATH, clientScope),
      {
        schema_version: "2.0",
        sessions: [
          {
            current: true,
            name: "Session B",
            session_id: "session-b",
            status: "awaiting_command",
          },
        ],
      },
      "sessions-b",
    );
    sharedResourceRuntimeStore.updateData(
      resourceRuntimeKeyForClientScope(SESSION_STATUS_RESOURCE_KEY, clientScope),
      {
        domain: { discretization: "fem" },
        resources: { mesh_revision: 1, scene_revision: 1 },
        session: {
          name: "Session B",
          request_scope_epoch: "r1",
          session_epoch: "e1",
          session_id: "session-b",
        },
        solver: { state: "idle" },
      },
      1,
    );

    // Record a stale error scoped to a DIFFERENT session (session-a).
    sessionErrorStore.setSessionScope("session-a", "local::session=session-a&epoch=e1&request_scope_epoch=r1");
    sessionErrorStore.record({
      category: "backend",
      code: "STALE_ERROR",
      message: "Old session failure",
      source: "backend:mesh_build",
      title: "Old failure",
    });

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <WorkspaceSideRail side="left" />
          </KernelContext.Provider>,
        );
      });

      const errorsButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "errors",
        "errors rail item",
      );
      // Stale session-a error MUST NOT show on session-b.
      expect(errorsButton.getAttribute("data-error-count")).toBeNull();
      expect(errorsButton.getAttribute("aria-label")).toBe("Errors");

      // Publish a live mesh failure in session-b -> left rail badge reflects 1 error.
      const meshKey = resourceRuntimeKeyForClientScope(
        sessionScopedResourceKey(sessionIdentity, MESHING_BUILDS_CURRENT_PATH),
        clientScope,
      );
      await act(async () => {
        sharedResourceRuntimeStore.updateData(
          meshKey,
          {
            active_build: null,
            last_build_error: "Gmsh tetrahedralization failed",
            revision: 2,
          },
          2,
        );
      });

      expect(errorsButton.getAttribute("data-error-count")).toBe("1");
      expect(errorsButton.getAttribute("aria-label")).toBe(
        "Errors (1 error recorded)",
      );
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("swaps left rail Zone 2 to canonical accent Live Charts tools and coordinates drawer mode with Explorer tabs", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();
    kernel.layout.setActiveViewportMainModule("live-charts");

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <WorkspaceSideRail side="left" />
          </KernelContext.Provider>,
        );
      });

      const items = findElements(
        container,
        (element) => element.getAttribute("data-rail-item") !== null,
      ).map((element) => element.getAttribute("data-rail-item"));
      expect(items).toEqual([
        "model",
        "live-charts-left:explorer",
        "live-charts-left:windows",
        "live-charts-left:entries",
        "jobs",
        "diagnostics",
        "errors",
      ]);

      const windowsButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "live-charts-left:windows",
        "windows rail item",
      );
      expect(windowsButton.getAttribute("data-rail-tone")).toBe("default");
      expect(windowsButton.getAttribute("aria-label")).toBe("Windows & Layout");

      await act(async () => {
        windowsButton.click();
      });
      expect(liveChartsUiStore.getSnapshot().leftDrawerMode).toBe("live-charts");
      expect(liveChartsUiStore.getSnapshot().leftTab).toBe("windows");
      expect(windowsButton.getAttribute("data-active")).toBe("true");

      // Clicking Jobs switches drawer mode back to explorer without unmounting Live Charts
      const jobsButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "jobs",
        "jobs rail item",
      );
      await act(async () => {
        jobsButton.click();
      });
      expect(liveChartsUiStore.getSnapshot().leftDrawerMode).toBe("explorer");
      expect(jobsButton.getAttribute("data-active")).toBe("true");
      expect(windowsButton.getAttribute("data-active")).toBe("false");

      // Clicking Entry Log returns drawer mode to live-charts and activates entries tab
      const entriesButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "live-charts-left:entries",
        "entries rail item",
      );
      await act(async () => {
        entriesButton.click();
      });
      expect(liveChartsUiStore.getSnapshot().leftDrawerMode).toBe("live-charts");
      expect(liveChartsUiStore.getSnapshot().leftTab).toBe("entries");
      expect(entriesButton.getAttribute("data-active")).toBe("true");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

describe("WorkspaceSideRail (right, Live Charts context)", () => {
  it("swaps right rail Zone 2 to Chart Inspector, Measure Δ A/B, and Export & Provenance and coordinates with Selection", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();
    kernel.layout.setActiveViewportMainModule("live-charts");

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <WorkspaceSideRail side="right" />
          </KernelContext.Provider>,
        );
      });

      const items = findElements(
        container,
        (element) => element.getAttribute("data-rail-item") !== null,
      ).map((element) => element.getAttribute("data-rail-item"));
      expect(items).toEqual([
        "selection",
        "live-charts-right:inspector",
        "live-charts-right:measure",
        "live-charts-right:export",
      ]);

      const measureButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "live-charts-right:measure",
        "measure rail item",
      );
      expect(measureButton.getAttribute("data-rail-tone")).toBe("default");
      expect(measureButton.getAttribute("aria-label")).toBe("Measure Δ A/B");

      await act(async () => {
        measureButton.click();
      });
      expect(liveChartsUiStore.getSnapshot().rightTool).toBe("measure");
      expect(liveChartsUiStore.getSnapshot().rightToolActive).toBe(true);
      expect(measureButton.getAttribute("data-active")).toBe("true");

      // Clicking Selection deactivates right Live Charts tool and restores selection inspector context
      const selectionButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "selection",
        "selection rail item",
      );
      await act(async () => {
        selectionButton.click();
      });
      expect(liveChartsUiStore.getSnapshot().rightToolActive).toBe(false);
      expect(selectionButton.getAttribute("data-active")).toBe("true");
      expect(measureButton.getAttribute("data-active")).toBe("false");

      // Clicking Export & Provenance re-activates right Live Charts tool
      const exportButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "live-charts-right:export",
        "export rail item",
      );
      await act(async () => {
        exportButton.click();
      });
      expect(liveChartsUiStore.getSnapshot().rightTool).toBe("export");
      expect(liveChartsUiStore.getSnapshot().rightToolActive).toBe(true);
      expect(exportButton.getAttribute("data-active")).toBe("true");
      const nav = workspaceNavigation(kernel);
      expect(nav.getSnapshot().panels.tool).toBe("export");
      const target = readWorkspaceLocation("/session/A~disk/live-charts",
        "?drawer=windows&right=live-chart-tool&tool=measure");
      await act(async () => nav.restore("A", target));
      expect(liveChartsUiStore.getSnapshot().rightTool).toBe("export");
      await act(async () => nav.finishExplorer(nav.getSnapshot().restore!.id, target.explorer));
      expect(liveChartsUiStore.getSnapshot()).toMatchObject({
        leftDrawerMode: "live-charts", leftTab: "windows", rightTool: "measure", rightToolActive: true,
      });
      expect(measureButton.getAttribute("data-active")).toBe("true");
      const stale = readWorkspaceLocation("/session/A~disk/live-charts",
        "?drawer=windows&right=live-chart-tool&tool=measure&chart=removed&pane=gone");
      await act(async () => nav.restore("A", stale));
      await act(async () => nav.finishExplorer(nav.getSnapshot().restore!.id, stale.explorer));
      expect(nav.getSnapshot().panels).toMatchObject({
        drawer: "windows", tool: "measure", chart: "overview", pane: "mag",
      });
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

describe("WorkspaceSideRail (Analyze Studio fixed 2-icon left rail)", () => {
  it("renders EXACTLY 2 fixed Mauve left-rail icons (Analyze Tree & Add Analysis) with global Model/Jobs/Diagnostics/Errors intact", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel();
    kernel.layout.setActiveViewportMainModule("analysis-plots");

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <WorkspaceSideRail side="left" />
          </KernelContext.Provider>,
        );
      });

      const items = findElements(
        container,
        (element) => element.getAttribute("data-rail-item") !== null,
      ).map((element) => element.getAttribute("data-rail-item"));
      expect(items).toEqual([
        "model",
        "analyze-tree",
        "analyze-catalog",
        "jobs",
        "diagnostics",
        "errors",
      ]);

      const treeButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "analyze-tree",
        "analyze-tree rail item",
      );
      const catalogButton = findElement(
        container,
        (element) => element.getAttribute("data-rail-item") === "analyze-catalog",
        "analyze-catalog rail item",
      );
      expect(treeButton.getAttribute("data-rail-tone")).toBe("mauve");
      expect(catalogButton.getAttribute("data-rail-tone")).toBe("mauve");
      expect(treeButton.getAttribute("aria-label")).toBe("Analyze Tree");
      expect(catalogButton.getAttribute("aria-label")).toBe("Add Analysis");

      await act(async () => {
        catalogButton.click();
      });
      expect(analyzeShellState.getSnapshot().leftDrawerView).toBe("analyze-catalog");
      expect(catalogButton.getAttribute("data-active")).toBe("true");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

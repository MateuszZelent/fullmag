import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { analysisContextStore } from "@/kernel/analysis";
import { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import { KernelContext } from "@/kernel/KernelContext";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { LayoutController } from "@/kernel/layout/LayoutController";
import { workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import { readWorkspaceLocation } from "@/kernel/layout/workspaceLocation";
import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
  TestElement,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { SelectionController } from "@/kernel/selection/SelectionController";
import type { KernelApi } from "@/kernel/types";

import { ObjectVisualizationController } from "@/kernel/visualization/ObjectVisualizationController";
import {
  RIBBON_ANALYSIS_SHOW_CHART_AND_FIELD_COMMAND,
  RIBBON_ANALYSIS_SHOW_CHART_COMMAND,
  RIBBON_ANALYSIS_SHOW_FIELD_COMMAND,
  RIBBON_COMMANDS,
} from "./ribbonCommands";
import RibbonModule from "./RibbonModule";

const RIBBON_TOOLBAR_ITEM_SELECTOR =
  'button[data-ribbon-toolbar-item="true"]:not(:disabled), .fm-ribbon-action-shell[data-disabled-reason]';

function installRibbonToolbarQuerySelectorAll(): () => void {
  const prototype = TestElement.prototype;
  const previous = Object.getOwnPropertyDescriptor(prototype, "querySelectorAll");
  Object.defineProperty(prototype, "querySelectorAll", {
    configurable: true,
    value(this: TestElement, selector: string) {
      if (selector !== RIBBON_TOOLBAR_ITEM_SELECTOR) {
        return [] as unknown as NodeListOf<Element>;
      }
      return findElements(
        this,
        (element) =>
          element !== this &&
          ((element.tagName === "BUTTON" &&
            element.getAttribute("data-ribbon-toolbar-item") === "true" &&
            !element.disabled) ||
            ((element.getAttribute("class") ?? "")
              .split(/\s+/)
              .includes("fm-ribbon-action-shell") &&
              element.hasAttribute("data-disabled-reason"))),
      ) as unknown as NodeListOf<Element>;
    },
  });

  return () => {
    if (previous) {
      Object.defineProperty(prototype, "querySelectorAll", previous);
    } else {
      Reflect.deleteProperty(prototype, "querySelectorAll");
    }
  };
}

vi.mock(
  "@/kernel/resources/geometryLifecycleResources",
  async (importOriginal) => {
    const actual = await importOriginal<
      typeof import("@/kernel/resources/geometryLifecycleResources")
    >();
    const loading = { data: null, status: "loading" } as never;
    return {
      ...actual,
      useFdmMultilayerLayoutResource: () => loading,
      useGeometryCapabilitiesResource: () => loading,
      useGeometryValidationResource: () => loading,
      useMeshBuildCurrent: () => loading,
      useMeshBuildLatestSuccessful: () => loading,
      useMeshCapabilitiesResource: () => loading,
      useMeshSemanticsResource: () => loading,
      useMeshSharedDomainManifestResource: () => loading,
      useMeshSummaryResource: () => loading,
      useSceneResource: () => loading,
    };
  },
);

vi.mock("@/kernel/resources/studyRuntimeResources", async (importOriginal) => {
  const actual = await importOriginal<
    typeof import("@/kernel/resources/studyRuntimeResources")
  >();
  const loading = { data: null, status: "loading" } as never;
  return {
    ...actual,
    useCommandQueueResource: () => loading,
    useCommandDetailResource: () => loading,
    useCheckpointCatalogResource: () => loading,
    useFieldCatalogResource: () => loading,
    useQuantityCatalogResource: () => loading,
    useModelReadinessResource: () => loading,
    useSolverStatusResource: () => loading,
    useStageExecutionResource: () => loading,
  };
});

vi.mock(
  "@/kernel/resources/useSessionStatus",
  async (importOriginal) => {
    const actual = await importOriginal<
      typeof import("@/kernel/resources/useSessionStatus")
    >();
    return { ...actual, useSessionStatusSelector: <T,>() => null as T };
  },
);

vi.mock(
  "@/kernel/visualization/AnalysisFieldOverlayController",
  async (importOriginal) => {
    const actual = await importOriginal<
      typeof import("@/kernel/visualization/AnalysisFieldOverlayController")
    >();
    return { ...actual, useAnalysisFieldOverlay: () => null };
  },
);

vi.mock(
  "@/kernel/visualization/useObjectVisualization",
  async (importOriginal) => {
    const actual = await importOriginal<
      typeof import("@/kernel/visualization/useObjectVisualization")
    >();
    return {
      ...actual,
      useObjectVisualizationController: () => new ObjectVisualizationController(),
      useObjectVisualizationSelector: <T,>(
        selector: (snapshot: typeof actual.EMPTY_OBJECT_VISUALIZATION_SNAPSHOT) => T,
      ) => selector(actual.EMPTY_OBJECT_VISUALIZATION_SNAPSHOT),
    };
  },
);

vi.mock(
  "@/kernel/visualization/useVisualizationStateResource",
  async (importOriginal) => {
    const actual = await importOriginal<
      typeof import("@/kernel/visualization/useVisualizationStateResource")
    >();
    return {
      ...actual,
      useVisualizationStateResource: () =>
        ({ data: null, status: "loading" }) as never,
    };
  },
);

describe("RibbonModule layout-driven active actions", () => {
  it("refreshes Chart, 3D, and Chart + 3D highlights when viewport composition changes", async () => {
    const dom = installSimulationPreparationTestDom();
    const restoreToolbarQuerySelectorAll =
      installRibbonToolbarQuerySelectorAll();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);

    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.setActiveTab("results");
    const selection = new SelectionController(bus);
    selection.set(
      {
        kind: "results.dispersion.k_sampling",
        label: "Dispersion k sampling",
        nodeId: "results:dispersion:k_sampling",
        ref: null,
      },
      "ribbon-layout-test",
    );

    const commands = new CommandRegistry();
    const analysisViewCommandIds = new Set([
      RIBBON_ANALYSIS_SHOW_CHART_COMMAND,
      RIBBON_ANALYSIS_SHOW_FIELD_COMMAND,
      RIBBON_ANALYSIS_SHOW_CHART_AND_FIELD_COMMAND,
    ]);
    for (const command of RIBBON_COMMANDS) {
      if (analysisViewCommandIds.has(command.id)) commands.register(command);
    }

    const kernel = {
      api: { visualization: {} },
      analysisFieldOverlay: {},
      bus,
      commands,
      layout,
      objectMoveTool: {
        getSnapshot: () => null,
        subscribe: () => () => undefined,
      },
      resources: {},
      selection,
      visualization: {},
    } as unknown as KernelApi;
    const root = createRoot(container as unknown as Element);
    const renderRibbon = () => (
      <KernelContext.Provider value={kernel}>
        <RibbonModule
          config={{}}
          kernel={kernel}
          moduleId="ribbon"
          setConfig={() => undefined}
          slotId="ribbon"
        />
      </KernelContext.Provider>
    );
    const activeState = (actionId: string) =>
      findElement(
        container,
        (element) => element.getAttribute("data-action-id") === actionId,
        `${actionId} ribbon action`,
      ).getAttribute("data-active");

    try {
      analysisContextStore.reset();
      await act(async () => root.render(renderRibbon()));
      // Live 3D viewport is active — Analyze Studio layout buttons remain inactive (Live vs Analyze isolation).
      expect([
        activeState("analysis-show-chart"),
        activeState("analysis-show-field"),
        activeState("analysis-show-chart-and-field"),
      ]).toEqual(["false", "false", "false"]);

      await act(async () => {
        layout.setActiveViewportMainModule("analysis-plots");
        analysisContextStore.setViewSurface("charts");
        analysisContextStore.setSplitMode("solo");
      });
      expect([
        activeState("analysis-show-chart"),
        activeState("analysis-show-field"),
        activeState("analysis-show-chart-and-field"),
      ]).toEqual(["true", "false", "false"]);

      await act(async () => {
        analysisContextStore.setViewSurface("analyze-3d");
        analysisContextStore.setSplitMode("solo");
      });
      expect([
        activeState("analysis-show-chart"),
        activeState("analysis-show-field"),
        activeState("analysis-show-chart-and-field"),
      ]).toEqual(["false", "true", "false"]);

      await act(async () => {
        analysisContextStore.setViewSurface("charts");
        analysisContextStore.setSplitMode("split-3d");
      });
      expect([
        activeState("analysis-show-chart"),
        activeState("analysis-show-field"),
        activeState("analysis-show-chart-and-field"),
      ]).toEqual(["false", "false", "true"]);
    } finally {
      analysisContextStore.reset();
      await act(async () => root.unmount());
      restoreToolbarQuerySelectorAll();
      dom.restore();
    }
  });

  it("renders exactly ONE Target selector (in the top tab bar) with zero duplicate Target groups across View, Geometry, Materials, Physics, and Mesh", async () => {
    const dom = installSimulationPreparationTestDom();
    const restoreToolbarQuerySelectorAll =
      installRibbonToolbarQuerySelectorAll();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);

    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const selection = new SelectionController(bus);
    selection.set(
      {
        kind: "object.root",
        label: "BottomLayer",
        nodeId: "model:object:BottomLayer",
        objectId: "BottomLayer",
        ref: {
          kind: "object.root",
          nodeId: "model:object:BottomLayer",
          objectId: "BottomLayer",
          objectRole: "magnet",
          type: "scene-object",
          visualizationTargetId: "object:BottomLayer",
        },
      },
      "ribbon-layout-test",
    );

    const commands = new CommandRegistry();
    for (const command of RIBBON_COMMANDS) {
      commands.register(command);
    }

    const kernel = {
      api: { visualization: {} },
      analysisFieldOverlay: {},
      bus,
      commands,
      layout,
      objectMoveTool: {
        getSnapshot: () => null,
        subscribe: () => () => undefined,
      },
      resources: {},
      selection,
      visualization: new ObjectVisualizationController(),
    } as unknown as KernelApi;
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () =>
        root.render(
          <KernelContext.Provider value={kernel}>
            <RibbonModule
              config={{}}
              kernel={kernel}
              moduleId="ribbon"
              setConfig={() => undefined}
              slotId="ribbon"
            />
          </KernelContext.Provider>,
        ),
      );

      for (const nonTargetTab of ["home", "study", "results"] as const) {
        await act(async () => layout.setActiveTab(nonTargetTab));
        const hiddenTargetBars = findElements(
          container,
          (element) => element.getAttribute("data-ribbon-target-bar") === "true",
        );
        expect(hiddenTargetBars).toHaveLength(0);
      }

      for (const tabId of ["view", "geometry", "materials", "physics", "mesh"] as const) {
        await act(async () => layout.setActiveTab(tabId));

        const tabbar = findElement(
          container,
          (element) =>
            (element.getAttribute("class") ?? "").split(/\s+/).includes("fm-ribbon__tabbar"),
          "ribbon tabbar",
        );
        const targetBars = findElements(
          container,
          (element) => element.getAttribute("data-ribbon-target-bar") === "true",
        );
        expect(targetBars).toHaveLength(1);
        expect(
          findElements(
            tabbar,
            (element) => element.getAttribute("data-ribbon-target-bar") === "true",
          ),
        ).toHaveLength(1);
        expect(targetBars[0]?.textContent).not.toContain("Target:");
        expect(targetBars[0]?.textContent).toContain("BottomLayer");
        expect(targetBars[0]?.getAttribute("data-target-kind")).toBe("object");

        const duplicateTargetGroups = findElements(container, (element) =>
          (element.getAttribute("data-group-id") ?? "").endsWith("-target-context"),
        );
        expect(duplicateTargetGroups).toHaveLength(0);

        const duplicateTargetActions = findElements(container, (element) => {
          const actionId = element.getAttribute("data-action-id") ?? "";
          return (
            element.getAttribute("data-context-selector") === "true" ||
            actionId.endsWith("-target-selector") ||
            actionId === "mesh-scope-selector" ||
            actionId === "view-target-airbox-shortcut"
          );
        });
        expect(duplicateTargetActions).toHaveLength(0);

        if (tabId === "view") {
          const displayGroup = findElement(
            container,
            (element) => element.getAttribute("data-group-id") === "view-global-display",
            "Display group",
          );
          const vizButtons = findElements(
            displayGroup,
            (element) =>
              element.getAttribute("data-action-id") === "view-open-target-inspector",
          );
          expect(vizButtons).toHaveLength(1);
          expect(vizButtons[0]?.textContent).toContain("Object Viz");
        }
      }

      await act(async () => {
        layout.setActiveTab("geometry");
        selection.set(
          {
            kind: "object.root",
            label: "TopLayer",
            nodeId: "model:object:TopLayer",
            objectId: "TopLayer",
            ref: {
              kind: "object.root",
              nodeId: "model:object:TopLayer",
              objectId: "TopLayer",
              objectRole: "magnet",
              type: "scene-object",
              visualizationTargetId: "object:TopLayer",
            },
            selectedObjectIds: ["TopLayer", "BottomLayer"],
          },
          "ribbon-layout-test",
        );
      });

      const multiTargetBars = findElements(
        container,
        (element) => element.getAttribute("data-ribbon-target-bar") === "true",
      );
      expect(multiTargetBars).toHaveLength(1);
      expect(multiTargetBars[0]?.getAttribute("data-target-kind")).toBe("multi");
      expect(multiTargetBars[0]?.textContent).toContain("TopLayer · BottomLayer");
    } finally {
      await act(async () => root.unmount());
      restoreToolbarQuerySelectorAll();
      dom.restore();
    }
  });

  it("opens Explorer Results tab when clicking the Results ribbon tab", async () => {
    const dom = installSimulationPreparationTestDom();
    const restoreToolbarQuerySelectorAll =
      installRibbonToolbarQuerySelectorAll();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);

    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.setActiveTab("geometry");
    layout.setPanelVisible("left", false);
    analyzeShellState.setLeftDrawerView("module");

    const activateTabSpy = vi.fn();
    const commands = new CommandRegistry();
    commands.register({
      category: "navigation",
      id: "explorer.activate-tab",
      run: (context) => {
        activateTabSpy(context.input);
        return { status: "completed" };
      },
      scope: "workspace",
      title: "Activate Explorer tab",
    });

    const selection = new SelectionController(bus);
    const kernel = {
      api: { visualization: {} },
      analysisFieldOverlay: {},
      bus,
      commands,
      layout,
      objectMoveTool: {
        getSnapshot: () => null,
        subscribe: () => () => undefined,
      },
      resources: {},
      selection,
      visualization: {},
    } as unknown as KernelApi;
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <RibbonModule
              config={{}}
              kernel={kernel}
              moduleId="ribbon"
              setConfig={() => undefined}
              slotId="ribbon"
            />
          </KernelContext.Provider>,
        );
      });

      const resultsTab = findElement(
        container,
        (element) => element.getAttribute("id") === "fm-ribbon-tab-results",
        "Results ribbon tab",
      );
      await act(async () => {
        resultsTab.click();
      });

      expect(layout.get().activeModuleTab).toBe("results");
      expect(layout.get().panelVisible.left).toBe(true);
      expect(analyzeShellState.getSnapshot().leftDrawerView).toBe("explorer");
      expect(activateTabSpy).toHaveBeenCalledWith({ tab: "results" });
    } finally {
      analyzeShellState.setLeftDrawerView("explorer");
      await act(async () => root.unmount());
      restoreToolbarQuerySelectorAll();
      dom.restore();
    }
  });

  it("activates the selection contextual tab in live-session Analyze Runs after clicking Results", async () => {
    const dom = installSimulationPreparationTestDom();
    const restoreToolbarQuerySelectorAll =
      installRibbonToolbarQuerySelectorAll();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);

    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.setActiveViewportMainModule("analysis-plots");
    const selection = new SelectionController(bus);
    const commands = new CommandRegistry();
    const kernel = {
      api: { visualization: {} },
      analysisFieldOverlay: {},
      bus,
      commands,
      layout,
      objectMoveTool: {
        getSnapshot: () => null,
        subscribe: () => () => undefined,
      },
      resources: {},
      selection,
      visualization: {},
    } as unknown as KernelApi;
    const root = createRoot(container as unknown as Element);

    try {
      analysisContextStore.reset();
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <RibbonModule
              config={{}}
              kernel={kernel}
              moduleId="ribbon"
              setConfig={() => undefined}
              slotId="ribbon"
            />
          </KernelContext.Provider>,
        );
      });

      const resultsTab = findElement(
        container,
        (element) => element.getAttribute("id") === "fm-ribbon-tab-results",
        "Results ribbon tab",
      );
      await act(async () => {
        resultsTab.click();
      });

      await act(async () => {
        selection.set(
          {
            kind: "results.resonance.modal.mode",
            label: "Mode 3",
            nodeId: "results:run:r1:resonance:stage:s1:modal_eigen:modes:modal:mode-3",
            ref: null,
          },
          "ribbon-layout-test",
        );
      });

      const contextTab = findElement(
        container,
        (element) => element.getAttribute("id") === "fm-ribbon-tab-analysis-context",
        "Analysis contextual ribbon tab",
      );
      expect(contextTab.getAttribute("data-contextual")).toBe("true");
      expect(contextTab.getAttribute("aria-selected")).toBe("true");
      expect(contextTab.textContent?.trim()).toBe("FMR & Resonance");
      const nav = workspaceNavigation(kernel);
      await act(async () => { resultsTab.click(); });
      expect(contextTab.getAttribute("aria-selected")).toBe("false");
      const moduleId = nav.getSnapshot().ribbonBaseFor;
      expect(moduleId).toBeTruthy();
      await act(async () => { contextTab.click(); });
      expect(nav.getSnapshot().ribbonBaseFor).toBeNull();
      expect(contextTab.getAttribute("aria-selected")).toBe("true");
      const target = readWorkspaceLocation("/session/A~disk/analyze", "?context=results&ribbonBaseFor=" + moduleId);
      await act(async () => {
        nav.restore("A", target);
        nav.finishExplorer(nav.getSnapshot().restore!.id, target.explorer);
      });
      expect(resultsTab.getAttribute("aria-selected")).toBe("true");
    } finally {
      analysisContextStore.reset();
      await act(async () => root.unmount());
      restoreToolbarQuerySelectorAll();
      dom.restore();
    }
  });
});

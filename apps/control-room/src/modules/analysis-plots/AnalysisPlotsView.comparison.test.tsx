import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import {
  CORE_ANALYZE_MODULE_MANIFESTS,
  createAnalysisContextStore,
  createAnalyzeModuleRegistry,
  type AnalyzeModulePlugin,
} from "@/kernel/analysis";
import {
  findElements,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";

import { AnalysisPlotsView } from "./AnalysisPlotsView";

vi.mock("@/shared/ui/Resizable", () => {
  const Container = ({
    children,
    className,
    id,
  }: {
    children?: ReactNode;
    className?: string;
    id?: string;
  }) => (
    <div className={className} id={id}>
      {children}
    </div>
  );
  return {
    ResizablePanelGroup: Container,
    ResizablePanel: Container,
    ResizableHandle: () => <div data-testid="resize-handle" />,
  };
});

const kernel = {
  bus: { emit: vi.fn(), on: () => () => {} },
} as unknown as KernelApi;

describe("AnalysisPlotsView comparison layout delegation", () => {
  it("delegates Run A vs Run B comparison layout to AnalyzeStudioHost", async () => {
    const store = createAnalysisContextStore({
      activeModuleId: "analysis.runs",
      activeSource: {
        kind: "saved-run",
        id: "saved-run:run-a",
        runId: "run-a",
        label: "Run A",
      },
      compareSource: {
        kind: "saved-run",
        id: "saved-run:run-b",
        runId: "run-b",
        label: "Run B",
      },
      splitMode: "compare",
    });
    const baseManifest = CORE_ANALYZE_MODULE_MANIFESTS.find(
      (m) => m.id === "analysis.runs",
    )!;
    const plugin: AnalyzeModulePlugin = {
      id: baseManifest.id,
      label: baseManifest.label,
      icon: baseManifest.icon,
      order: baseManifest.order,
      acceptsSources: baseManifest.acceptsSources,
      acceptsDatasetKinds: baseManifest.acceptsDatasetKinds,
      supportsBatchFolder: baseManifest.supportsBatchFolder,
      spatialCapabilities: baseManifest.spatialCapabilities,
      CenterWorkspace: ({ moduleId, splitMode, viewSurface }) => (
        <div
          data-module-id={moduleId}
          data-split-mode={splitMode}
          data-testid="analyze-compare-view"
          data-view-surface={viewSurface}
        >
          Compare {store.get().activeSource?.label} vs{" "}
          {store.get().compareSource?.label}
        </div>
      ),
      LeftPanel: () => <div />,
      RightToolPanels: [],
      commands: [],
    };
    const registry = createAnalyzeModuleRegistry([
      {
        ...baseManifest,
        load: async () => ({ default: plugin }),
      },
    ]);
    await registry.loadPlugin("analysis.runs");

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <AnalysisPlotsView
            kernel={kernel}
            registry={registry}
            store={store}
          />,
        );
      });
      const compareViews = findElements(
        container,
        (el) => el.getAttribute("data-testid") === "analyze-compare-view",
      );
      expect(compareViews).toHaveLength(1);
      expect(compareViews[0]?.getAttribute("data-split-mode")).toBe("compare");
      expect(compareViews[0]?.getAttribute("data-module-id")).toBe("analysis.runs");
      expect(container.textContent).toContain("Compare Run A vs Run B");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

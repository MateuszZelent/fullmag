// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import {
  createAnalysisContextStore,
  createAnalyzeWorkspaceStore,
  projectSolverResults,
} from "@/kernel/analysis";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { SelectionController } from "@/kernel/selection/SelectionController";
import type { KernelApi } from "@/kernel/types";

import { analysisWorkspaceStore } from "@/kernel/workspace/analysisWorkspace";
import { AnalyzeStudioHost } from "./AnalyzeStudioHost";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The Inspector browser fixture exercises the actual plots and requests for all five leaves.
vi.mock("./LiveSessionAnalysisWorkbench", () => ({
  LiveSessionAnalysisWorkbench: () => <div data-testid="live-result-chart" />,
}));

it("routes explicit Results without a scene and keeps the selected Studio stage in charge", async () => {
  const selection = new SelectionController(new EventBus<KernelEventMap>());
  const workspace = createAnalyzeWorkspaceStore();
  const kernel = {
    analysisContext: createAnalysisContextStore(),
    analyzeWorkspace: workspace,
    selection,
    api: {},
  } as unknown as KernelApi;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const chart = () => container.querySelector('[data-testid="live-result-chart"]');
  const sections = () => container.querySelectorAll("[data-analyze-entry-section]");
  analyzeShellState.resetForTests();

  try {
    await act(async () => {
      root.render(
        <KernelContext.Provider value={kernel}>
          <AnalyzeStudioHost kernel={kernel} />
        </KernelContext.Provider>,
      );
    });
    expect(sections()).toHaveLength(3);
    await act(async () => {
      analyzeShellState.setLeftDrawerView("explorer");
      selection.set({ kind: "results.root", nodeId: "results:run:r1" }, "explorer");
    });
    expect(sections()).toHaveLength(3);
    expect(chart()).toBeNull();

    await act(async () => {
      selection.set({
        kind: "results.resonance.modal.mode",
        nodeId: "results:run:r1:resonance:mode",
      }, "explorer");
    });
    await act(async () => vi.dynamicImportSettled());
    expect(chart()).not.toBeNull();
    expect(sections()).toHaveLength(0);
    expect(workspace.get().instances).toHaveLength(0);

    const chartId = "resonance-fmr:fixture";
    const nodeId = "analysis:charts:fixture";
    const point = {
      kind: "analysis.chart-point", nodeId,
      ref: {
        type: "analysis-chart-point", chartId, nodeId, kind: "analysis.chart-point",
        tableId: "fixture", rowIndex: 0, seriesId: "mx", quantity: "mx", x: 1, y: 1,
      },
    } as const;
    await act(async () => {
      analysisWorkspaceStore.setActiveSurface("resonance-fmr");
      analysisWorkspaceStore.setFocusedChartId(chartId);
    });
    const mounted = chart();
    await act(async () => selection.set(point, "analysis-plots"));
    expect(chart()).toBe(mounted);
    await act(async () => selection.set({
      kind: "analysis.chart", nodeId,
      ref: { chartId, type: "analysis-chart", nodeId, kind: "analysis.chart", tableId: "fixture" },
    }, "inspector"));
    expect(chart()).toBe(mounted);
    await act(async () => selection.set(point, "transport-footer"));
    expect(chart()).toBeNull();
    await act(async () => selection.set({
      kind: "results.resonance.modal.mode", nodeId: "results:run:r1:resonance:mode",
    }, "explorer"));
    expect(chart()).not.toBeNull();

    // Reopening the tree returns to the chooser even if the last Explorer selection persists.
    await act(async () => analyzeShellState.setLeftDrawerView("analyze-tree"));
    expect(chart()).toBeNull();
    expect(sections()).toHaveLength(3);

    const [stage] = projectSolverResults({
      study: {
        study_pipeline: {
          version: "study_pipeline.v3",
          nodes: [{
            id: "llg",
            node_kind: "primitive",
            stage_kind: "run",
            enabled: true,
            payload: { duration_s: 1e-9 },
          }],
        },
      },
      sources: [],
      sourceInspections: {},
    });
    await act(async () => {
      workspace.setSolverResults([stage!]);
      workspace.select({ kind: "solver-result", sourceId: stage!.sourceId, stageId: "llg" });
      analyzeShellState.setLeftDrawerView("explorer");
      selection.set({
        kind: "results.resonance.driven.peaks",
        nodeId: "results:run:r1:resonance:peaks",
      }, "explorer");
    });
    expect(chart()).toBeNull();
    expect(container.querySelector('[data-solver-stage-id="llg"]')).not.toBeNull();
    expect(workspace.get().instances).toHaveLength(0);
  } finally {
    await act(async () => root.unmount());
    container.remove();
    analysisWorkspaceStore.reset();
    analyzeShellState.resetForTests();
  }
});

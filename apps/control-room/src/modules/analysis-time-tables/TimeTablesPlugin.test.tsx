// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { AnalysisContextStore } from "@/kernel/analysis";

import { TimeTablesCenterWorkspace } from "./components/TimeTablesCenterWorkspace";
import { TimeTablesLeftPanel } from "./components/TimeTablesLeftPanel";
import { TIME_TABLES_RIGHT_TOOL_PANELS } from "./components/TimeTablesRightToolPanels";
import {
  createSyntheticDemoTimeTable,
  getTimeTablesViewStore,
} from "./timeTablesModel";

vi.mock("@/shared/charts/ScientificEChart", async () => {
  const actual = await vi.importActual<typeof import("@/shared/charts/ScientificEChart")>(
    "@/shared/charts/ScientificEChart",
  );
  return {
    ...actual,
    ScientificEChart: ({ ariaLabel }: { ariaLabel?: string }) => (
      <div data-testid="mock-scientific-echart" aria-label={ariaLabel} />
    ),
  };
});

describe("Time & Tables Analyze Studio plugin", () => {
  const cleanups: (() => void)[] = [];

  afterEach(() => {
    while (cleanups.length > 0) {
      cleanups.pop()?.();
    }
    document.body.innerHTML = "";
  });

  function mount(element: React.ReactElement) {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(element);
    });
    cleanups.push(() => {
      act(() => {
        root.unmount();
      });
      container.remove();
    });
    return container;
  }

  it("renders empty state and loads Demo LLG Precession with m(t), data table preview, and frame slider", async () => {
    const store = new AnalysisContextStore();
    const viewStore = getTimeTablesViewStore(store);

    const centerEl = mount(
      <TimeTablesCenterWorkspace
        moduleId="analysis.time-tables"
        splitMode="solo"
        store={store}
        viewStore={viewStore}
        viewSurface="charts"
      />,
    );
    const leftEl = mount(
      <TimeTablesLeftPanel
        moduleId="analysis.time-tables"
        store={store}
        viewStore={viewStore}
      />,
    );

    expect(centerEl.textContent).toContain("Time & Tables — Magnetization & Scalar Plots");

    const demoBtn = Array.from(centerEl.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Load Demo LLG Precession"),
    );
    expect(demoBtn).toBeDefined();

    await act(async () => {
      demoBtn!.click();
      await Promise.resolve();
    });

    // Chart, summary strip, presets, and spatial frame slider become active.
    expect(centerEl.querySelector('[data-testid="mock-scientific-echart"]')).not.toBeNull();
    expect(centerEl.textContent).toContain("Demo LLG Precession");
    expect(leftEl.querySelector('input[type="range"]')).not.toBeNull();
    expect(store.getSnapshot().activeResultFieldRef).not.toBeNull();

    // Switch preset to Energies and toggle Data Table preview.
    const energiesBtn = Array.from(leftEl.querySelectorAll("button")).find(
      (btn) => btn.textContent?.trim() === "Energies",
    );
    expect(energiesBtn).toBeDefined();
    await act(async () => {
      energiesBtn!.click();
      await Promise.resolve();
    });
    expect(viewStore.get().yColumnIds).toContain("e_total");

    const dataTableBtn = Array.from(centerEl.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Data Table"),
    );
    expect(dataTableBtn).toBeDefined();
    await act(async () => {
      dataTableBtn!.click();
      await Promise.resolve();
    });
    const tableRegion = centerEl.querySelector('div[role="region"][tabindex="0"]');
    expect(tableRegion).not.toBeNull();
    expect(tableRegion?.querySelector("table")).not.toBeNull();
  });

  it("renders all 3 right tool panels (Plot Options, Spatial Frame, Statistics) with live stats", () => {
    const store = new AnalysisContextStore();
    const viewStore = getTimeTablesViewStore(store);
    const demo = createSyntheticDemoTimeTable();
    viewStore.setSnapshot({
      availableTables: [],
      activeTable: demo.table,
      overlays: [],
      trajectory: demo.trajectory,
      activeFrame: demo.initialFrame,
    });

    expect(TIME_TABLES_RIGHT_TOOL_PANELS.map((p) => p.id)).toEqual([
      "plot-options",
      "spatial-frame",
      "series-stats",
    ]);

    const PlotOptions = TIME_TABLES_RIGHT_TOOL_PANELS[0]!.Component as React.ComponentType<{
      moduleId: "analysis.time-tables";
      store?: AnalysisContextStore;
    }>;
    const SpatialFrame = TIME_TABLES_RIGHT_TOOL_PANELS[1]!.Component as React.ComponentType<{
      moduleId: "analysis.time-tables";
      store?: AnalysisContextStore;
    }>;
    const StatsPanel = TIME_TABLES_RIGHT_TOOL_PANELS[2]!.Component as React.ComponentType<{
      moduleId: "analysis.time-tables";
      store?: AnalysisContextStore;
    }>;

    const el = mount(
      <div>
        <PlotOptions moduleId="analysis.time-tables" store={store} />
        <SpatialFrame moduleId="analysis.time-tables" store={store} />
        <StatsPanel moduleId="analysis.time-tables" store={store} />
      </div>,
    );

    expect(el.textContent).toContain("Plot & Transform");
    expect(el.textContent).toContain("Spatial Frame");
    expect(el.textContent).toContain("Series Statistics");
    expect(el.textContent).toContain("24 × 24 × 1");
  });
});

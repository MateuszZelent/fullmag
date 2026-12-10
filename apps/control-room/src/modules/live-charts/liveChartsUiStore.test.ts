import { init } from "echarts";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  chartRenderModelToEChartsOption,
  createChartRendererOwner,
  type ChartRenderModel,
} from "@/shared/analysis-charts/chartRenderer";
import { chartSeriesRenderModel } from "@/shared/analysis-charts/interactiveChartModel";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

import {
  applyLiveChartTransforms,
  buildOverviewPaneSlices,
  buildParametricXYSeries,
} from "./components/LiveChartSurface.model";
import {
  getPaneUiState,
  liveChartsPublishedStore,
  liveChartsUiStore,
  resetLiveChartsUiStoreForTests,
} from "./liveChartsUiStore";

function makeSeries(
  id: string,
  columnId: string,
  unit: string,
  points: readonly { rowIndex: number; x: number; y: number }[],
  xUnit = "s",
): ChartSeries {
  return {
    id,
    columnId,
    label: columnId,
    quantity: columnId,
    unit,
    xUnit,
    points: [...points],
    source: { kind: "data.table.rows", resourceKey: "data.table:default", tableId: "default" },
    status: "ready",
  };
}

afterEach(() => {
  resetLiveChartsUiStoreForTests();
});

describe("liveChartsUiStore Wave 1 studio state", () => {
  it("initializes studio defaults and auto-includes dt in grid layout unless explicitly toggled", () => {
    const initial = liveChartsUiStore.getSnapshot();
    expect(initial.selectedPaneId).toBe("mag");
    expect(initial.paneOrder).toEqual(["mag", "energy", "conv", "dt"]);
    expect(initial.visiblePaneIds).toEqual(["mag", "energy", "conv"]);
    expect(initial.paneSpans).toEqual({ mag: 2 });
    expect(initial.gridCols).toBe(2);
    expect(initial.toolMode).toBe("select");
    expect(initial.leftTab).toBe("explorer");
    expect(initial.rightTool).toBe("inspector");
    expect(initial.rightToolActive).toBe(true);
    expect(initial.leftDrawerMode).toBe("live-charts");

    // Switching to grid auto-includes dt
    liveChartsUiStore.setLayoutMode("grid");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).toEqual([
      "mag",
      "energy",
      "conv",
      "dt",
    ]);

    // Switching back to hero hides dt again when not explicitly toggled
    liveChartsUiStore.setLayoutMode("hero");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).toEqual([
      "mag",
      "energy",
      "conv",
    ]);

    // Explicitly toggling dt locks user preference across layout switches
    liveChartsUiStore.togglePaneVisible("dt");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).toEqual([
      "mag",
      "energy",
      "conv",
      "dt",
    ]);
    liveChartsUiStore.setLayoutMode("hero");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).toContain("dt");

    liveChartsUiStore.togglePaneVisible("dt");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).not.toContain("dt");
    liveChartsUiStore.setLayoutMode("grid");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).not.toContain("dt");
  });

  it("supports custom pane creation, duplication, styling, updates, and removal", () => {
    const customId = liveChartsUiStore.addCustomPane(["mz", "b_ext"], "SOT Switching");
    expect(customId).toBe("custom:p5");

    const afterAdd = liveChartsUiStore.getSnapshot();
    expect(afterAdd.selectedPaneId).toBe(customId);
    expect(afterAdd.paneOrder).toContain(customId);
    expect(afterAdd.visiblePaneIds).toContain(customId);
    expect(getPaneUiState(afterAdd, customId)).toMatchObject({
      title: "SOT Switching",
      customSeriesIds: ["mz", "b_ext"],
    });

    liveChartsUiStore.setPaneSeriesStyle(customId, "mz", {
      colorName: "peach",
      mode: "area",
      dash: "dash",
      width: 2.5,
    });
    liveChartsUiStore.updatePaneById(customId, () => ({
      y1Auto: false,
      y1Domain: [1, -1],
      referenceLine: { enabled: true, value: 0.5, label: "Half switch" },
    }));
    expect(getPaneUiState(liveChartsUiStore.getSnapshot(), customId)).toMatchObject({
      y1Auto: false,
      y1Domain: [-1, 1],
      referenceLine: { enabled: true, value: 0.5, label: "Half switch" },
      seriesStyles: {
        mz: { colorName: "peach", mode: "area", dash: "dash", width: 2.5 },
      },
    });

    // Duplicate built-in pane preserves sourcePaneKey and deep-clones settings
    const dupMag = liveChartsUiStore.duplicatePane("mag");
    expect(dupMag).toBe("custom:p6");
    const dupState = getPaneUiState(liveChartsUiStore.getSnapshot(), dupMag!);
    expect(dupState.title).toBe("Magnetization (Copy)");
    expect(dupState.sourcePaneKey).toBe("mag");

    // Reset all axes also resets custom panes
    liveChartsUiStore.resetAllAxes();
    expect(getPaneUiState(liveChartsUiStore.getSnapshot(), customId).y1Auto).toBe(true);
    expect(liveChartsUiStore.getSnapshot().customPanes[customId]?.y1Domain).toBeNull();

    // Reset pane defaults restores transforms and axes
    liveChartsUiStore.resetPaneDefaults(customId);
    expect(getPaneUiState(liveChartsUiStore.getSnapshot(), customId).referenceLine?.enabled).toBe(
      false,
    );

    // Removing a custom pane cleans up order, visibility, spans, and selection
    liveChartsUiStore.removeCustomPane(customId);
    expect(liveChartsUiStore.getSnapshot().customPanes[customId]).toBeUndefined();
    expect(liveChartsUiStore.getSnapshot().paneOrder).not.toContain(customId);
    // Built-in panes cannot be removed
    liveChartsUiStore.removeCustomPane("mag");
    expect(liveChartsUiStore.getSnapshot().paneOrder).toContain("mag");
  });

  it("handles 4-zone channel drops with unit mismatch Twin Y protection", () => {
    // Same unit drop on y1 keeps series on Y1
    liveChartsUiStore.dropChannelOnPane("mag", "mz_fl", "1", ["1"], "y1");
    let mag = liveChartsUiStore.getSnapshot().panes.mag;
    expect(mag.customSeriesIds).toContain("mz_fl");
    expect(mag.twinY).toBe(false);
    expect(mag.rightSeriesIds).not.toContain("mz_fl");

    // Incompatible unit drop on y1 automatically activates Twin Y and assigns to Y2
    liveChartsUiStore.dropChannelOnPane("mag", "b_ext", "T", ["1"], "y1");
    mag = liveChartsUiStore.getSnapshot().panes.mag;
    expect(mag.customSeriesIds).toContain("b_ext");
    expect(mag.twinY).toBe(true);
    expect(mag.rightSeriesIds).toContain("b_ext");

    // Explicit y2 drop enables Twin Y and assigns series to rightSeriesIds
    liveChartsUiStore.dropChannelOnPane("energy", "mx", "1", ["J"], "y2");
    const energy = liveChartsUiStore.getSnapshot().panes.energy;
    expect(energy.twinY).toBe(true);
    expect(energy.rightSeriesIds).toContain("mx");

    // x1 drop switches pane to parametric X-Y mode
    liveChartsUiStore.dropChannelOnPane("mag", "b_ext", "T", ["1"], "x1");
    mag = liveChartsUiStore.getSnapshot().panes.mag;
    expect(mag.xAxisMode).toBe("param");
    expect(mag.xParamSeriesId).toBe("b_ext");

    // x2 drop activates Twin X top axis
    liveChartsUiStore.dropChannelOnPane("mag", "step", "1", ["1"], "x2");
    mag = liveChartsUiStore.getSnapshot().panes.mag;
    expect(mag.twinX).toBe(true);
    expect(mag.x2Mode).toBe("step");
  });

  it("manages layout presets, split layout, tools, drawers, and drag state", () => {
    liveChartsUiStore.setSplitLayout("left", "energy");
    expect(liveChartsUiStore.getSnapshot()).toMatchObject({
      layoutMode: "split-left",
      splitPrimaryPaneId: "energy",
      selectedPaneId: "energy",
    });

    liveChartsUiStore.setPaneSpan("energy", 2);
    expect(liveChartsUiStore.getSnapshot().layoutMode).toBe("grid");
    expect(liveChartsUiStore.getSnapshot().paneSpans.energy).toBe(2);

    liveChartsUiStore.applyStudioPreset("phase");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).toEqual(["mag", "energy"]);
    expect(liveChartsUiStore.getSnapshot().panes.mag.xAxisMode).toBe("param");
    expect(liveChartsUiStore.getSnapshot().panes.energy.transforms?.baselineDelta).toBe(true);

    liveChartsUiStore.applyStudioPreset("all4");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).toEqual([
      "mag",
      "energy",
      "conv",
      "dt",
    ]);
    expect(liveChartsUiStore.getSnapshot().layoutMode).toBe("grid");

    liveChartsUiStore.applyStudioPreset("hero");
    expect(liveChartsUiStore.getSnapshot().layoutMode).toBe("hero");
    expect(liveChartsUiStore.getSnapshot().visiblePaneIds).toEqual([
      "mag",
      "energy",
      "conv",
    ]);
    expect(liveChartsUiStore.getSnapshot().paneSpans).toEqual({ mag: 2 });

    liveChartsUiStore.setToolMode("delta");
    expect(liveChartsUiStore.getSnapshot().deltaEnabled).toBe(true);
    liveChartsUiStore.toggleDeltaEnabled();
    expect(liveChartsUiStore.getSnapshot().deltaEnabled).toBe(false);
    expect(liveChartsUiStore.getSnapshot().toolMode).toBe("select");

    liveChartsUiStore.setLeftTab("entries");
    liveChartsUiStore.setRightTool("measure");
    liveChartsUiStore.setRightToolActive(false);
    liveChartsUiStore.setLeftDrawerMode("explorer");
    liveChartsUiStore.setDraggingChannelId("mz");
    liveChartsUiStore.setDraggingPaneId("energy");
    expect(liveChartsUiStore.getSnapshot()).toMatchObject({
      leftTab: "entries",
      rightTool: "measure",
      rightToolActive: false,
      leftDrawerMode: "explorer",
      draggingChannelId: "mz",
      draggingPaneId: "energy",
    });
  });

  it("commits snap targets via applySnapCommit and deduplicates published telemetry snapshots", () => {
    liveChartsUiStore.applySnapCommit("conv", {
      kind: "hero-top",
      tone: "edge",
      rect: { left: 6, top: 6, width: 988, height: 289 },
      title: "Pin to Top · Hero 2×1",
      subtitle: "Full width",
    });
    expect(liveChartsUiStore.getSnapshot().paneOrder[0]).toBe("conv");
    expect(liveChartsUiStore.getSnapshot().paneSpans).toEqual({ conv: 2 });

    const listener = vi.fn();
    const unsub = liveChartsPublishedStore.subscribe(listener);
    const baseSnapshot = {
      ...liveChartsPublishedStore.getSnapshot(),
      mounted: true,
      totalRows: 1200,
      tableId: "default",
      tableRevision: 4,
      decimation: "minmax_lttb",
      tMaxSI: 5e-9,
      sparklinesBySeriesId: { mz: [0.1, 0.5, 0.9] },
      recentRows: [{ step: 10, tSI: 5e-9, values: { mz: 0.9 } }],
      xAxisOptions: [{ id: "t", label: "Time (s)" }],
      rangeMode: "follow",
    };
    liveChartsUiStore.publishSnapshot(baseSnapshot);
    liveChartsUiStore.publishSnapshot({ ...baseSnapshot });
    expect(listener).toHaveBeenCalledTimes(1);

    liveChartsUiStore.publishSnapshot({ ...baseSnapshot, totalRows: 1205 });
    expect(listener).toHaveBeenCalledTimes(2);
    unsub();
  });
});

describe("LiveChartSurface.model transforms, parametric XY, and overview slices", () => {
  it("applies baseline delta, EMA smoothing, finite-difference derivative, and normalization cleanly", () => {
    const raw = makeSeries("s1", "e_total", "J", [
      { rowIndex: 0, x: 0, y: 10 },
      { rowIndex: 1, x: 2, y: 14 },
      { rowIndex: 2, x: 4, y: 22 },
      { rowIndex: 3, x: 6, y: 26 },
    ]);

    const baseline = applyLiveChartTransforms([raw], {
      baselineDelta: true,
      derivative: false,
      normalize: false,
      emaWindow: 0,
    });
    expect(baseline[0]!.points.map((p) => p.y)).toEqual([0, 4, 12, 16]);
    expect(baseline[0]!.unit).toBe("J");

    const deriv = applyLiveChartTransforms([raw], {
      baselineDelta: false,
      derivative: true,
      normalize: false,
      emaWindow: 0,
    });
    // Central difference: (14-10)/2=2, (22-10)/4=3, (26-14)/4=3, (26-22)/2=2
    expect(deriv[0]!.points.map((p) => p.y)).toEqual([2, 3, 3, 2]);
    expect(deriv[0]!.unit).toBe("J/s");

    const normalized = applyLiveChartTransforms([raw], {
      baselineDelta: false,
      derivative: false,
      normalize: true,
      emaWindow: 0,
    });
    expect(normalized[0]!.points.at(-1)?.y).toBeCloseTo(1, 6);
    expect(normalized[0]!.unit).toBe("1");

    const smoothed = applyLiveChartTransforms([raw], {
      baselineDelta: false,
      derivative: false,
      normalize: false,
      emaWindow: 5,
    });
    // alpha = 2 / 6 = 1/3; [10, 11.3333..., 14.8888..., 18.5925...]
    expect(smoothed[0]!.points[0]!.y).toBeCloseTo(10, 6);
    expect(smoothed[0]!.points[1]!.y).toBeCloseTo(10 + 4 / 3, 6);
    expect(smoothed[0]!.points[3]!.y).toBeLessThan(26);
  });

  it("aligns series into parametric X-Y coordinates and updates xUnit", () => {
    const mz = makeSeries("mz", "mz", "1", [
      { rowIndex: 1, x: 1e-9, y: -0.9 },
      { rowIndex: 2, x: 2e-9, y: 0.1 },
      { rowIndex: 3, x: 3e-9, y: 0.95 },
    ]);
    const bExt = makeSeries("b_ext", "b_ext", "T", [
      { rowIndex: 1, x: 1e-9, y: -0.05 },
      { rowIndex: 2, x: 2e-9, y: 0.0 },
      { rowIndex: 3, x: 3e-9, y: 0.05 },
    ]);

    const parametric = buildParametricXYSeries([mz], bExt);
    expect(parametric[0]!.xUnit).toBe("T");
    expect(parametric[0]!.points.map((p) => [p.x, p.y])).toEqual([
      [-0.05, -0.9],
      [0.0, 0.1],
      [0.05, 0.95],
    ]);
  });

  it("builds overview slices respecting custom paneOrder, visiblePaneIds, paneSpans, and customPanes while staying backward-compatible", () => {
    const allSeries = [
      makeSeries("data:mz", "mz", "1", [{ rowIndex: 0, x: 0, y: 0.9 }]),
      makeSeries("data:e_total", "e_total", "J", [{ rowIndex: 0, x: 0, y: -1e-18 }]),
      makeSeries("data:max_torque_Apm", "max_torque_Apm", "A/m", [{ rowIndex: 0, x: 0, y: 100 }]),
      makeSeries("data:dt", "dt", "s", [{ rowIndex: 0, x: 0, y: 1e-13 }]),
    ];

    // Minimal legacy call
    const legacyHero = buildOverviewPaneSlices({
      allSeries,
      focusedPaneId: null,
      hiddenSeriesIds: [],
      layoutMode: "hero",
      xAxisLabel: "Time",
    });
    expect(legacyHero.map((s) => s.paneKey)).toEqual(["mag", "energy", "conv"]);
    expect(legacyHero[0]!.hero).toBe(true);

    // Extended studio call with reordered custom pane and custom span
    const customId = liveChartsUiStore.addCustomPane(["data:mz", "data:e_total"], "Hybrid");
    const ui = liveChartsUiStore.getSnapshot();
    const studioSlices = buildOverviewPaneSlices({
      allSeries,
      focusedPaneId: ui.focusedPaneId,
      focusedWindowId: ui.focusedWindowId,
      hiddenSeriesIds: ui.overviewHiddenSeriesIds,
      layoutMode: "grid",
      xAxisLabel: "Time",
      paneOrder: [customId, "energy", "mag"],
      visiblePaneIds: [customId, "energy"],
      paneSpans: { [customId]: 2, energy: 1 },
      panes: ui.panes,
      customPanes: ui.customPanes,
    });
    expect(studioSlices.map((s) => s.windowId)).toEqual([customId, "energy"]);
    expect(studioSlices[0]!.isCustom).toBe(true);
    expect(studioSlices[0]!.span).toBe(2);
    expect(studioSlices[0]!.allSeries).toHaveLength(2);
  });
});

describe("shared analysis-charts Wave 1 optional renderer features", () => {
  it("renders twinXAxis top xAxis[1], per-series style overrides, referenceLine markLine, and gridStyle", () => {
    const s1 = makeSeries("mz", "mz", "1", [
      { rowIndex: 0, x: 0, y: -0.8 },
      { rowIndex: 1, x: 5e-9, y: 0.9 },
    ]);
    const s2 = makeSeries("mx", "mx", "1", [
      { rowIndex: 0, x: 0, y: 0.1 },
      { rowIndex: 1, x: 5e-9, y: 0.2 },
    ]);

    const renderModel: ChartRenderModel = chartSeriesRenderModel(
      [s1, s2],
      [s1, s2],
      {
        ariaLabel: "Studio test chart",
        chartId: "studio-test",
        presentationCopy: { empty: "Empty", error: "Error", loading: "Loading" },
        provenance: {
          dataRevision: 1,
          decimation: "minmax_lttb",
          query: "Studio",
          resourceKey: "data.table:default",
        },
      },
      "Time [s]",
      "ready",
      { kind: "ready", revision: 1 },
      {
        twinXAxis: { label: "Step", unit: "1", min: 0, max: 500 },
        referenceLine: { value: 0.5, label: "Switch" },
        gridStyle: "full",
        seriesStyles: {
          mz: { colorName: "mauve", mode: "area", dash: "dash", width: 2.5 },
          mx: { mode: "markers", dash: "dot", width: 1.5 },
        },
      },
    );

    const option = chartRenderModelToEChartsOption(renderModel);
    expect(Array.isArray(option.xAxis)).toBe(true);
    const xAxes = option.xAxis as Array<Record<string, unknown>>;
    expect(xAxes).toHaveLength(2);
    expect(xAxes[0]).toMatchObject({ splitLine: { show: true } });
    expect(xAxes[1]).toMatchObject({ position: "top", min: 0, max: 500, name: "Step" });

    const renderedSeries = option.series as Array<Record<string, unknown>>;
    expect(renderedSeries[0]).toMatchObject({
      lineStyle: expect.objectContaining({ type: "dashed", width: 2.5 }),
      areaStyle: expect.anything(),
    });
    expect(renderedSeries[1]).toMatchObject({
      lineStyle: expect.objectContaining({ type: "dotted", width: 1.5 }),
      showSymbol: true,
      symbolSize: 5,
    });
    const markLines = (renderedSeries[0]?.markLine as { data: Array<Record<string, unknown>> })
      ?.data;
    expect(markLines).toEqual(
      expect.arrayContaining([expect.objectContaining({ yAxis: 0.5 })]),
    );

    // gridStyle: "none" hides both X and Y splitLines
    const noGridOption = chartRenderModelToEChartsOption({
      ...renderModel,
      twinXAxis: null,
      gridStyle: "none",
    });
    expect(noGridOption.xAxis).toMatchObject({ splitLine: { show: false } });
    expect((noGridOption.yAxis as Array<Record<string, unknown>>)[0]).toMatchObject({
      splitLine: { show: false },
    });

    // Real ECharts SSR render succeeds cleanly with Twin X on and off
    const chart = init(null, undefined, { height: 280, renderer: "svg", ssr: true, width: 520 });
    const owner = createChartRendererOwner({ init: () => chart });
    try {
      owner.mount({} as HTMLElement);
      owner.update(renderModel);
      owner.update({ ...renderModel, twinXAxis: null });
      const currentXAxes = (chart.getOption() as { xAxis: unknown[] }).xAxis;
      expect(currentXAxes).toHaveLength(1);
    } finally {
      owner.dispose();
    }
  });
});

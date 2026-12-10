import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
  TestElement,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { InteractiveChartSurfaceProps } from "@/shared/analysis-charts/InteractiveChartSurface";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

import {
  getPaneUiState,
  liveChartsUiStore,
  resetLiveChartsUiStoreForTests,
} from "../liveChartsUiStore";
import type { LiveChartsViewProps } from "../liveChartsViewTypes";
import { LiveChartControls } from "./LiveChartControls";
import { LiveChartSnapOverlay } from "./LiveChartSnapOverlay";
import { LiveChartSurface } from "./LiveChartSurface";
import type { LiveChartSnapKind } from "./liveChartsSnapLayout";

const capturedChartProps = vi.hoisted(
  () => new Map<string, InteractiveChartSurfaceProps>(),
);

vi.mock("@/shared/analysis-charts/InteractiveChartSurface", () => ({
  InteractiveChartSurface: (props: InteractiveChartSurfaceProps) => {
    capturedChartProps.set(props.surface.chartId, props);
    return <div data-mock-chart-id={props.surface.chartId} />;
  },
}));

// The synthetic test document has no native range input; move cursors through their actual store.
vi.mock("@/shared/ui/Slider", () => ({ Slider: () => null }));

vi.mock("./LiveChartMinimapBrush", () => ({
  LiveChartMinimapBrush: () => <div data-testid="live-chart-minimap-mock" />,
}));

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
    source: {
      kind: "data.table.rows",
      resourceKey: "data.table:default",
      tableId: "default",
    },
    status: "ready",
  };
}

function makeOverviewSeries(): ChartSeries[] {
  return [
    makeSeries("data:mz", "mz", "1", [
      { rowIndex: 0, x: 0, y: 0.9 },
      { rowIndex: 1, x: 1e-9, y: 0.1 },
      { rowIndex: 2, x: 2e-9, y: -0.9 },
    ]),
    makeSeries("data:mx", "mx", "1", [
      { rowIndex: 0, x: 0, y: 0.05 },
      { rowIndex: 1, x: 1e-9, y: 0.5 },
      { rowIndex: 2, x: 2e-9, y: 0.02 },
    ]),
    makeSeries("data:e_total", "e_total", "J", [
      { rowIndex: 0, x: 0, y: -1e-17 },
      { rowIndex: 1, x: 1e-9, y: -8e-18 },
      { rowIndex: 2, x: 2e-9, y: -1.2e-17 },
    ]),
    makeSeries("data:max_torque_apm", "max_torque_apm", "A/m", [
      { rowIndex: 0, x: 0, y: 800 },
      { rowIndex: 1, x: 1e-9, y: 120 },
      { rowIndex: 2, x: 2e-9, y: 5 },
    ]),
    makeSeries("data:dt", "dt", "s", [
      { rowIndex: 0, x: 0, y: 2e-13 },
      { rowIndex: 1, x: 1e-9, y: 1e-13 },
      { rowIndex: 2, x: 2e-9, y: 4e-13 },
    ]),
    makeSeries("data:b_ext", "b_ext", "T", [
      { rowIndex: 0, x: 0, y: -0.02 },
      { rowIndex: 1, x: 1e-9, y: 0.0 },
      { rowIndex: 2, x: 2e-9, y: 0.02 },
    ]),
  ];
}

function createDragEvent(
  type: string,
  options: {
    clientX?: number;
    clientY?: number;
    relatedTarget?: TestElement | null;
    transferText?: string;
  } = {},
): TestEvent & {
  clientX: number;
  clientY: number;
  relatedTarget: TestElement | null;
  dataTransfer: {
    effectAllowed: string;
    dropEffect: string;
    setData: ReturnType<typeof vi.fn>;
    getData: () => string;
  };
} {
  let stored = options.transferText ?? "";
  const setData = vi.fn((_format: string, value: string) => {
    stored = value;
  });
  const event = new TestEvent(type, { bubbles: true }) as TestEvent & {
    clientX: number;
    clientY: number;
    relatedTarget: TestElement | null;
    dataTransfer: {
      effectAllowed: string;
      dropEffect: string;
      setData: ReturnType<typeof vi.fn>;
      getData: () => string;
    };
  };
  event.clientX = options.clientX ?? 0;
  event.clientY = options.clientY ?? 0;
  event.relatedTarget = options.relatedTarget ?? null;
  event.dataTransfer = {
    effectAllowed: "all",
    dropEffect: "none",
    setData,
    getData: () => stored,
  };
  return event;
}

function setElementRect(
  el: TestElement,
  rect: { left: number; top: number; width: number; height: number },
): void {
  el.getBoundingClientRect = () => ({
    left: rect.left,
    top: rect.top,
    width: rect.width,
    height: rect.height,
    right: rect.left + rect.width,
    bottom: rect.top + rect.height,
    x: rect.left,
    y: rect.top,
    toJSON: () => ({}),
  });
}

afterEach(() => {
  capturedChartProps.clear();
  resetLiveChartsUiStoreForTests();
});

describe("LiveChartSnapOverlay", () => {
  it("renders nothing when no pane is being dragged", () => {
    const html = renderToStaticMarkup(
      <LiveChartSnapOverlay activeSnap={null} draggingPaneId={null} />,
    );
    expect(html).toBe("");
  });

  it("renders all magnetic beacons, 4 corner brackets, and wireframe SVG glyphs for all 14 snap kinds", () => {
    const allKinds: readonly LiveChartSnapKind[] = [
      "corner-tl",
      "corner-tr",
      "corner-bl",
      "corner-br",
      "hero-top",
      "fullscreen",
      "split-left",
      "split-right",
      "hero-bottom",
      "card-left",
      "card-right",
      "card-top",
      "card-bottom",
      "card-swap",
    ];

    for (const kind of allKinds) {
      const tone = kind.startsWith("card-") ? "card" : "edge";
      const html = renderToStaticMarkup(
        <LiveChartSnapOverlay
          activeSnap={{
            kind,
            tone,
            rect: { left: 10, top: 20, width: 400, height: 300 },
            title: `Preview ${kind}`,
            subtitle: `Sub ${kind}`,
          }}
          draggingPaneId="mag"
        />,
      );
      expect(html).toContain('data-testid="live-chart-snap-guides"');
      expect(html).toContain('data-testid="live-chart-snap-ghost"');
      expect(html).toContain('data-visible="true"');
      expect(html).toContain(`data-tone="${tone}"`);
      expect(html).toContain(`data-snap-kind="${kind}"`);
      expect(html).toContain(`Preview ${kind}`);
      expect(html).toContain("<svg");
      expect(html).toContain("<rect");
      if (kind === "card-swap") {
        expect(html).toContain("<path");
      } else if (!kind.startsWith("card-")) {
        expect(html).toContain(`data-snap-chip="${kind}"`);
      }
    }
  });
});

describe("LiveChartSurface macOS Sequoia snap tiling, 4-zone channel DnD, and glass pane interactions", () => {
  it("handles full-header drag, single-container live snap preview, zero-flicker internal dragleave, and drop commit into 50/50 split-left", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as HTMLElement);
    const allSeries = makeOverviewSeries();

    try {
      await act(async () => {
        root.render(
          <LiveChartSurface
            fitRequest={0}
            overviewSeries={allSeries}
            presentation={{ kind: "ready", revision: 1 }}
            selectedSeriesIds={allSeries.map((s) => s.id)}
            series={allSeries}
            title="Overview"
            xAxisId="t"
            xAxisLabel="Time"
            onChartSelected={() => undefined}
            onExport={() => undefined}
            onPointSelected={() => undefined}
            onRangeSelected={() => undefined}
            onRequestedExportHandled={() => undefined}
            onSeriesChange={() => undefined}
          />,
        );
      });

      const stage = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "live-chart-stage",
        "chart stage",
      );
      setElementRect(stage, { left: 100, top: 80, width: 1000, height: 600 });

      const convPane = findElement(
        container,
        (el) => el.getAttribute("data-pane-id") === "conv",
        "conv pane",
      );
      const convHeader = findElement(
        convPane,
        (el) => (el.getAttribute("class") ?? "").includes("fm-lc-pane__hdr"),
        "conv header",
      );

      // Dragging starting on a header button is ignored (prevented)
      const hideBtn = findElement(
        convPane,
        (el) => el.getAttribute("aria-label") === "Hide Convergence window",
        "hide button",
      );
      const btnDragStart = createDragEvent("dragstart");
      await act(async () => {
        hideBtn.dispatchEvent(btnDragStart);
      });
      expect(btnDragStart.defaultPrevented).toBe(true);
      expect(liveChartsUiStore.getSnapshot().draggingPaneId).toBeNull();

      // Dragging the header starts pane tiling mode and shows snap guides
      const dragStart = createDragEvent("dragstart");
      await act(async () => {
        convHeader.dispatchEvent(dragStart);
      });
      expect(liveChartsUiStore.getSnapshot().draggingPaneId).toBe("conv");
      expect(stage.getAttribute("data-dnd-mode")).toBe("pane");
      expect(
        findElements(
          container,
          (el) => el.getAttribute("data-testid") === "live-chart-snap-guides",
        ),
      ).toHaveLength(1);

      // Drag over left edge of stage -> activates split-left snap preview ghost
      const dragOverLeft = createDragEvent("dragover", {
        clientX: 120,
        clientY: 360,
      });
      await act(async () => {
        stage.dispatchEvent(dragOverLeft);
      });
      expect(dragOverLeft.defaultPrevented).toBe(true);
      const ghost = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "live-chart-snap-ghost",
        "snap ghost",
      );
      expect(ghost.getAttribute("data-visible")).toBe("true");
      expect(ghost.getAttribute("data-snap-kind")).toBe("split-left");
      const leftChip = findElement(
        container,
        (el) => el.getAttribute("data-snap-chip") === "split-left",
        "split-left chip",
      );
      expect(leftChip.getAttribute("data-active")).toBe("true");

      // Internal dragleave (relatedTarget inside stage) must NOT clear the snap preview
      const internalLeave = createDragEvent("dragleave", {
        relatedTarget: convPane,
      });
      await act(async () => {
        stage.dispatchEvent(internalLeave);
      });
      expect(ghost.getAttribute("data-visible")).toBe("true");

      // A drop in an empty area may follow the last dragover over the left edge.
      // Its own coordinates decide the commit even when no intervening dragover fired.
      await act(async () => {
        stage.dispatchEvent(createDragEvent("drop", { clientX: 550, clientY: 375 }));
      });
      expect(liveChartsUiStore.getSnapshot().layoutMode).toBe("hero");
      await act(async () => {
        convHeader.dispatchEvent(createDragEvent("dragstart"));
      });

      // Drop commits split-left layout with conv as primary and renders inline gridTemplateRows
      const dropEvent = createDragEvent("drop", {
        clientX: 120,
        clientY: 360,
      });
      await act(async () => {
        stage.dispatchEvent(dropEvent);
      });
      expect(liveChartsUiStore.getSnapshot().draggingPaneId).toBeNull();
      expect(liveChartsUiStore.getSnapshot().layoutMode).toBe("split-left");
      expect(liveChartsUiStore.getSnapshot().splitPrimaryPaneId).toBe("conv");

      const grid = findElement(
        container,
        (el) => (el.getAttribute("class") ?? "").includes("fm-lc-grid"),
        "chart grid",
      );
      expect(grid.getAttribute("data-mode")).toBe("split-left");
      expect(grid.style.gridTemplateRows).toBe("repeat(2, minmax(175px, 1fr))");
      expect(convPane.getAttribute("data-split-primary")).toBe("true");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("supports 4-zone channel DnD (y1 unit-mismatch auto Twin Y, y2, x1 parametric X-Y, x2 Twin X2) and bottom new-window drop banner", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as HTMLElement);
    const allSeries = makeOverviewSeries();

    try {
      await act(async () => {
        root.render(
          <LiveChartSurface
            fitRequest={0}
            overviewSeries={allSeries}
            presentation={{ kind: "ready", revision: 1 }}
            selectedSeriesIds={allSeries.map((s) => s.id)}
            series={allSeries}
            title="Overview"
            xAxisId="t"
            xAxisLabel="Time"
            onChartSelected={() => undefined}
            onExport={() => undefined}
            onPointSelected={() => undefined}
            onRangeSelected={() => undefined}
            onRequestedExportHandled={() => undefined}
            onSeriesChange={() => undefined}
          />,
        );
      });

      // Initially no drop overlay or bottom new-window banner
      expect(
        findElements(
          container,
          (el) => el.getAttribute("data-testid") === "live-chart-new-pane-drop",
        ),
      ).toHaveLength(0);

      // Start dragging an external field channel (unit "T") onto mag (unit "1") y1 zone -> auto Twin Y!
      await act(async () => {
        liveChartsUiStore.setDraggingChannelId("data:b_ext");
      });

      const magOverlay = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "live-chart-drop-overlay-mag",
        "mag drop overlay",
      );
      const y1Zone = findElement(
        magOverlay,
        (el) => el.getAttribute("data-zone") === "y1",
        "y1 zone",
      );
      await act(async () => {
        y1Zone.dispatchEvent(createDragEvent("dragover"));
      });
      expect(y1Zone.getAttribute("data-active")).toBe("true");

      await act(async () => {
        y1Zone.dispatchEvent(createDragEvent("drop", { transferText: "data:b_ext" }));
      });
      expect(liveChartsUiStore.getSnapshot().draggingChannelId).toBeNull();
      expect(liveChartsUiStore.getSnapshot().panes.mag.twinY).toBe(true);
      expect(liveChartsUiStore.getSnapshot().panes.mag.rightSeriesIds).toContain(
        "data:b_ext",
      );

      // Drop b_ext onto x1 zone of mag -> parametric X-Y mode
      await act(async () => {
        liveChartsUiStore.setDraggingChannelId("data:b_ext");
      });
      const x1Zone = findElement(
        container,
        (el) =>
          el.getAttribute("data-zone") === "x1" &&
          el.closest('[data-testid="live-chart-drop-overlay-mag"]') !== null,
        "x1 zone",
      );
      await act(async () => {
        x1Zone.dispatchEvent(createDragEvent("drop", { transferText: "data:b_ext" }));
      });
      expect(liveChartsUiStore.getSnapshot().panes.mag.xAxisMode).toBe("param");
      expect(liveChartsUiStore.getSnapshot().panes.mag.xParamSeriesId).toBe(
        "data:b_ext",
      );

      await act(async () => {
        liveChartsUiStore.setRightTool("measure");
        liveChartsUiStore.toggleDeltaEnabled();
        liveChartsUiStore.selectPane("energy");
      });
      const measured = liveChartsUiStore.getPaneMeasurement();
      expect(measured?.paneId).toBe("energy");
      expect(measured?.bySeriesId["data:e_total"]?.unit).toBe("J");
      await act(async () => { liveChartsUiStore.selectPane("mag"); });
      // The parametric pane has no global time cursors.
      expect(liveChartsUiStore.getPaneMeasurement()).toBeNull();

      // Drop step onto x2 zone of energy -> Twin X2
      await act(async () => {
        liveChartsUiStore.setDraggingChannelId("step");
      });
      const x2Zone = findElement(
        container,
        (el) =>
          el.getAttribute("data-zone") === "x2" &&
          el.closest('[data-testid="live-chart-drop-overlay-energy"]') !== null,
        "x2 zone",
      );
      await act(async () => {
        x2Zone.dispatchEvent(createDragEvent("drop", { transferText: "step" }));
      });
      expect(liveChartsUiStore.getSnapshot().panes.energy.twinX).toBe(true);
      expect(liveChartsUiStore.getSnapshot().panes.energy.x2Mode).toBe("step");

      // Drop channel onto bottom "+ Drop channel here to create a new separate chart window" banner
      await act(async () => {
        liveChartsUiStore.setDraggingChannelId("data:b_ext");
      });
      const newPaneDrop = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "live-chart-new-pane-drop",
        "new pane drop banner",
      );
      await act(async () => {
        newPaneDrop.dispatchEvent(createDragEvent("dragover"));
      });
      expect(newPaneDrop.getAttribute("data-active")).toBe("true");
      await act(async () => {
        newPaneDrop.dispatchEvent(
          createDragEvent("drop", { transferText: "data:b_ext" }),
        );
      });
      const customIds = Object.keys(liveChartsUiStore.getSnapshot().customPanes);
      expect(customIds).toHaveLength(1);
      const createdId = customIds[0] as `custom:${string}`;
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), createdId).customSeriesIds).toEqual([
        "data:b_ext",
      ]);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("wires transforms, parametric X-Y, Twin X, referenceLine, gridStyle, and seriesStyles into InteractiveChartSurface and isolates legend clicks from card selection", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as HTMLElement);
    const allSeries = makeOverviewSeries();
    const onChartSelected = vi.fn();
    const onRangeSelected = vi.fn();

    liveChartsUiStore.updatePaneById("mag", () => ({
      xAxisMode: "param",
      xParamSeriesId: "data:b_ext",
      twinX: true,
      x2Mode: "step",
      transforms: {
        baselineDelta: true,
        derivative: false,
        normalize: false,
        emaWindow: 0,
      },
      referenceLine: { enabled: true, value: 0, label: "Zero switch" },
      gridStyle: "full",
      seriesStyles: {
        "data:mz": { colorName: "mauve", mode: "area", dash: "dash", width: 2.5 },
      },
    }));

    try {
      await act(async () => {
        root.render(
          <LiveChartSurface
            fitRequest={0}
            overviewSeries={allSeries}
            presentation={{ kind: "ready", revision: 1 }}
            selectedSeriesIds={allSeries.map((s) => s.id)}
            series={allSeries}
            title="Overview"
            xAxisId="t"
            xAxisLabel="Time"
            onChartSelected={onChartSelected}
            onExport={() => undefined}
            onPointSelected={() => undefined}
            onRangeSelected={onRangeSelected}
            onRequestedExportHandled={() => undefined}
            onSeriesChange={() => undefined}
          />,
        );
      });

      const magProps = capturedChartProps.get("live-charts:overview:mag:Time");
      expect(magProps).toBeDefined();
      // Baseline delta shifted y0=0.9 -> first point y=0; parametric X aligned with b_ext (-0.02, 0, 0.02)
      const mzRendered = magProps!.series.find((s) => s.id === "data:mz");
      expect(mzRendered?.points.map((p) => p.x)).toEqual([-0.02, 0, 0.02]);
      expect(mzRendered?.points[0]?.y).toBeCloseTo(0, 6);
      expect(magProps!.xAxisLabel).toContain("b_ext");
      // No recorded step channel in this fixture; local row ordinals cannot label the top axis.
      expect(magProps!.twinXAxis).toBeNull();
      expect(magProps!.syncGroupId).toBeUndefined();
      expect(magProps!.initialRange).toBeNull();
      await act(async () => { magProps!.onRangeSelected?.(-0.02, 0.02); });
      expect(onRangeSelected).not.toHaveBeenCalled();
      expect(liveChartsUiStore.getSnapshot().xDomain).toBeNull();
      expect(magProps!.referenceLine).toEqual({ value: 0, label: "Zero switch" });
      expect(magProps!.gridStyle).toBe("full");
      expect(magProps!.seriesStyles).toEqual({
        "data:mz": { colorName: "mauve", mode: "area", dash: "dash", width: 2.5 },
      });

      // Active mode badges appear on the card header
      const magPane = findElement(
        container,
        (el) => el.getAttribute("data-pane-id") === "mag",
        "mag pane",
      );
      expect(magPane.textContent).not.toContain("Twin X");
      expect(magPane.textContent).toContain("Δy₀");

      // Clicking a legend chip toggles series visibility WITHOUT calling onChartSelected (LC-02)
      const mxChip = findElement(
        magPane,
        (el) => el.getAttribute("aria-label")?.startsWith("mx,") ?? false,
        "mx legend chip",
      );
      await act(async () => {
        mxChip.click();
      });
      expect(onChartSelected).not.toHaveBeenCalled();

      // Clicking the card header/body selects the pane and notifies onChartSelected
      const energyPane = findElement(
        container,
        (el) => el.getAttribute("data-pane-id") === "energy",
        "energy pane",
      );
      await act(async () => {
        energyPane.click();
      });
      expect(liveChartsUiStore.getSnapshot().selectedPaneId).toBe("energy");
      expect(onChartSelected).toHaveBeenCalledTimes(1);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

describe("LiveChartControls floating glass pill toolbar", () => {
  it("switches interaction tools, active-pane axes (t/step/X-Y, Twin Y, Twin X, Log Y), and grid columns immediately", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as HTMLElement);
    const onXAxisChange = vi.fn();
    const allSeries = makeOverviewSeries();

    const controlsProps: LiveChartsViewProps = {
      descriptorId: "magnetization",
      fitRequest: 0,
      isFollowing: true,
      onChartSelected: () => undefined,
      onDescriptorChange: () => undefined,
      onExport: () => undefined,
      onFit: () => undefined,
      onPointSelected: () => undefined,
      onRangeChange: () => undefined,
      onRangeSelected: () => undefined,
      onRequestedExportHandled: () => undefined,
      onSeriesChange: () => undefined,
      onToggleFollow: () => undefined,
      onXAxisChange,
      overviewSeries: allSeries,
      presentation: { kind: "ready", revision: 1 },
      range: { mode: "follow" },
      selectedSeriesIds: allSeries.map((s) => s.id),
      series: allSeries,
      title: "Overview",
      xAxisId: "t",
      xAxisLabel: "Time",
      xAxisOptions: [
        { id: "t", label: "Time (s)" },
        { id: "step", label: "Step" },
      ],
    };

    try {
      await act(async () => {
        root.render(<LiveChartControls {...controlsProps} />);
      });

      const toolbar = findElement(
        container,
        (el) => el.getAttribute("role") === "toolbar",
        "floating toolbar",
      );
      expect(toolbar.getAttribute("class")).toContain("fm-lc-float-toolbar");

      // Group 1: Box Zoom & Delta A/B
      const zoomBtn = findElement(
        toolbar,
        (el) => el.getAttribute("data-tool") === "zoom",
        "zoom tool",
      );
      await act(async () => zoomBtn.click());
      expect(liveChartsUiStore.getSnapshot().toolMode).toBe("zoom");

      const deltaBtn = findElement(
        toolbar,
        (el) => el.getAttribute("data-tool") === "delta",
        "delta tool",
      );
      await act(async () => deltaBtn.click());
      expect(liveChartsUiStore.getSnapshot().deltaEnabled).toBe(true);
      expect(liveChartsUiStore.getSnapshot().toolMode).toBe("delta");

      // Group 2: Active-pane X-axis switcher (step -> syncs onXAxisChange, X-Y -> parametric)
      const stepBtn = findElement(
        toolbar,
        (el) => el.getAttribute("data-x-mode") === "step",
        "step axis",
      );
      await act(async () => stepBtn.click());
      expect(liveChartsUiStore.getSnapshot().panes.mag.xAxisMode).toBe("step");
      expect(onXAxisChange).toHaveBeenCalledWith("step");

      const xyBtn = findElement(
        toolbar,
        (el) => el.getAttribute("data-x-mode") === "param",
        "X-Y axis",
      );
      await act(async () => xyBtn.click());
      expect(liveChartsUiStore.getSnapshot().panes.mag.xAxisMode).toBe("param");
      expect(liveChartsUiStore.getSnapshot().panes.mag.xParamSeriesId).toBe(
        "data:b_ext",
      );

      // Twin Y, Twin X, Log Y toggles act immediately on selectedPaneId ("mag")
      const twinYBtn = findElement(
        toolbar,
        (el) => el.getAttribute("data-axis-toggle") === "twinY",
        "Twin Y toggle",
      );
      const twinXBtn = findElement(
        toolbar,
        (el) => el.getAttribute("data-axis-toggle") === "twinX",
        "Twin X toggle",
      );
      const logYBtn = findElement(
        toolbar,
        (el) => el.getAttribute("data-axis-toggle") === "logY",
        "Log Y toggle",
      );
      await act(async () => {
        twinYBtn.click();
        twinXBtn.click();
        logYBtn.click();
      });
      expect(liveChartsUiStore.getSnapshot().panes.mag.twinY).toBe(true);
      expect(liveChartsUiStore.getSnapshot().panes.mag.twinX).toBe(true);
      expect(liveChartsUiStore.getSnapshot().panes.mag.yScale).toBe("log");

      // Group 3: 3-column grid switcher + Windows trigger count badge
      const col3Btn = findElement(
        toolbar,
        (el) => el.getAttribute("data-grid-cols") === "3",
        "3 col button",
      );
      await act(async () => col3Btn.click());
      expect(liveChartsUiStore.getSnapshot().layoutMode).toBe("grid");
      expect(liveChartsUiStore.getSnapshot().gridCols).toBe(3);

      const winTrigger = findElement(
        toolbar,
        (el) => el.getAttribute("data-testid") === "live-charts-windows-trigger",
        "windows popover trigger",
      );
      expect(winTrigger.textContent).toContain("Windows 4/4");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

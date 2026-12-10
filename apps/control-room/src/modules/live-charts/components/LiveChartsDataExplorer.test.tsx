import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";

import {
  liveChartsPublishedStore,
  liveChartsUiStore,
  resetLiveChartsUiStoreForTests,
  type LiveChartsPublishedSnapshot,
} from "../liveChartsUiStore";
import { LiveChartsDataExplorer } from "./LiveChartsDataExplorer";

function makePublishedSnapshot(
  overrides: Partial<LiveChartsPublishedSnapshot> = {},
): LiveChartsPublishedSnapshot {
  return {
    ...liveChartsPublishedStore.getSnapshot(),
    mounted: true,
    descriptorId: "magnetization",
    xAxisId: "t",
    isFollowing: true,
    pausedNewCount: 0,
    totalRows: 14820,
    tableId: "default",
    tableRevision: 412,
    decimation: "minmax_lttb",
    tMaxSI: 7.65e-9,
    items: [
      {
        id: "data.table:default:t:mz",
        columnKey: "mz",
        label: "Magnetization Z",
        latestValue: "0.942",
        unit: "1",
        colorIndex: 0,
        colorName: "blue",
        group: "Magnetization",
        paneKey: "mag",
      },
      {
        id: "data.table:default:t:mx",
        columnKey: "mx",
        label: "Magnetization X",
        latestValue: "0.118",
        unit: "1",
        colorIndex: 5,
        colorName: "peach",
        group: "Magnetization",
        paneKey: "mag",
      },
      {
        id: "data.table:default:t:e_total",
        columnKey: "e_total",
        label: "Total Energy",
        latestValue: "-14.2",
        unit: "J",
        colorIndex: 0,
        colorName: "blue",
        group: "Energies",
        paneKey: "energy",
      },
      {
        id: "data.table:default:t:max_torque_apm",
        columnKey: "max_torque_apm",
        label: "Max Torque",
        latestValue: "4.18",
        unit: "A/m",
        colorIndex: 6,
        colorName: "teal",
        group: "Convergence & Solver",
        paneKey: "conv",
      },
    ],
    selectedSeriesIds: [
      "data.table:default:t:mz",
      "data.table:default:t:mx",
      "data.table:default:t:e_total",
      "data.table:default:t:max_torque_apm",
    ],
    sparklinesBySeriesId: {
      "data.table:default:t:mz": [0.99, 0.96, 0.94, 0.942],
      "data.table:default:t:mx": [0.01, 0.08, 0.14, 0.118],
      "data.table:default:t:e_total": [-10.1, -12.4, -13.8, -14.2],
      "data.table:default:t:max_torque_apm": [400, 120, 20, 4.18],
    },
    stages: [
      {
        id: "stage-1",
        index: 0,
        label: "1. Relax",
        shortLabel: "S1",
        kind: "relax",
        status: "completed",
        accentHue: "study",
        xStart: 0,
        xEnd: 2.1e-9,
      },
      {
        id: "stage-2",
        index: 1,
        label: "2. SOT Pulse",
        shortLabel: "S2",
        kind: "run",
        status: "running",
        accentHue: "physics",
        xStart: 2.1e-9,
        xEnd: 5.35e-9,
      },
    ],
    recentRows: [
      {
        step: 14820,
        tSI: 7.65e-9,
        values: { mz: 0.942, e_total: -1.42e-17, max_torque_apm: 4.18 },
      },
      {
        step: 14819,
        tSI: 7.64e-9,
        values: { mz: 0.944, e_total: -1.41e-17, max_torque_apm: 4.25 },
      },
    ],
    ...overrides,
  };
}

afterEach(() => {
  resetLiveChartsUiStoreForTests();
  vi.restoreAllMocks();
});

describe("LiveChartsDataExplorer", () => {
  it("renders SSR-safe server shell and live telemetry card with 44x16 SVG sparklines on mount", async () => {
    liveChartsUiStore.publishSnapshot(makePublishedSnapshot());

    // SSR reads deterministic server snapshots via useSyncExternalStore without throwing
    const ssrHtml = renderToStaticMarkup(<LiveChartsDataExplorer />);
    expect(ssrHtml).toContain("Data Explorer");
    expect(ssrHtml).toContain("— rows");
    expect(ssrHtml).toContain('aria-label="Search data channels"');

    // Client mount reads live published telemetry, sparklines, and stages
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(<LiveChartsDataExplorer />);
      });

      const rowsEl = findElement(
        container,
        (el) => el.getAttribute("data-telemetry-rows") !== null,
        "telemetry rows readout",
      );
      expect(rowsEl.textContent).toBe("14,820 rows");

      const revEl = findElement(
        container,
        (el) => el.getAttribute("data-telemetry-revision") !== null,
        "telemetry revision badge",
      );
      expect(revEl.textContent).toBe("rev #412");

      const tableEl = findElement(
        container,
        (el) => el.getAttribute("data-telemetry-table-id") !== null,
        "telemetry table ID",
      );
      expect(tableEl.textContent).toBe("default");

      const decimationEl = findElement(
        container,
        (el) => el.getAttribute("data-telemetry-decimation") !== null,
        "telemetry decimation pill",
      );
      expect(decimationEl.textContent).toBe("MinMax LTTB");

      const sparklineSvg = findElement(
        container,
        (el) => el.getAttribute("data-sparkline-series") === "data.table:default:t:mz",
        "mz sparkline svg",
      );
      expect(sparklineSvg.getAttribute("width")).toBe("44");
      expect(sparklineSvg.getAttribute("height")).toBe("16");
      const polyline = findElement(
        sparklineSvg,
        (el) => el.tagName.toLowerCase() === "polyline",
        "sparkline polyline",
      );
      expect(polyline.getAttribute("stroke")).toBe("var(--fm-chart-blue)");
      expect(polyline.getAttribute("points")).toBeTruthy();

      expect(container.textContent).toContain("1. Relax");
      expect(container.textContent).toContain("2. SOT Pulse");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("supports category filtering, drag-and-drop payload, click-to-toggle with auto Twin Y, and stage filtering in explorer tab", async () => {
    const onSelectStageRange = vi.fn();
    const onResetStageRange = vi.fn();
    const onSeriesChange = vi.fn();
    liveChartsUiStore.publishSnapshot(
      makePublishedSnapshot({
        onResetStageRange,
        onSelectStageRange,
        onSeriesChange,
      }),
    );

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(<LiveChartsDataExplorer />);
      });

      // All 4 channels appear initially
      const initialRows = findElements(
        container,
        (el) => el.getAttribute("data-channel-id") !== null,
      );
      expect(initialRows).toHaveLength(4);

      // Filter by "On active pane" (default selected pane is "mag", which owns mz + mx)
      const activeChip = findElement(
        container,
        (el) => el.getAttribute("data-filter-chip") === "active",
        "On active pane chip",
      );
      await act(async () => {
        activeChip.click();
      });
      expect(
        findElements(
          container,
          (el) => el.getAttribute("data-channel-id") !== null,
        ).map((el) => el.getAttribute("data-channel-id")),
      ).toEqual(["data.table:default:t:mz", "data.table:default:t:mx"]);

      // Switch to Energies filter chip
      const energyChip = findElement(
        container,
        (el) => el.getAttribute("data-filter-chip") === "Energies",
        "Energies chip",
      );
      await act(async () => {
        energyChip.click();
      });
      const energyRow = findElement(
        container,
        (el) => el.getAttribute("data-channel-id") === "data.table:default:t:e_total",
        "energy channel row",
      );
      expect(energyRow.getAttribute("draggable")).toBe("true");

      // Hovering a channel row updates hoveredSeriesId and clears on leave
      await act(async () => {
        energyRow.dispatchEvent(new TestEvent("mouseover", { bubbles: true }));
      });
      expect(liveChartsUiStore.getSnapshot().hoveredSeriesId).toBe(
        "data.table:default:t:e_total",
      );
      await act(async () => {
        energyRow.dispatchEvent(new TestEvent("mouseout", { bubbles: true }));
      });
      expect(liveChartsUiStore.getSnapshot().hoveredSeriesId).toBeNull();

      // Drag start & drag end populate dataTransfer and update draggingChannelId
      const setData = vi.fn();
      const dataTransfer = { effectAllowed: "none", setData };
      const dragStartEvent = Object.assign(new TestEvent("dragstart", { bubbles: true }), {
        dataTransfer,
      });
      await act(async () => {
        energyRow.dispatchEvent(dragStartEvent);
      });
      expect(setData).toHaveBeenCalledWith(
        "text/plain",
        "data.table:default:t:e_total",
      );
      expect(dataTransfer.effectAllowed).toBe("copy");
      expect(liveChartsUiStore.getSnapshot().draggingChannelId).toBe(
        "data.table:default:t:e_total",
      );

      await act(async () => {
        energyRow.dispatchEvent(new TestEvent("dragend", { bubbles: true }));
      });
      expect(liveChartsUiStore.getSnapshot().draggingChannelId).toBeNull();

      // Clicking e_total (unit "J") while mag (unit "1") is selected auto-enables Twin Y on mag
      const energyToggleBtn = findElement(
        energyRow,
        (el) => el.tagName === "BUTTON",
        "energy toggle button",
      );
      await act(async () => {
        energyToggleBtn.click();
      });
      const magAfterAdd = liveChartsUiStore.getSnapshot().panes.mag;
      expect(magAfterAdd.customSeriesIds).toContain("data.table:default:t:e_total");
      expect(magAfterAdd.twinY).toBe(true);
      expect(magAfterAdd.rightSeriesIds).toContain("data.table:default:t:e_total");

      // Clicking e_total again removes it from mag
      await act(async () => {
        energyToggleBtn.click();
      });
      expect(liveChartsUiStore.getSnapshot().panes.mag.customSeriesIds).not.toContain(
        "data.table:default:t:e_total",
      );

      // Clicking a stage filters to that stage range, and clicking again resets to all
      const stage2Btn = findElement(
        container,
        (el) => el.getAttribute("data-stage-id") === "stage-2",
        "stage 2 button",
      );
      await act(async () => {
        stage2Btn.click();
      });
      expect(liveChartsUiStore.getSnapshot().stageFilterId).toBe("stage-2");
      expect(onSelectStageRange).toHaveBeenCalledWith(2.1e-9, 5.35e-9);

      await act(async () => {
        stage2Btn.click();
      });
      expect(liveChartsUiStore.getSnapshot().stageFilterId).toBe("all");
      expect(onResetStageRange).toHaveBeenCalledTimes(1);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("manages pane visibility, span, custom panes, split tiling, and presets in windows tab", async () => {
    liveChartsUiStore.publishSnapshot(makePublishedSnapshot());
    liveChartsUiStore.setLeftTab("windows");

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(<LiveChartsDataExplorer />);
      });

      // Toggle dt visibility on
      const dtRow = findElement(
        container,
        (el) => el.getAttribute("data-pane-id") === "dt",
        "dt pane row",
      );
      const dtVisibilityBtn = findElement(
        dtRow,
        (el) => el.getAttribute("data-action") === "toggle-visibility",
        "dt visibility button",
      );
      await act(async () => {
        dtVisibilityBtn.click();
      });
      expect(liveChartsUiStore.getSnapshot().visiblePaneIds).toContain("dt");

      // Toggle energy span to 2x1
      const energyRow = findElement(
        container,
        (el) => el.getAttribute("data-pane-id") === "energy",
        "energy pane row",
      );
      const energySpanBtn = findElement(
        energyRow,
        (el) => el.getAttribute("data-action") === "toggle-span",
        "energy span button",
      );
      await act(async () => {
        energySpanBtn.click();
      });
      expect(liveChartsUiStore.getSnapshot().paneSpans.energy).toBe(2);

      // Add a new custom window and then delete it
      const addBtn = findElement(
        container,
        (el) => el.getAttribute("data-action") === "add-window",
        "add window button",
      );
      await act(async () => {
        addBtn.click();
      });
      const customId = liveChartsUiStore
        .getSnapshot()
        .paneOrder.find((id) => id.startsWith("custom:"));
      expect(customId).toBeDefined();

      const customRow = findElement(
        container,
        (el) => el.getAttribute("data-pane-id") === customId,
        "custom pane row",
      );
      const deleteBtn = findElement(
        customRow,
        (el) => el.getAttribute("data-action") === "delete-pane",
        "delete custom pane button",
      );
      await act(async () => {
        deleteBtn.click();
      });
      expect(liveChartsUiStore.getSnapshot().paneOrder).not.toContain(customId);

      // Split Left 50% and Split Right 50%
      const splitLeftBtn = findElement(
        container,
        (el) => el.getAttribute("data-split-action") === "left",
        "split left button",
      );
      await act(async () => {
        splitLeftBtn.click();
      });
      expect(liveChartsUiStore.getSnapshot().layoutMode).toBe("split-left");

      const splitRightBtn = findElement(
        container,
        (el) => el.getAttribute("data-split-action") === "right",
        "split right button",
      );
      await act(async () => {
        splitRightBtn.click();
      });
      expect(liveChartsUiStore.getSnapshot().layoutMode).toBe("split-right");

      // Apply X-Y Phase preset
      const phaseBtn = findElement(
        container,
        (el) => el.getAttribute("data-preset-id") === "phase",
        "phase preset button",
      );
      await act(async () => {
        phaseBtn.click();
      });
      expect(liveChartsUiStore.getSnapshot().panes.mag.xAxisMode).toBe("param");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("renders newest-first rows and copies TSV to clipboard in entries tab", async () => {
    liveChartsUiStore.publishSnapshot(makePublishedSnapshot());
    liveChartsUiStore.setLeftTab("entries");

    const dom = installSimulationPreparationTestDom();
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(globalThis.navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(<LiveChartsDataExplorer />);
      });

      const entryRows = findElements(
        container,
        (el) => el.className.includes("fm-lc-explorer__entry-row"),
      );
      expect(entryRows).toHaveLength(2);
      expect(entryRows[0]?.getAttribute("data-newest")).toBe("true");
      expect(entryRows[0]?.textContent).toContain("14,820");

      const copyBtn = findElement(
        container,
        (el) => el.getAttribute("data-action") === "copy-tsv",
        "copy TSV button",
      );
      await act(async () => {
        copyBtn.click();
      });
      expect(writeText).toHaveBeenCalledTimes(1);
      const tsvArg = writeText.mock.calls[0]?.[0] as string;
      expect(tsvArg).toContain("step\tt_s\tmz\te_total\tmax_torque_apm");
      expect(tsvArg).toContain("14820\t7.65e-9\t0.942");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

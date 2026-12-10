import { afterEach, describe, expect, it } from "vitest";

import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

import {
  liveChartsUiStore as store,
  resetLiveChartsUiStoreForTests,
  type LiveChartSignalBrowserItem,
  type LiveChartWindowId,
} from "../liveChartsUiStore";
import { buildOverviewPaneSlices } from "./LiveChartSurface.model";
import type { LiveChartSnapKind, LiveChartSnapTarget } from "./liveChartsSnapLayout";

const channels: readonly [string, string, LiveChartSignalBrowserItem["paneKey"]][] = [
  ["mz", "1", "mag"],
  ["my", "1", "mag"],
  ["e_total", "J", "energy"],
];
const series: ChartSeries[] = channels.map(([columnId, unit]) => ({
  id: `data:${columnId}`, columnId, quantity: columnId, label: columnId, unit, xUnit: "s",
  points: [{ rowIndex: 0, x: 0, y: 1 }],
  source: { kind: "data.table.rows", resourceKey: "data.table:default", tableId: "default" },
  status: "ready",
}));
function publishCatalog() {
  const items: LiveChartSignalBrowserItem[] = channels.map(([columnKey, unit, paneKey], colorIndex) => ({
    id: `data:${columnKey}`, columnKey, paneKey, unit, label: columnKey, latestValue: "1",
    colorIndex, colorName: "blue", group: paneKey === "mag" ? "Magnetization" : "Energies",
  }));
  store.publishSnapshot({ ...store.getPublishedSnapshot(), mounted: true, items });
}
function windows() {
  const state = store.getSnapshot();
  return buildOverviewPaneSlices({ ...state, allSeries: series, hiddenSeriesIds: state.overviewHiddenSeriesIds, xAxisLabel: "Time" });
}
function windowChannels(windowId: LiveChartWindowId | null) {
  return windows().find((pane) => pane.windowId === windowId)?.allSeries.map((s) => s.id);
}
function snap(kind: LiveChartSnapKind): LiveChartSnapTarget {
  return { kind, rect: { left: 0, top: 0, width: 10, height: 10 }, tone: "edge", title: kind, subtitle: "" };
}
afterEach(resetLiveChartsUiStoreForTests);

describe("chart window identity and copied channels", () => {
  it("keeps inherited traces when the first explicit Y drop edits a duplicate", () => {
    publishCatalog();
    const duplicate = store.duplicatePane("mag")!;
    store.dropChannelOnPane(duplicate, "data:e_total", "J", ["1"], "y2");
    expect(windowChannels(duplicate)).toEqual(["data:mz", "data:my", "data:e_total"]);
  });

  it("duplicates a built-in pane with its default and explicit traces", () => {
    publishCatalog();
    store.dropChannelOnPane("mag", "data:e_total", "J", ["1"], "y2");
    const duplicate = store.duplicatePane("mag");
    expect(windowChannels(duplicate)).toEqual(windowChannels("mag"));
  });

  it("focuses the requested window when a copy is earlier in the visible order", () => {
    const duplicate = store.duplicatePane("mag")!;
    store.applySnapCommit(duplicate, snap("hero-top"));
    store.applySnapCommit("mag", snap("fullscreen"));
    expect(windows().map((w) => w.windowId)).toEqual(["mag"]);
  });

  it("removes a single inherited trace without losing the rest, including hidden traces", () => {
    publishCatalog();
    const duplicate = store.duplicatePane("mag")!;
    store.setOverviewHiddenSeriesIds(["data:my"]);
    store.removeCustomPaneSeries(duplicate, "data:mz", "mz");
    expect(windowChannels(duplicate)).toEqual(["data:my"]);
    expect(windowChannels("mag")).toEqual(["data:mz", "data:my"]);
  });

  it("keeps the card's rendered traces when the first drop precedes catalog publication", () => {
    const duplicate = store.duplicatePane("mag")!;
    store.dropChannelOnPane(duplicate, "data:e_total", "J", ["1"], "y2", ["data:mz", "data:my"]);
    expect(windowChannels(duplicate)).toEqual(["data:mz", "data:my", "data:e_total"]);
  });

  it("keeps a manually emptied copied pane empty when it receives another channel", () => {
    publishCatalog();
    const duplicate = store.duplicatePane("mag")!;
    store.updatePaneById(duplicate, () => ({ customSeriesIds: [] }));
    store.dropChannelOnPane(duplicate, "data:e_total", "J", [], "y1");
    expect(windowChannels(duplicate)).toEqual(["data:e_total"]);
  });
});

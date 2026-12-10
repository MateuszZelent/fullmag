import { afterEach, describe, expect, it } from "vitest";

import { liveChartsUiStore as store, resetLiveChartsUiStoreForTests, type LiveChartWindowId } from "../liveChartsUiStore";
import { computeLiveChartSnapTarget } from "./liveChartsSnapLayout";

const grid = { left: 0, top: 0, width: 1000, height: 750 };
const rectangles = {
  mag: { left: 120, top: 100, width: 300, height: 210 },
  energy: { left: 490, top: 100, width: 300, height: 210 },
  conv: { left: 120, top: 360, width: 300, height: 210 },
  dt: { left: 490, top: 360, width: 300, height: 210 },
};
function target(clientX: number, clientY: number, draggingPaneId: LiveChartWindowId, stacked = false) {
  const state = store.getSnapshot();
  const cardRects = (Object.keys(rectangles) as (keyof typeof rectangles)[])
    .filter((id) => state.visiblePaneIds.includes(id))
    .map((paneId) => ({ paneId, rect: rectangles[paneId] }));
  return computeLiveChartSnapTarget({ clientX, clientY, draggingPaneId, stageRect: grid, cardRects,
    layout: { state, stacked, availableWindows: state.visiblePaneIds },
  })?.kind ?? null;
}
afterEach(resetLiveChartsUiStoreForTests);

describe("snap targets match the resulting CSS grid", () => {
  it("offers a corner only when the requested slot exists in a two-row layout", () => {
    expect(target(980, 730, "conv")).toEqual(null);
    expect(target(20, 730, "conv")).toEqual("corner-bl");
    store.applyStudioPreset("all4");
    expect(target(980, 730, "dt")).toEqual("corner-br");
    store.togglePaneVisible("conv");
    store.togglePaneVisible("dt");
    expect(target(20, 20, "mag")).toEqual(null);
  });

  it("distinguishes vertical docking from horizontal insertion in a two-column grid", () => {
    store.applyStudioPreset("all4");
    expect(target(270, 110, "dt")).toEqual(null);
    expect(target(135, 205, "dt")).toEqual("card-left");
    expect(target(780, 205, "dt")).toEqual(null);
    store.setGridCols(1);
    expect(target(270, 110, "dt")).toEqual("card-top");
  });

  it("accounts for a two-column pane inside a three-column grid", () => {
    store.applyStudioPreset("all4");
    store.setGridCols(3);
    store.setPaneSpan("mag", 2);
    expect(target(500, 205, "dt")).toEqual(null);
    expect(target(405, 460, "dt")).toEqual("card-right");
  });

  it("preserves a real full-width row when deciding vertical placement", () => {
    expect(target(270, 300, "conv")).toEqual("card-bottom");
  });

  it("offers only positions that exist when the container query stacks windows", () => {
    store.applyStudioPreset("all4");
    expect(target(20, 300, "dt", true)).toEqual(null);
    expect(target(980, 730, "dt", true)).toEqual(null);
    expect(target(135, 205, "dt", true)).toEqual(null);
    expect(target(270, 110, "dt", true)).toEqual("card-top");
  });

  it("keeps the previous hero narrow when two windows swap", () => {
    store.applySnapCommit("conv", { kind: "card-swap", targetId: "mag" });
    const spans = store.getSnapshot().paneSpans;
    expect(spans.conv).toEqual(2);
    expect(spans.mag ?? 2).toEqual(1);
  });
});

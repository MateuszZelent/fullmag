import { afterEach, describe, expect, it } from "vitest";

import {
  liveChartsUiStore,
  resetLiveChartsUiStoreForTests,
} from "../liveChartsUiStore";
import {
  applyLiveChartSnapToState,
  computeLiveChartSnapTarget,
  type LiveChartSnapCardRect,
  type LiveChartSnapKind,
  type LiveChartSnapRect,
} from "./liveChartsSnapLayout";

const STAGE_RECT: LiveChartSnapRect = {
  left: 100,
  top: 80,
  width: 1000,
  height: 600,
};

const CARD_RECTS: readonly LiveChartSnapCardRect[] = [
  {
    paneId: "mag",
    label: "P1",
    title: "Magnetization",
    rect: { left: 120, top: 100, width: 460, height: 260 },
  },
  {
    paneId: "energy",
    label: "P2",
    title: "Energies",
    rect: { left: 600, top: 100, width: 460, height: 260 },
  },
  {
    paneId: "conv",
    label: "P3",
    title: "Convergence",
    rect: { left: 120, top: 380, width: 460, height: 260 },
  },
];

afterEach(() => {
  resetLiveChartsUiStoreForTests();
});

describe("computeLiveChartSnapTarget", () => {
  it("detects all 4 corner quarter-tiling zones (2x2)", () => {
    const tl = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + 20,
      clientY: STAGE_RECT.top + 20,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(tl?.kind).toBe("corner-tl");
    expect(tl?.tone).toBe("edge");
    expect(tl?.rect.left).toBe(6);
    expect(tl?.rect.top).toBe(6);

    const tr = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + STAGE_RECT.width - 20,
      clientY: STAGE_RECT.top + 20,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(tr?.kind).toBe("corner-tr");
    expect(tr?.tone).toBe("edge");
    expect(tr?.rect.left).toBeGreaterThan(400);

    const bl = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + 20,
      clientY: STAGE_RECT.top + STAGE_RECT.height - 20,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(bl?.kind).toBe("corner-bl");
    expect(bl?.tone).toBe("edge");
    expect(bl?.rect.top).toBeGreaterThan(250);

    const br = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + STAGE_RECT.width - 20,
      clientY: STAGE_RECT.top + STAGE_RECT.height - 20,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(br?.kind).toBe("corner-br");
    expect(br?.tone).toBe("edge");
    expect(br?.rect.left).toBeGreaterThan(400);
    expect(br?.rect.top).toBeGreaterThan(250);
  });

  it("detects all 5 outer edge zones (hero-top, fullscreen, split-left, split-right, hero-bottom)", () => {
    const heroTop = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + 300,
      clientY: STAGE_RECT.top + 18,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "energy",
    });
    expect(heroTop?.kind).toBe("hero-top");
    expect(heroTop?.rect.width).toBe(STAGE_RECT.width - 12);

    const fullscreen = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + 680,
      clientY: STAGE_RECT.top + 18,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "energy",
    });
    expect(fullscreen?.kind).toBe("fullscreen");
    expect(fullscreen?.rect.width).toBe(STAGE_RECT.width - 12);
    expect(fullscreen?.rect.height).toBe(STAGE_RECT.height - 12);

    const splitLeft = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + 20,
      clientY: STAGE_RECT.top + 300,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "energy",
    });
    expect(splitLeft?.kind).toBe("split-left");
    expect(splitLeft?.rect.height).toBe(STAGE_RECT.height - 12);

    const splitRight = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + STAGE_RECT.width - 20,
      clientY: STAGE_RECT.top + 300,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "energy",
    });
    expect(splitRight?.kind).toBe("split-right");
    expect(splitRight?.rect.height).toBe(STAGE_RECT.height - 12);

    const heroBottom = computeLiveChartSnapTarget({
      clientX: STAGE_RECT.left + 500,
      clientY: STAGE_RECT.top + STAGE_RECT.height - 18,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "energy",
    });
    expect(heroBottom?.kind).toBe("hero-bottom");
    expect(heroBottom?.rect.width).toBe(STAGE_RECT.width - 12);
  });

  it("detects all 5 relative card docking zones (card-left, card-right, card-top, card-bottom, card-swap)", () => {
    // Target card "energy": left=600, top=100, width=460, height=260
    const cardLeft = computeLiveChartSnapTarget({
      clientX: 600 + 40,
      clientY: 100 + 130,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(cardLeft).toMatchObject({
      kind: "card-left",
      tone: "card",
      targetId: "energy",
    });

    const cardRight = computeLiveChartSnapTarget({
      clientX: 600 + 420,
      clientY: 100 + 130,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(cardRight).toMatchObject({
      kind: "card-right",
      tone: "card",
      targetId: "energy",
    });

    // Target card "conv" (top=380, height=260, well below top stage edge) for card-top
    const cardTop = computeLiveChartSnapTarget({
      clientX: 120 + 230,
      clientY: 380 + 20,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(cardTop).toMatchObject({
      kind: "card-top",
      tone: "card",
      targetId: "conv",
    });

    const cardBottom = computeLiveChartSnapTarget({
      clientX: 600 + 230,
      clientY: 100 + 235,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(cardBottom).toMatchObject({
      kind: "card-bottom",
      tone: "card",
      targetId: "energy",
    });

    const cardSwap = computeLiveChartSnapTarget({
      clientX: 600 + 230,
      clientY: 100 + 130,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(cardSwap).toMatchObject({
      kind: "card-swap",
      tone: "card",
      targetId: "energy",
    });
  });

  it("returns null when hovering over the dragged card itself, empty stage center, or out of bounds", () => {
    // Center of dragged card "mag" (120..580, 100..360) away from outer edges
    const overSelf = computeLiveChartSnapTarget({
      clientX: 350,
      clientY: 230,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(overSelf).toBeNull();

    // Empty gap between cards (x=590, y=230)
    const emptyGap = computeLiveChartSnapTarget({
      clientX: 590,
      clientY: 230,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(emptyGap).toBeNull();

    // Out of bounds
    const outside = computeLiveChartSnapTarget({
      clientX: 20,
      clientY: 20,
      stageRect: STAGE_RECT,
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(outside).toBeNull();

    // Degenerate stage
    const degenerate = computeLiveChartSnapTarget({
      clientX: 120,
      clientY: 100,
      stageRect: { left: 0, top: 0, width: 0, height: 0 },
      cardRects: CARD_RECTS,
      draggingPaneId: "mag",
    });
    expect(degenerate).toBeNull();
  });
});

describe("applyLiveChartSnapToState", () => {
  const mkSnap = (
    kind: LiveChartSnapKind,
    targetId?: "mag" | "energy" | "conv" | "dt" | `custom:${string}`,
  ) => ({
    kind,
    tone: (kind.startsWith("card-") ? "card" : "edge") as "edge" | "card",
    targetId,
    rect: { left: 0, top: 0, width: 100, height: 100 },
    title: kind,
    subtitle: kind,
  });

  it("handles fullscreen for both built-in and custom windows", () => {
    const base = liveChartsUiStore.getSnapshot();
    const focusedBuiltin = applyLiveChartSnapToState(base, "energy", mkSnap("fullscreen"));
    expect(focusedBuiltin.focusedPaneId).toBe("energy");
    expect(focusedBuiltin.focusedWindowId).toBe("energy");
    expect(focusedBuiltin.selectedPaneId).toBe("energy");

    const customId = liveChartsUiStore.addCustomPane(["mz"]);
    const withCustom = liveChartsUiStore.getSnapshot();
    const focusedCustom = applyLiveChartSnapToState(
      withCustom,
      customId,
      mkSnap("fullscreen"),
    );
    expect(focusedCustom.focusedWindowId).toBe(customId);
    expect(focusedCustom.focusedPaneId).toBeNull();
    expect(focusedCustom.selectedPaneId).toBe(customId);
  });

  it("commits split-left and split-right 50/50 layouts and clears span overrides", () => {
    const base = liveChartsUiStore.getSnapshot();
    const splitLeft = applyLiveChartSnapToState(base, "conv", mkSnap("split-left"));
    expect(splitLeft.layoutMode).toBe("split-left");
    expect(splitLeft.splitPrimaryPaneId).toBe("conv");
    expect(splitLeft.paneSpans).toEqual({});
    expect(splitLeft.selectedPaneId).toBe("conv");

    const splitRight = applyLiveChartSnapToState(splitLeft, "energy", mkSnap("split-right"));
    expect(splitRight.layoutMode).toBe("split-right");
    expect(splitRight.splitPrimaryPaneId).toBe("energy");
    expect(splitRight.focusedPaneId).toBeNull();
  });

  it("commits hero-top and hero-bottom with full-width span=2", () => {
    const base = liveChartsUiStore.getSnapshot();
    const top = applyLiveChartSnapToState(base, "conv", mkSnap("hero-top"));
    expect(top.layoutMode).toBe("grid");
    expect(top.gridCols).toBe(2);
    expect(top.paneOrder[0]).toBe("conv");
    expect(top.paneSpans).toEqual({ conv: 2 });

    const bottom = applyLiveChartSnapToState(top, "energy", mkSnap("hero-bottom"));
    expect(bottom.layoutMode).toBe("grid");
    expect(bottom.paneOrder.at(-1)).toBe("energy");
    expect(bottom.paneSpans).toEqual({ energy: 2 });
  });

  it("commits all 4 corner-tiling slots in 2x2 grid mode", () => {
    liveChartsUiStore.setLayoutMode("grid");
    const state4 = liveChartsUiStore.getSnapshot();
    expect(state4.visiblePaneIds).toEqual(["mag", "energy", "conv", "dt"]);

    const tl = applyLiveChartSnapToState(state4, "dt", mkSnap("corner-tl"));
    expect(tl.paneOrder).toEqual(["dt", "mag", "energy", "conv"]);
    expect(tl.paneSpans).toEqual({});
    expect(tl.gridCols).toBe(2);

    const tr = applyLiveChartSnapToState(state4, "dt", mkSnap("corner-tr"));
    expect(tr.paneOrder).toEqual(["mag", "dt", "energy", "conv"]);

    const bl = applyLiveChartSnapToState(state4, "dt", mkSnap("corner-bl"));
    expect(bl.paneOrder).toEqual(["mag", "energy", "dt", "conv"]);

    const br = applyLiveChartSnapToState(state4, "mag", mkSnap("corner-br"));
    expect(br.paneOrder).toEqual(["energy", "conv", "dt", "mag"]);
  });

  it("commits card-swap exchanging positions, spans, and split primary ownership", () => {
    const base = liveChartsUiStore.getSnapshot();
    expect(base.paneOrder).toEqual(["mag", "energy", "conv", "dt"]);
    expect(base.paneSpans).toEqual({ mag: 2 });

    const swapped = applyLiveChartSnapToState(base, "conv", mkSnap("card-swap", "mag"));
    expect(swapped.paneOrder).toEqual(["conv", "energy", "mag", "dt"]);
    expect(swapped.paneSpans).toEqual({ conv: 2, mag: 1 });

    const splitState = applyLiveChartSnapToState(base, "mag", mkSnap("split-left"));
    const swappedSplit = applyLiveChartSnapToState(
      splitState,
      "energy",
      mkSnap("card-swap", "mag"),
    );
    expect(swappedSplit.splitPrimaryPaneId).toBe("energy");
  });

  it("commits card-left, card-right, card-top, and card-bottom relative placement", () => {
    liveChartsUiStore.setGridCols(1);
    const col1 = liveChartsUiStore.getSnapshot();

    const left = applyLiveChartSnapToState(col1, "conv", mkSnap("card-left", "mag"));
    expect(left.layoutMode).toBe("grid");
    expect(left.gridCols).toBe(2);
    expect(left.paneOrder.indexOf("conv")).toBe(left.paneOrder.indexOf("mag") - 1);
    expect(left.paneSpans.conv).toBe(1);
    expect(left.paneSpans.mag).toBe(1);

    const right = applyLiveChartSnapToState(left, "mag", mkSnap("card-right", "energy"));
    expect(right.paneOrder.indexOf("mag")).toBe(right.paneOrder.indexOf("energy") + 1);

    const top = applyLiveChartSnapToState(right, "energy", mkSnap("card-top", "conv"));
    expect(top.paneOrder.indexOf("energy")).toBe(top.paneOrder.indexOf("conv") - 1);

    const bottom = applyLiveChartSnapToState(top, "conv", mkSnap("card-bottom", "mag"));
    expect(bottom.paneOrder.indexOf("conv")).toBe(bottom.paneOrder.indexOf("mag") + 1);
  });

  it("returns original state when snap is null or references missing/self pane", () => {
    const base = liveChartsUiStore.getSnapshot();
    expect(applyLiveChartSnapToState(base, "mag", null)).toBe(base);
    expect(applyLiveChartSnapToState(base, "mag", mkSnap("card-swap", "mag"))).toBe(base);
    expect(applyLiveChartSnapToState(base, "custom:missing", mkSnap("hero-top"))).toBe(base);
  });
});

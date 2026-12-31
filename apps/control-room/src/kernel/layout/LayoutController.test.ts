import { describe, expect, it, vi } from "vitest";

import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";

import { getBottomDockExpanded, setBottomDockExpanded } from "./bottomDockPreference";
import { LayoutController } from "./LayoutController";
import { isCenterModuleVisible } from "./layoutTypes";

function setup() {
  const bus = new EventBus<KernelEventMap>();
  const controller = new LayoutController(bus);
  return { bus, controller };
}

describe("LayoutController", () => {
  it("starts with home tab and all panels visible", () => {
    const { controller } = setup();
    const state = controller.get();
    expect(state.activeModuleTab).toBe("home");
    expect(state.activeBottomPanelTab).toBe("telemetry");
    expect(state.activeViewportMainModuleId).toBe("viewport-3d");
    expect(state.panelVisible).toEqual({ left: true, right: true, bottom: true });
    expect(state.focusedSlot).toBeNull();
  });

  it("opens Saved results atomically into Analyze Studio and preserves the last spatial viewport", () => {
    const { bus, controller } = setup();
    controller.setActiveViewportMainModule("field-map");
    controller.setPanelVisible("left", false);
    controller.setPanelVisible("right", false);
    const layouts = vi.fn();
    const focuses = vi.fn();
    bus.on("workspace:layout-changed", layouts);
    bus.on("workspace:focus-changed", focuses);

    controller.openSavedResults();

    expect(controller.get()).toMatchObject({
      activeModuleTab: "results", resultsSource: "saved",
      activeViewportMainModuleId: "analysis-plots",
      lastSpatialViewportMainModuleId: "field-map",
      focusedSlot: "panel-left",
      panelVisible: { left: true, right: false, bottom: true },
    });
    expect(layouts).toHaveBeenCalledTimes(1);
    expect(focuses).toHaveBeenCalledTimes(1);
    expect(layouts.mock.calls[0][0].state).toBe(controller.get());
    controller.openSavedResults();
    expect(layouts).toHaveBeenCalledTimes(1);
    expect(focuses).toHaveBeenCalledTimes(1);
  });

  it("keeps the source across navigator remounts and supports an explicit Current selection", () => {
    const { bus, controller } = setup();
    controller.openSavedResults();
    controller.setActiveTab("geometry");
    controller.setActiveTab("results");
    expect(controller.get().resultsSource).toBe("saved");
    const listener = vi.fn();
    bus.on("workspace:layout-changed", listener);
    controller.setResultsSource("current");
    controller.setResultsSource("current");
    expect(controller.get().resultsSource).toBe("current");
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("defaults legacy layout restores and frequency-domain presets to Current", () => {
    const { controller } = setup();
    controller.openSavedResults();
    const { resultsSource: _source, ...legacy } = controller.get();
    controller.replace(legacy);
    expect(controller.get().resultsSource).toBe("current");
    controller.openSavedResults();
    controller.applyPreset("workspace.results.frequency-domain");
    expect(controller.get().resultsSource).toBe("current");
  });

  it("honors a collapsed restore but expands explicit requests before publishing layout", () => {
    const { bus, controller } = setup();
    setBottomDockExpanded(false, { persist: false });
    try {
      controller.replace({ ...controller.get(), activeBottomPanelTab: "logs" });
      expect(getBottomDockExpanded()).toBe(false);
      const expanded: boolean[] = [];
      bus.on("workspace:layout-changed", () => { expanded.push(getBottomDockExpanded()); });

      controller.setBottomPanelTab("operations");
      setBottomDockExpanded(false, { persist: false });
      controller.openBottomPanel("logs");
      expect(expanded).toEqual([true, true]);

      setBottomDockExpanded(false, { persist: false });
      controller.openBottomPanel("logs");
      expect(getBottomDockExpanded()).toBe(true);
      expect(expanded).toHaveLength(2);
    } finally {
      setBottomDockExpanded(true, { persist: false });
    }
  });

  it("opens a requested bottom tab in one durable layout transaction", () => {
    const { bus, controller } = setup();
    const layoutListener = vi.fn();
    const focusListener = vi.fn();
    bus.on("workspace:layout-changed", layoutListener);
    bus.on("workspace:focus-changed", focusListener);
    controller.setPanelVisible("bottom", false);
    layoutListener.mockClear();

    controller.openBottomPanel("diagnostics");

    expect(controller.get()).toMatchObject({
      activeBottomPanelTab: "diagnostics",
      focusedSlot: "panel-bottom",
      panelVisible: { bottom: true },
    });
    expect(layoutListener).toHaveBeenCalledTimes(1);
    expect(focusListener).toHaveBeenCalledTimes(1);
  });

  it("opens Quick Chart without changing the active spatial viewport", () => {
    const { controller } = setup();
    controller.setActiveViewportMainModule("field-map");

    controller.openBottomPanel("quick-chart");

    expect(controller.get()).toMatchObject({
      activeBottomPanelTab: "quick-chart",
      activeViewportMainModuleId: "field-map",
      focusedSlot: "panel-bottom",
      panelVisible: { bottom: true },
    });
  });

  it("setActiveTab() changes tab and emits layout-changed", () => {
    const { bus, controller } = setup();
    const listener = vi.fn();
    bus.on("workspace:layout-changed", listener);

    controller.setActiveTab("mesh");
    expect(controller.get().activeModuleTab).toBe("mesh");
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("applies the kernel-owned frequency-domain Results preset without a second shell", () => {
    const { controller } = setup();
    controller.setPanelVisible("left", false);
    controller.setPanelVisible("right", false);
    controller.setPanelVisible("bottom", false);

    controller.applyPreset("workspace.results.frequency-domain");

    expect(controller.get()).toMatchObject({
      activeModuleTab: "results",
      activeViewportMainModuleId: "analysis-plots",
      focusedSlot: "panel-left",
      panelVisible: { left: true, right: true, bottom: true },
    });
  });

  it("setActiveViewportMainModule() changes center viewport surface and emits layout-changed", () => {
    const { bus, controller } = setup();
    const listener = vi.fn();
    bus.on("workspace:layout-changed", listener);

    controller.setActiveViewportMainModule("cross-section-image");
    expect(controller.get().activeViewportMainModuleId).toBe("cross-section-image");
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("preserves the last spatial viewport while analysis is active", () => {
    const { controller } = setup();

    controller.setActiveViewportMainModule("field-map");
    controller.setActiveViewportMainModule("analysis-plots");

    expect(controller.get()).toMatchObject({
      activeViewportMainModuleId: "analysis-plots",
      lastSpatialViewportMainModuleId: "field-map",
    });
  });

  it("setActiveTab() does not emit for same tab", () => {
    const { bus, controller } = setup();
    const listener = vi.fn();
    bus.on("workspace:layout-changed", listener);

    controller.setActiveTab("home");
    expect(listener).not.toHaveBeenCalled();
  });

  it("togglePanel() flips visibility", () => {
    const { controller } = setup();
    expect(controller.get().panelVisible.left).toBe(true);

    controller.togglePanel("left");
    expect(controller.get().panelVisible.left).toBe(false);

    controller.togglePanel("left");
    expect(controller.get().panelVisible.left).toBe(true);
  });

  it("setPanelVisible() sets exact value", () => {
    const { controller } = setup();
    controller.setPanelVisible("bottom", false);
    expect(controller.get().panelVisible.bottom).toBe(false);
  });

  it("setFocusedSlot() emits focus-changed", () => {
    const { bus, controller } = setup();
    const listener = vi.fn();
    bus.on("workspace:focus-changed", listener);

    controller.setFocusedSlot("viewport-main");
    expect(controller.get().focusedSlot).toBe("viewport-main");
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("preserves panelVisible identity for selector hooks on focus-only changes", () => {
    const { controller } = setup();
    const panelVisible = controller.get().panelVisible;

    controller.setFocusedSlot("viewport-main");
    expect(controller.get().panelVisible).toBe(panelVisible);

    controller.setActiveViewportMainModule("analysis-plots");
    expect(controller.get().panelVisible).toBe(panelVisible);

    controller.setActiveTab("study");
    expect(controller.get().panelVisible).toBe(panelVisible);

    controller.togglePanel("left");
    expect(controller.get().panelVisible).not.toBe(panelVisible);
  });

  it("subscribe() receives changes and can unsubscribe", () => {
    const { controller } = setup();
    const listener = vi.fn();
    const unsub = controller.subscribe(listener);

    controller.setActiveTab("study");
    expect(listener).toHaveBeenCalledTimes(1);

    unsub();
    controller.setActiveTab("results");
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("shows a Live companion beside the active Live surface, swaps on companion selection, and forbids Analyze companion pairing (Call A)", () => {
    const { controller } = setup();
    controller.setActiveViewportMainModule("field-map");
    controller.setViewportCompanion({ moduleId: "viewport-3d", placement: "beside" });
    expect(controller.get().viewportCompanion).toEqual({ moduleId: "viewport-3d", placement: "beside" });

    // Selecting the active companion swaps primary <-> companion instead of closing the split.
    controller.setActiveViewportMainModule("viewport-3d");
    expect(controller.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(controller.get().viewportCompanion).toEqual({ moduleId: "field-map", placement: "beside" });

    // Pairing a module with itself clears the companion.
    controller.setViewportCompanion({ moduleId: "viewport-3d", placement: "below" });
    expect(controller.get().viewportCompanion).toBeNull();

    // Call A: Analyze Studio owns its internal split and rejects ViewportTabHost companions.
    controller.setActiveViewportMainModule("analysis-plots");
    controller.setViewportCompanion({ moduleId: "viewport-3d", placement: "beside" });
    expect(controller.get().viewportCompanion).toBeNull();
  });

  it("notifies only when the companion actually changes", () => {
    const { controller } = setup();
    const listener = vi.fn();
    controller.setActiveViewportMainModule("field-map");
    controller.subscribe(listener);
    controller.setViewportCompanion({ moduleId: "viewport-3d", placement: "beside" });
    controller.setViewportCompanion({ moduleId: "viewport-3d", placement: "beside" });
    controller.setViewportCompanion({ moduleId: "viewport-3d", placement: "beside", reversed: true });
    controller.setViewportCompanion({ moduleId: "viewport-3d", placement: "beside", reversed: true });
    controller.setViewportCompanion(null);
    expect(listener).toHaveBeenCalledTimes(3);
  });

  it("openCenterSplit picks default Live spatial/non-spatial partner, rejects analysis-plots (Call A), and never duplicates active module", () => {
    const { controller } = setup();

    // Spatial active (viewport-3d) -> default Live non-spatial partner (script-editor).
    controller.openCenterSplit("beside");
    expect(controller.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "beside",
    });

    // Updating placement without specifying a module keeps the current partner.
    controller.openCenterSplit("below");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "below",
    });

    // Explicit self-pair or analysis-plots pairing is ignored (Call A).
    controller.setViewportCompanion(null);
    controller.openCenterSplit("beside", "viewport-3d");
    expect(controller.get().viewportCompanion).toBeNull();
    controller.openCenterSplit("beside", "analysis-plots");
    expect(controller.get().viewportCompanion).toBeNull();

    // Non-spatial Live active picks lastSpatialViewportMainModuleId.
    controller.setActiveViewportMainModule("field-map");
    controller.setActiveViewportMainModule("script-editor");
    controller.openCenterSplit("beside");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "field-map",
      placement: "beside",
    });

    // Call A: Analyze Studio owns its own split and ignores openCenterSplit.
    controller.setActiveViewportMainModule("analysis-plots");
    controller.openCenterSplit("beside", "viewport-3d");
    expect(controller.get().viewportCompanion).toBeNull();

    // When available modules include script-editor, spatial surfaces prefer script-editor.
    controller.setViewportCompanion(null);
    controller.setActiveViewportMainModule("viewport-3d");
    controller.openCenterSplit("beside", undefined, [
      "viewport-3d",
      "field-map",
      "live-charts",
      "analysis-plots",
      "script-editor",
    ]);
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "beside",
    });

    // When only the active module is available, split stays closed rather than duplicating.
    controller.setViewportCompanion(null);
    controller.openCenterSplit("beside", undefined, ["viewport-3d"]);
    expect(controller.get().viewportCompanion).toBeNull();
  });

  it("swapViewportSplit flips viewportCompanion.reversed without changing activeViewportMainModuleId", () => {
    const { bus, controller } = setup();
    const layoutListener = vi.fn();
    bus.on("workspace:layout-changed", layoutListener);

    // No-op when split is closed.
    controller.swapViewportSplit();
    expect(layoutListener).not.toHaveBeenCalled();

    controller.openCenterSplit("beside", "script-editor");
    layoutListener.mockClear();

    controller.swapViewportSplit();
    expect(controller.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "beside",
      reversed: true,
    });
    expect(layoutListener).toHaveBeenCalledTimes(1);

    controller.swapViewportSplit();
    expect(controller.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "beside",
    });
    expect(layoutListener).toHaveBeenCalledTimes(2);
  });

  it("toggleViewportSplitPlacement switches between beside and below while preserving partner and reversed", () => {
    const { bus, controller } = setup();
    const layoutListener = vi.fn();
    bus.on("workspace:layout-changed", layoutListener);

    // No-op when closed.
    controller.toggleViewportSplitPlacement();
    expect(layoutListener).not.toHaveBeenCalled();

    controller.openCenterSplit("beside", "field-map");
    controller.swapViewportSplit();
    layoutListener.mockClear();

    controller.toggleViewportSplitPlacement();
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "field-map",
      placement: "below",
      reversed: true,
    });
    expect(layoutListener).toHaveBeenCalledTimes(1);

    controller.toggleViewportSplitPlacement();
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "field-map",
      placement: "beside",
      reversed: true,
    });
    expect(layoutListener).toHaveBeenCalledTimes(2);
  });

  it("setFocusedCenterPane tracks focus during split and resets to primary when closed", () => {
    const { controller } = setup();
    const panelVisible = controller.get().panelVisible;

    // Without a companion, companion focus clamps to primary.
    controller.setFocusedCenterPane("companion");
    expect(controller.get().focusedCenterPane).toBe("primary");

    controller.openCenterSplit("beside", "script-editor");
    controller.setFocusedCenterPane("companion");
    expect(controller.get().focusedCenterPane).toBe("companion");
    expect(controller.get().panelVisible).toBe(panelVisible);

    // Closing the split resets focusedCenterPane back to primary.
    controller.setViewportCompanion(null);
    expect(controller.get().focusedCenterPane).toBe("primary");
  });

  it("selectCenterTabForFocusedPane updates companion when companion pane is focused and swaps via reversed if picking existing primary", () => {
    const { controller } = setup();

    // Without split, behaves like normal primary tab selection.
    controller.selectCenterTabForFocusedPane("field-map");
    expect(controller.get().activeViewportMainModuleId).toBe("field-map");
    expect(controller.get().viewportCompanion).toBeNull();

    // Open split: primary=viewport-3d, companion=script-editor, focus companion pane.
    controller.setActiveViewportMainModule("viewport-3d");
    controller.openCenterSplit("beside", "script-editor");
    controller.setFocusedCenterPane("companion");

    // Selecting a third Live module replaces only the companion, keeping primary mounted.
    controller.selectCenterTabForFocusedPane("live-charts");
    expect(controller.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "beside",
    });
    expect(controller.get().focusedCenterPane).toBe("companion");

    // Picking existing primary while companion pane is focused swaps via reversed without remounting primary.
    controller.selectCenterTabForFocusedPane("viewport-3d");
    expect(controller.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "beside",
      reversed: true,
    });
    expect(controller.get().focusedCenterPane).toBe("primary");

    // Picking existing companion while primary pane is focused swaps back via reversed.
    controller.selectCenterTabForFocusedPane("live-charts");
    expect(controller.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "beside",
    });
    expect(controller.get().focusedCenterPane).toBe("companion");

    // Focusing primary and selecting a third Live module updates primary while keeping split open.
    controller.setFocusedCenterPane("primary");
    controller.selectCenterTabForFocusedPane("field-map");
    expect(controller.get().activeViewportMainModuleId).toBe("field-map");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "beside",
    });
    expect(controller.get().focusedCenterPane).toBe("primary");

    // Picking analysis-plots from a Live split suspends the split cleanly (Call A) and restores it on return.
    controller.selectCenterTabForFocusedPane("analysis-plots");
    expect(controller.get().activeViewportMainModuleId).toBe("analysis-plots");
    expect(controller.get().viewportCompanion).toBeNull();
    expect(controller.get().suspendedViewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "beside",
    });
    expect(controller.get().focusedCenterPane).toBe("primary");

    controller.selectCenterTabForFocusedPane("field-map");
    expect(controller.get().activeViewportMainModuleId).toBe("field-map");
    expect(controller.get().viewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "beside",
    });
    expect(controller.get().suspendedViewportCompanion).toBeNull();
  });

  it("isCenterModuleVisible treats both primary and companion modules as visible", () => {
    const controller = new LayoutController(new EventBus<KernelEventMap>());
    expect(isCenterModuleVisible(null, "viewport-3d")).toBe(false);
    expect(isCenterModuleVisible(undefined, "viewport-3d")).toBe(false);
    expect(isCenterModuleVisible(controller.get(), "viewport-3d")).toBe(true);
    expect(isCenterModuleVisible(controller.get(), "field-map")).toBe(false);

    controller.openCenterSplit("beside", "field-map");
    expect(isCenterModuleVisible(controller.get(), "viewport-3d")).toBe(true);
    expect(isCenterModuleVisible(controller.get(), "field-map")).toBe(true);
    expect(isCenterModuleVisible(controller.get(), "analysis-plots")).toBe(false);

    controller.swapViewportSplit();
    expect(isCenterModuleVisible(controller.get(), "viewport-3d")).toBe(true);
    expect(isCenterModuleVisible(controller.get(), "field-map")).toBe(true);
  });
});

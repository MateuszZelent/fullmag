import { describe, expect, it, vi } from "vitest";

import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import type { ModuleManifest } from "../types";

import {
  ANALYZE_VIEWPORT_MODULE_ID,
  LAYOUT_OPEN_ANALYZE_COMMAND_ID,
  LayoutController,
  validCompanion,
} from "./LayoutController";
import {
  CURATED_SPLIT_PRESETS,
  availableCompanionModules,
  canPairAsViewportCompanion,
  countActiveWebGlViewports,
  isWebGlViewportModule,
  resolveSplitCompanionPresets,
  resolveViewportTabDisabledState,
  resolveViewportTabDisplayMeta,
  selectDefaultCompanionModule,
} from "./ViewportTabHost.model";

function makeManifest(id: string, title: string): ModuleManifest {
  return {
    id,
    title,
    version: "0.1.0",
    slots: ["viewport-main"],
    component: async () => ({ default: () => null }),
  };
}

describe("LayoutController Call A swap & Analyze isolation", () => {
  it("swaps primary <-> companion when selecting the active companion on Live tabs", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);

    layout.setActiveViewportMainModule("viewport-3d");
    layout.setViewportCompanion({ moduleId: "field-map", placement: "beside" });

    // Selecting the active companion swaps primary <-> companion instead of closing split.
    layout.setActiveViewportMainModule("field-map");
    expect(layout.get().activeViewportMainModuleId).toBe("field-map");
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "viewport-3d",
      placement: "beside",
    });

    // Swapping back preserves placement ("below").
    layout.setViewportCompanion({ moduleId: "viewport-3d", placement: "below" });
    layout.setActiveViewportMainModule("viewport-3d");
    expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "field-map",
      placement: "below",
    });
  });

  it("suspends live companion cleanly when activating analysis-plots and restores it on return to Live", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);

    layout.setActiveViewportMainModule("viewport-3d");
    layout.setViewportCompanion({ moduleId: "field-map", placement: "beside" });

    // Entering Analyze clears active live companion so AnalyzeStudioHost owns its own split.
    layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
    expect(layout.get().activeViewportMainModuleId).toBe("analysis-plots");
    expect(layout.get().viewportCompanion).toBeNull();
    expect(layout.get().suspendedViewportCompanion).toEqual({
      moduleId: "field-map",
      placement: "beside",
    });

    // Setting a companion while Analyze is active is rejected.
    layout.setViewportCompanion({ moduleId: "viewport-3d", placement: "beside" });
    expect(layout.get().viewportCompanion).toBeNull();

    // Returning to Live restores the suspended Live split cleanly.
    layout.setActiveViewportMainModule("viewport-3d");
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "field-map",
      placement: "beside",
    });
    expect(layout.get().suspendedViewportCompanion).toBeNull();
  });

  it("swaps suspended live split cleanly when returning from Analyze directly to the suspended companion tab", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);

    layout.setActiveViewportMainModule("viewport-3d");
    layout.setViewportCompanion({ moduleId: "field-map", placement: "beside" });
    layout.setActiveViewportMainModule("analysis-plots");

    // Returning directly to field-map swaps viewport-3d into companion!
    layout.setActiveViewportMainModule("field-map");
    expect(layout.get().activeViewportMainModuleId).toBe("field-map");
    expect(layout.get().viewportCompanion).toEqual({
      moduleId: "viewport-3d",
      placement: "beside",
    });
  });

  it("forbids pairing analysis-plots as companion on Live tabs", () => {
    expect(
      validCompanion({ moduleId: "analysis-plots", placement: "beside" }, "viewport-3d"),
    ).toBeNull();
    expect(
      validCompanion({ moduleId: "viewport-3d", placement: "beside" }, "analysis-plots"),
    ).toBeNull();
  });

  it("dispatches OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID (analysis.runs) from openSavedResults()", () => {
    const bus = new EventBus<KernelEventMap>();
    const executeCommand = vi.fn();
    const layout = new LayoutController(bus, { executeCommand });

    layout.openSavedResults();

    expect(executeCommand).toHaveBeenCalledTimes(1);
    expect(executeCommand).toHaveBeenCalledWith(
      LAYOUT_OPEN_ANALYZE_COMMAND_ID,
      expect.objectContaining({
        moduleId: "analysis.runs",
        source: expect.objectContaining({ kind: "saved-run" }),
      }),
    );
    expect(layout.get().activeViewportMainModuleId).toBe("analysis-plots");
    expect(layout.get().activeModuleTab).toBe("results");
    expect(layout.get().panelVisible.left).toBe(true);
  });
});

describe("ViewportTabHost.model Call A & session-mode contracts", () => {
  const allViewportModules = [
    makeManifest("viewport-3d", "3D View"),
    makeManifest("field-map", "2D Field Map"),
    makeManifest("live-charts", "Live Charts"),
    makeManifest("analysis-plots", "Analysis"),
  ];

  it("keeps CURATED_SPLIT_PRESETS strictly Live-only with zero analysis-plots pairs", () => {
    expect(CURATED_SPLIT_PRESETS.map((p) => p.id)).toEqual([
      "viewport-3d+field-map",
      "viewport-3d+live-charts",
      "field-map+live-charts",
    ]);
    for (const preset of CURATED_SPLIT_PRESETS) {
      expect(preset.primaryId).not.toBe("analysis-plots");
      expect(preset.companionId).not.toBe("analysis-plots");
    }
    const resolved = resolveSplitCompanionPresets(allViewportModules);
    expect(resolved).toHaveLength(3);
  });

  it("forbids analysis-plots companion pairing and preserves <= 1 WebGL context budget", () => {
    expect(isWebGlViewportModule("viewport-3d")).toBe(true);
    expect(isWebGlViewportModule("field-map")).toBe(false);
    expect(isWebGlViewportModule("live-charts")).toBe(false);
    expect(isWebGlViewportModule("analysis-plots")).toBe(false);

    expect(canPairAsViewportCompanion("viewport-3d", "field-map")).toBe(true);
    expect(canPairAsViewportCompanion("viewport-3d", "live-charts")).toBe(true);
    expect(canPairAsViewportCompanion("field-map", "live-charts")).toBe(true);
    expect(canPairAsViewportCompanion("viewport-3d", "analysis-plots")).toBe(false);
    expect(canPairAsViewportCompanion("analysis-plots", "viewport-3d")).toBe(false);
    expect(canPairAsViewportCompanion("analysis-plots", "field-map")).toBe(false);
    expect(canPairAsViewportCompanion("viewport-3d", "viewport-3d")).toBe(false);

    expect(availableCompanionModules(allViewportModules, "analysis-plots")).toEqual([]);
    expect(selectDefaultCompanionModule(allViewportModules, "analysis-plots")).toBeNull();
    expect(
      availableCompanionModules(allViewportModules, "viewport-3d").map((m) => m.id),
    ).toEqual(["field-map", "live-charts"]);

    expect(
      countActiveWebGlViewports(allViewportModules[0]!, allViewportModules[1]!),
    ).toBe(1);
    expect(
      countActiveWebGlViewports(allViewportModules[1]!, allViewportModules[2]!),
    ).toBe(0);
  });

  it("provides visible short domain-colored tab labels and disables Live tabs in non-live modes", () => {
    expect(resolveViewportTabDisplayMeta("viewport-3d", "3D")).toMatchObject({
      shortLabel: "3D View",
      domain: "blue",
      isLive: true,
    });
    expect(resolveViewportTabDisplayMeta("field-map", "2D")).toMatchObject({
      shortLabel: "2D View",
      domain: "teal",
      isLive: true,
    });
    expect(resolveViewportTabDisplayMeta("live-charts", "Charts")).toMatchObject({
      shortLabel: "Live Charts",
      domain: "green",
      isLive: true,
    });
    expect(resolveViewportTabDisplayMeta("analysis-plots", "Analysis")).toMatchObject({
      shortLabel: "Analyze",
      domain: "mauve",
      isLive: false,
    });

    for (const mode of ["empty-session", "project-readonly", "standalone-folder"] as const) {
      expect(resolveViewportTabDisabledState("viewport-3d", mode).disabled).toBe(true);
      expect(resolveViewportTabDisabledState("field-map", mode).disabled).toBe(true);
      expect(resolveViewportTabDisabledState("live-charts", mode).disabled).toBe(true);
      expect(resolveViewportTabDisabledState("analysis-plots", mode).disabled).toBe(false);
    }
    expect(resolveViewportTabDisabledState("viewport-3d", "live-session").disabled).toBe(false);
  });
});

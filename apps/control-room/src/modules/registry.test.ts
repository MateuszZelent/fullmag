import { describe, expect, it } from "vitest";

import { ANALYZE_MODULE_REGISTRY } from "@/kernel/analysis";

import { ALL_MODULES, resolveControlRoomModules } from "./registry";

describe("control room module registry", () => {
  it("registers Live Charts independently from Analyze Studio", () => {
    const centerModules = ALL_MODULES.filter((module) =>
      module.slots.includes("viewport-main"),
    );

    expect(centerModules.map((module) => [module.id, module.title])).toEqual([
      ["viewport-3d", "3D Viewport"],
      ["field-map", "2D View"],
      ["live-charts", "Live Charts"],
      ["analysis-plots", "Analyze"],
      ["script-editor", "Script"],
    ]);
    expect(
      ALL_MODULES.find((module) => module.id === "live-charts")?.contributes
        ?.commands?.map((command) => command.id),
    ).toEqual([
      "live-charts.open",
      "live-charts.follow",
      "live-charts.pause",
      "live-charts.fit",
      "live-charts.set-preset",
      "live-charts.set-selected-series",
      "live-charts.set-range",
      "live-charts.export.csv",
      "live-charts.export.tsv",
      "live-charts.export.png",
    ]);
  });

  it("retires legacy results-navigator, OPTIONAL_ANALYZE_MANIFESTS rail popovers, and monolithic analysis.postprocess in favor of modular Spec 36 §4 catalog definitions", () => {
    expect(
      ALL_MODULES.find((module) => module.id === "results-navigator"),
    ).toBeUndefined();
    expect(
      ALL_MODULES.filter((module) => module.slots.includes("panel-left")).map(
        (module) => module.id,
      ),
    ).toEqual(["explorer"]);

    // Stage 4 cutover: no legacy OPTIONAL_ANALYZE_MANIFESTS seeded into rail popovers,
    // and monolithic analysis.postprocess is retired from the active registry.
    expect(ANALYZE_MODULE_REGISTRY.listOptionalManifests()).toEqual([]);
    expect(ANALYZE_MODULE_REGISTRY.getManifest("analysis.postprocess")).toBeUndefined();
    expect(ANALYZE_MODULE_REGISTRY.getDefinition("analysis.postprocess")).toBeUndefined();

    // Spec 36 §4 modular successors live declaratively in listDefinitions().
    const defIds = ANALYZE_MODULE_REGISTRY.listDefinitions().map((d) => d.id);
    for (const successor of [
      "analysis.fft-spectrum",
      "analysis.analytical-study",
      "analysis.comparison",
      "analysis.space-time-fft",
      "analysis.stft",
      "analysis.sweep-map",
      "analysis.mfm-lift-scan",
      "analysis.core-tracking",
      "analysis.report-export",
    ] as const) {
      expect(defIds).toContain(successor);
    }
  });

  it("keeps Live Charts and Script Editor when 3D is disabled", () => {
    const ids = resolveControlRoomModules({ disableViewport3D: true }).map(
      (module) => module.id,
    );
    expect(ids).toContain("live-charts");
    expect(ids).toContain("script-editor");
    expect(
      ALL_MODULES.find((module) => module.id === "script-editor")?.contributes
        ?.commands?.map((command) => command.id),
    ).toEqual([
      "script-editor.open",
      "script-editor.toggle-wrap",
      "script-editor.toggle-diff",
      "script-editor.apply",
      "script-editor.save",
    ]);
  });
});

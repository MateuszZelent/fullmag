import { describe, expect, it } from "vitest";

import { ANALYZE_MODULE_REGISTRY } from "@/kernel/analysis";

import { OPTIONAL_ANALYZE_MANIFESTS } from "./analysis-postprocess/optionalPluginsCatalog";
import { ALL_MODULES, resolveControlRoomModules } from "./registry";

describe("control room module registry", () => {
  it("registers Live Charts independently from Analyze Studio", () => {
    const centerModules = ALL_MODULES.filter((module) =>
      module.slots.includes("viewport-main"),
    );

    expect(centerModules.map((module) => [module.id, module.title])).toEqual(
      expect.arrayContaining([
        ["live-charts", "Live Charts"],
        ["analysis-plots", "Analyze"],
      ]),
    );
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

  it("retires legacy results-navigator and seeds optional Analyze Studio manifests", () => {
    expect(
      ALL_MODULES.find((module) => module.id === "results-navigator"),
    ).toBeUndefined();
    expect(
      ALL_MODULES.filter((module) => module.slots.includes("panel-left")).map(
        (module) => module.id,
      ),
    ).toEqual(["explorer"]);

    const optionalManifests = ANALYZE_MODULE_REGISTRY.listOptionalManifests();
    expect(optionalManifests.length).toBeGreaterThanOrEqual(
      OPTIONAL_ANALYZE_MANIFESTS.length,
    );
    for (const manifest of OPTIONAL_ANALYZE_MANIFESTS) {
      expect(ANALYZE_MODULE_REGISTRY.getManifest(manifest.id)).toMatchObject({
        id: manifest.id,
        core: false,
      });
      expect(ANALYZE_MODULE_REGISTRY.isOptionalModuleEnabled(manifest.id)).toBe(
        false,
      );
    }
  });

  it("keeps Live Charts when 3D is disabled", () => {
    expect(
      resolveControlRoomModules({ disableViewport3D: true }).map(
        (module) => module.id,
      ),
    ).toContain("live-charts");
  });
});

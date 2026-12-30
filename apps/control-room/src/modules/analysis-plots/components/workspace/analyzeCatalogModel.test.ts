import { describe, expect, it } from "vitest";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYZE_STARTER_TEMPLATES,
} from "@/kernel/analysis";

import {
  buildAnalyzeCatalogGroups,
  filterCatalogAnalyticalModels,
  filterCatalogTemplates,
} from "./analyzeCatalogModel";

describe("analyzeCatalogModel (Stage 1C)", () => {
  it("groups catalog modules by category, filters by name/quantity/method, and surfaces explicit unavailability reasons", () => {
    const definitions = ANALYZE_MODULE_REGISTRY.listDefinitions();

    // Without any source, Analytical Study is available while Space-Time FFT explains missing source
    const emptyGroups = buildAnalyzeCatalogGroups(
      definitions,
      {
        activeSource: null,
        capabilities: null,
        datasets: null,
      },
      "",
    );
    const allItems = emptyGroups.flatMap((g) => g.items);
    // Stage 4 cutover: retired monolithic analysis.postprocess & legacy bridges are absent from catalog.
    expect(allItems.some((i) => i.definition.id === "analysis.postprocess")).toBe(false);
    expect(allItems.some((i) => i.definition.isLegacyBridge)).toBe(false);
    const analytical = allItems.find((i) => i.definition.id === "analysis.analytical-study");
    const stfft = allItems.find((i) => i.definition.id === "analysis.space-time-fft");
    expect(analytical?.availability.status).toBe("available");
    expect(stfft?.availability.status).toBe("unavailable");
    expect(stfft?.availability.reason).toBeTruthy();

    // Search by physical quantity (`f_of_kx_ky`) finds Spin Waves & Analytical Study
    const byQuantity = buildAnalyzeCatalogGroups(
      definitions,
      { activeSource: null, capabilities: null, datasets: null },
      "f_of_kx_ky",
    );
    const ids = byQuantity.flatMap((g) => g.items.map((i) => i.definition.id));
    expect(ids).toContain("analysis.space-time-fft");
    expect(ids).toContain("analysis.dispersion");
  });

  it("filters starter templates and analytical models cleanly", () => {
    const sw = filterCatalogTemplates(ANALYZE_STARTER_TEMPLATES, "skyrmion");
    expect(sw.map((t) => t.templateId)).toEqual(["template.skyrmion-dynamics"]);

    const models = filterCatalogAnalyticalModels(
      [
        {
          modelId: "kittel_fmr",
          modelVersion: "1.0.0",
          title: "Kittel FMR",
          category: "fmr",
          outputQuantities: ["f0_scalar", "f_of_H"],
          supportsEvaluate: true,
          supportsFit: true,
          supportsValidate: true,
          supportsParameterSweep: true,
        },
        {
          modelId: "kalinikos_slavin",
          modelVersion: "1.0.0",
          title: "Kalinikos–Slavin Dispersion",
          category: "spin-waves",
          outputQuantities: ["f_of_k", "f_of_kx_ky"],
          supportsEvaluate: true,
          supportsFit: true,
          supportsValidate: true,
          supportsParameterSweep: true,
        },
      ],
      "f_of_k",
    );
    expect(models.map((m) => m.modelId)).toEqual(["kalinikos_slavin"]);
  });
});

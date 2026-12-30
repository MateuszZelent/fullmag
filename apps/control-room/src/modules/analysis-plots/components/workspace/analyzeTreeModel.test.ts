import { describe, expect, it } from "vitest";

import { createAnalyzeWorkspaceStore } from "@/kernel/analysis";
import {
  buildAnalyzeTreeProjection,
  computeNextTreeRowIndex,
} from "./analyzeTreeModel";

describe("analyzeTreeModel (Stage 1C)", () => {
  it("projects Data Sources, Analytical Models, and Analyses and preserves ancestor folder & instance paths during search", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(
      {
        kind: "saved-run",
        id: "saved-run:py-1",
        runId: "py-1",
        label: "Permalloy Thin Film",
        discretization: "fdm",
      },
      { revision: "r1" },
    );

    const model = store.createAnalyticalModelInstance({
      modelId: "kalinikos_slavin",
      modelVersion: "1.0.0",
      formulationId: "bv_de_slab",
      label: "Kalinikos–Slavin DE",
    });

    const outer = store.createFolder({ label: "Spin Waves", section: "analyses" });
    const inner = store.createFolder({
      label: "DE Geometry",
      section: "analyses",
      parentFolderId: outer.folderId,
    });
    const inst = store.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "Layer 1 FFT",
      folderId: inner.folderId,
      sourceId: "saved-run:py-1",
      views: [
        {
          viewId: "v-spec",
          kind: "spectrum",
          label: "Power Spectrum",
          outputKey: "spectrum",
          requiresCompute: true,
        },
      ],
      activeViewId: "v-spec",
    });
    store.attachAnalyticalReference(inst.instanceId, {
      referenceId: "ref-ks",
      label: "Kalinikos Reference",
      bindingMode: "link",
      quantityKind: "f_of_k",
      targetModelInstanceId: model.modelInstanceId,
      presentation: { visible: true, lineStyle: "dashed" },
      status: "draft",
      applicabilityStatus: "unknown",
      applicabilityReasons: [],
      evaluatedRevision: 0,
    });

    // Unfiltered projection has all 3 sections
    const full = buildAnalyzeTreeProjection(store.get(), new Set([inst.instanceId]));
    expect(full.sections.map((s) => s.title)).toEqual([
      "Data Sources",
      "Analytical Models",
      "Analyses",
    ]);
    expect(full.sections[0]?.rows.map((r) => r.label)).toEqual(["Permalloy Thin Film"]);
    expect(full.sections[1]?.rows.map((r) => r.label)).toEqual(["Kalinikos–Slavin DE"]);
    expect(full.sections[2]?.rows.map((r) => `${r.depth}:${r.label}`)).toEqual([
      "0:Spin Waves",
      "1:DE Geometry",
      "2:Layer 1 FFT",
      "3:Power Spectrum",
      "3:Kalinikos Reference",
    ]);

    // Searching for a leaf reference keeps EVERY ancestor folder + instance along its path
    store.setSearchQuery("Kalinikos Reference");
    const filtered = buildAnalyzeTreeProjection(store.get());
    expect(filtered.sections[2]?.rows.map((r) => `${r.kind}:${r.label}`)).toEqual([
      "folder:Spin Waves",
      "folder:DE Geometry",
      "analysis-instance:Layer 1 FFT",
      "analysis-reference:Kalinikos Reference",
    ]);
  });

  it("computes keyboard navigation steps cleanly across tree rows", () => {
    expect(computeNextTreeRowIndex(0, 5, "ArrowDown")).toBe(1);
    expect(computeNextTreeRowIndex(4, 5, "ArrowDown")).toBe(4);
    expect(computeNextTreeRowIndex(2, 5, "ArrowUp")).toBe(1);
    expect(computeNextTreeRowIndex(0, 5, "ArrowUp")).toBe(0);
    expect(computeNextTreeRowIndex(3, 5, "Home")).toBe(0);
    expect(computeNextTreeRowIndex(1, 5, "End")).toBe(4);
    expect(computeNextTreeRowIndex(0, 0, "ArrowDown")).toBeNull();
  });
});

import { describe, expect, it } from "vitest";

import { createAnalyzeWorkspaceStore } from "@/kernel/analysis";
import {
  buildAnalyzeTreeProjection,
  computeNextTreeRowIndex,
} from "./analyzeTreeModel";

describe("analyzeTreeModel (3-section Analyze Studio + Shared Data Sources)", () => {
  it("projects Shared Data Sources alongside Solver Results, Postprocessing, and Analytical Studies while preserving ancestor paths during search", () => {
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

    store.setSolverResults([
      {
        nodeId: "saved-run:py-1::eig-1",
        sourceId: "saved-run:py-1",
        stageId: "eig-1",
        stageKind: "eigenmodes",
        label: "Eigensolve · Free Layer",
        entryIndex: 0,
        enabled: true,
        status: "ready",
        isMultiK: true,
        fieldRetentionPolicy: "all",
        targetModuleId: "analysis.eigensolve",
        isArchiveBacked: false,
        products: [
          {
            productId: "eigenfrequencies",
            label: "Eigenfrequencies",
            kind: "eigenfrequencies",
            status: "ready",
          },
          {
            productId: "modal_dispersion",
            label: "Modal Dispersion",
            kind: "modal_dispersion",
            status: "ready",
          },
        ],
      },
    ]);

    const model = store.createAnalyticalModelInstance({
      modelId: "dispersion.kalinikos_slavin",
      modelVersion: "2.0.0",
      formulationId: "diagonal_unpinned",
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

    // Unfiltered projection has Shared Data Sources + 3 working sections
    const full = buildAnalyzeTreeProjection(
      store.get(),
      new Set([inst.instanceId, "saved-run:py-1::eig-1"]),
    );
    expect(full.sourceRows.map((r) => r.label)).toEqual(["Permalloy Thin Film"]);
    expect(full.sections.map((s) => s.title)).toEqual([
      "Solver Results",
      "Postprocessing",
      "Analytical Studies",
    ]);
    expect(full.sections[0]?.rows.map((r) => `${r.depth}:${r.label}`)).toEqual([
      "0:Eigensolve · Free Layer · Multi-k",
      "1:Eigenfrequencies",
      "1:Modal Dispersion",
    ]);
    expect(full.sections[1]?.rows.map((r) => `${r.depth}:${r.label}`)).toEqual([
      "0:Spin Waves",
      "1:DE Geometry",
      "2:Layer 1 FFT",
      "3:Power Spectrum",
      "3:Kalinikos Reference",
    ]);
    expect(full.sections[2]?.rows.map((r) => r.label)).toEqual(["Kalinikos–Slavin DE"]);

    // Searching for a leaf reference keeps EVERY ancestor folder + instance along its path
    store.setSearchQuery("Kalinikos Reference");
    const filtered = buildAnalyzeTreeProjection(store.get());
    expect(filtered.sections[1]?.rows.map((r) => `${r.kind}:${r.label}`)).toEqual([
      "folder:Spin Waves",
      "folder:DE Geometry",
      "analysis-instance:Layer 1 FFT",
      "analysis-reference:Kalinikos Reference",
    ]);

    // Searching for a solver product preserves its parent stage row
    store.setSearchQuery("Modal Dispersion");
    const solverFiltered = buildAnalyzeTreeProjection(store.get());
    expect(solverFiltered.sections[0]?.rows.map((r) => `${r.kind}:${r.label}`)).toEqual([
      "solver-stage:Eigensolve · Free Layer · Multi-k",
      "solver-product:Modal Dispersion",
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

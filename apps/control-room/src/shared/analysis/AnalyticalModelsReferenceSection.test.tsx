import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import type {
  AnalyticalModelInstance,
  AnalyticalReferenceBinding,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import {
  TEST_KITTEL_MANIFEST,
  TEST_KS_MANIFEST,
} from "@/shared/domain/analysis/analyticalStudyModel.test";

import { AnalyticalModelsReferenceSection } from "./AnalyticalModelsReferenceSection";

const PROJECT_KITTEL: AnalyticalModelInstance = {
  modelInstanceId: "model-kittel-1",
  modelId: "fmr.kittel",
  modelVersion: "1.0.0",
  label: "Kittel · Free Layer",
  folderId: null,
  sortOrder: 0,
  formulationId: "uniform_saturated",
  enabledEffects: ["demagnetization_shape"],
  draftParams: { Ms: 140000, B_ext: 0.1, Ku: 0 },
  committedParams: { Ms: 140000, B_ext: 0.1, Ku: 0 },
  executionMode: "evaluate",
  fitParameterModes: {},
  samplingSpec: {},
  computeRevision: 1,
  status: "ready",
  staleReason: null,
  resultDatasetId: null,
  provenance: {
    modelId: "fmr.kittel",
    modelVersion: "1.0.0",
    implementationVersion: "0.1.0",
    formulationId: "uniform_saturated",
    enabledEffects: ["demagnetization_shape"],
    effectiveParametersSi: { Ms: 140000, B_ext: 0.1 },
    samplingSpec: {},
    publications: [],
    implementationValidationStatus: "verified_publication_reproduction",
    applicabilityStatus: "approximation",
    applicabilityReasons: ["Finite lateral confinement neglected"],
  },
  presentation: { visible: true },
  lastError: null,
  createdAtIso: "2026-12-30T00:00:00.000Z",
  updatedAtIso: "2026-12-30T00:00:00.000Z",
};

describe("AnalyticalModelsReferenceSection", () => {
  it("matches compatible models strictly from manifest quantities, separates Validation vs Applicability, and supports Link/Copy/Pin", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const onLinkModel = vi.fn();
    const onCopyModel = vi.fn();
    const onPresentationChange = vi.fn();

    const attachedRef: AnalyticalReferenceBinding = {
      referenceId: "ref-1",
      label: "Kittel · Free Layer",
      bindingMode: "link",
      quantityKind: "f0_scalar",
      targetModelInstanceId: "model-kittel-1",
      presentation: { visible: true, lineStyle: "dashed" },
      status: "ready",
      applicabilityStatus: "approximation",
      applicabilityReasons: ["Finite lateral confinement neglected"],
      evaluatedRevision: 1,
    };

    try {
      await act(async () => {
        root.render(
          <AnalyticalModelsReferenceSection
            acceptedReferenceQuantities={["f0_scalar"]}
            catalogManifests={[TEST_KITTEL_MANIFEST, TEST_KS_MANIFEST]}
            onCopyModel={onCopyModel}
            onLinkModel={onLinkModel}
            onPresentationChange={onPresentationChange}
            projectModels={[PROJECT_KITTEL]}
            references={[attachedRef]}
          />,
        );
      });

      const text = container.textContent;
      // Only fmr.kittel matches `f0_scalar` (KS outputs `f_of_k`/`f_of_kx_ky`, so it is NOT matched!).
      expect(text).toContain("1 compatible");
      expect(text).toContain("Validation Status");
      expect(text).toContain("Verified publication reproduction");
      expect(text).toContain("Applicability Status");
      expect(text).toContain("Approximation");
      expect(text).toContain("Finite lateral confinement neglected");

      const linkBtn = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.includes("Link existing model"),
        "Link existing model button",
      );
      const copyBtn = findElement(
        container,
        (el) =>
          el.tagName === "BUTTON" && el.textContent.includes("Create independent copy"),
        "Create independent copy button",
      );

      await act(async () => {
        linkBtn.click();
        copyBtn.click();
      });

      expect(onLinkModel).toHaveBeenCalledWith(PROJECT_KITTEL, "f0_scalar");
      expect(onCopyModel).toHaveBeenCalledWith(PROJECT_KITTEL, "f0_scalar");

      // Display-only toggle calls onPresentationChange (never marks host stale)
      const hideBtn = findElement(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("aria-label") === "Hide Kittel · Free Layer",
        "Hide reference button",
      );
      await act(async () => {
        hideBtn.click();
      });
      expect(onPresentationChange).toHaveBeenCalledWith("ref-1", { visible: false });
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

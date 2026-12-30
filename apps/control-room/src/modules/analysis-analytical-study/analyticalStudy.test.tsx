import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

vi.mock("echarts", () => ({
  init: vi.fn(() => ({
    dispose: vi.fn(),
    off: vi.fn(),
    on: vi.fn(),
    resize: vi.fn(),
    setOption: vi.fn(),
  })),
}));

import {
  createAnalyzeWorkspaceStore,
  createDerivedDatasetRegistry,
} from "@/kernel/analysis";
import {
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import {
  buildAnalyticalDerivedDatasetRecipe,
  toScientificModelProvenance,
  type EvaluateResultDto,
  type FitResultDto,
  type ProjectAnalyticalModelSnapshot,
  type ValidateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import { createLinkedReferenceBinding } from "@/shared/domain/analysis/comparisonModel";
import {
  TEST_KITTEL_MANIFEST,
  TEST_KS_MANIFEST,
} from "@/shared/domain/analysis/analyticalStudyModel.test";

import {
  AnalyticalStudyWorkspace,
  type AnalyticalStudyExecutionClient,
} from "./analyticalStudyWorkspace";

const KS_SURFACE_RESULT: EvaluateResultDto = {
  quantity: "f_of_kx_ky",
  payload: {
    kind: "surface2_d",
    x_label: "Wavevector kx",
    x_unit_si: "rad/m",
    y_label: "Wavevector ky",
    y_unit_si: "rad/m",
    z_label: "Frequency f",
    z_unit_si: "Hz",
    grids: [
      {
        branch_id: "ks_n0",
        label: "Kalinikos–Slavin n = 0",
        x_si: [-10e6, 0, 10e6],
        y_si: [-10e6, 0, 10e6],
        z_si: [9e9, 8e9, 9e9, 10e9, 7.5e9, 10e9, 9e9, 8e9, 9e9],
      },
    ],
  },
  provenance: {
    model_id: TEST_KS_MANIFEST.model_id,
    model_version: TEST_KS_MANIFEST.model_version,
    contract_version: TEST_KS_MANIFEST.contract_version,
    implementation_version: "0.1.0",
    formulation_id: "diagonal_unpinned",
    enabled_effects: ["dipole_exchange"],
    effective_parameters_si: { Ms: 800000, Aex: 13e-12, thickness_m: 50e-9 },
    sampling: {},
    publications: TEST_KS_MANIFEST.publications,
    implementation_validation_status: "verified_publication_reproduction",
    applicability_status: "compatible",
    input_sha256: "ks-surface-sha",
  },
};

describe("AnalyticalStudyWorkspace (Stage 1E & 1F standalone workspace, 7-tab card, Evaluate/Fit/Validate)", () => {
  it("works in empty workspace, renders 7-tab Model Card, saves & reopens project copy without My Models, and renders KS 3D Canvas2D surface (0 WebGL)", async () => {
    const evaluate = vi.fn(async () => KS_SURFACE_RESULT);
    const fit = vi.fn(async (): Promise<FitResultDto> => ({
      quantity: "f_of_H",
      branch_id: "kittel_f0",
      fitted_parameters_si: { Ms: 152000 },
      parameter_uncertainties_si: { Ms: 420 },
      rmse_si: 1.2e6,
      max_abs_error_si: 2.1e6,
      r_squared: 0.9998,
      iterations: 6,
      converged: true,
      x_si: [0.05, 0.1, 0.2],
      fitted_y_si: [2.8e9, 4.9e9, 8.7e9],
      residuals_si: [0, 0, 0],
      provenance: KS_SURFACE_RESULT.provenance,
    }));
    const validate = vi.fn(async (): Promise<ValidateResultDto> => ({
      quantity: "f_of_H",
      branch_id: "kittel_f0",
      sample_count: 3,
      rmse_si: 1e6,
      max_abs_error_si: 2e6,
      mean_relative_error: 0.002,
      max_relative_error: 0.004,
      tolerance_rel: 0.05,
      within_tolerance: true,
      x_si: [0.05, 0.1, 0.2],
      simulation_y_si: [2.8e9, 4.9e9, 8.7e9],
      model_y_si: [2.8e9, 4.9e9, 8.7e9],
      residuals_si: [0, 0, 0],
      applicability: {
        status: "approximation",
        reasons: ["Thickness 50 nm near dipole-exchange crossover"],
        checked_assumptions: ["thin_film"],
      },
      provenance: KS_SURFACE_RESULT.provenance,
    }));

    const executionClient: AnalyticalStudyExecutionClient = { evaluate, fit, validate };
    let savedSnapshot: ProjectAnalyticalModelSnapshot | null = null;

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <AnalyticalStudyWorkspace
            executionClient={executionClient}
            manifests={[TEST_KS_MANIFEST, TEST_KITTEL_MANIFEST]}
            onSaveToProject={(snap) => {
              savedSnapshot = snap;
            }}
          />,
        );
      });

      // Zero auto-evaluate on mount!
      expect(evaluate).toHaveBeenCalledTimes(0);

      // Verify all 7 manifest-driven Model Card tabs are present
      const cardText = container.textContent;
      for (const tabLabel of [
        "Overview",
        "Parameters",
        "Equations",
        "Assumptions",
        "Publications",
        "Validation",
        "Python",
      ]) {
        expect(cardText).toContain(tabLabel);
      }

      // Click Evaluate -> renders surface2_d for Kalinikos-Slavin (0 publication-name branches!)
      const evalBtn = findElement(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("data-slot") === "button" &&
          el.textContent.trim() === "Evaluate",
        "Evaluate button",
      );
      await act(async () => {
        evalBtn.click();
      });
      expect(evaluate).toHaveBeenCalledTimes(1);
      expect(evaluate.mock.calls[0]![0]).toBe("dispersion.kalinikos_slavin");

      // Switch surface2_d view to 3D Surface (Canvas2D, 0 WebGL!)
      const surface3dBtn = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "3D Surface",
        "3D Surface toggle",
      );
      await act(async () => {
        surface3dBtn.click();
      });
      const canvas3d = findElement(
        container,
        (el) => el.tagName === "CANVAS",
        "Canvas2D 3D surface canvas",
      );
      expect(canvas3d).toBeDefined();
      expect(container.textContent).toContain("Canvas2D, 0 WebGL");

      // Save self-contained project copy
      const saveBtn = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.includes("Save to Project"),
        "Save to Project button",
      );
      await act(async () => {
        saveBtn.click();
      });
      expect(savedSnapshot).not.toBeNull();

      // Reopen cleanly with ZERO library manifests (no My Models access!)
      await act(async () => {
        root.render(
          <AnalyticalStudyWorkspace
            executionClient={executionClient}
            manifests={[]}
            savedProjectSnapshot={savedSnapshot}
          />,
        );
      });
      expect(container.textContent).toContain("Kalinikos–Slavin Dipole-Exchange Spin Waves");
      expect(container.textContent).toContain("Evaluated Output · f_of_kx_ky");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("syncs bound AnalyticalModelInstance edits and Evaluate lifecycle directly with AnalyzeWorkspaceStore & DerivedDatasetRegistry", async () => {
    const kittelEvalResult: EvaluateResultDto = {
      quantity: "f0_scalar",
      payload: {
        kind: "scalar",
        branch_id: "kittel_f0",
        value_si: 8.88e9,
        unit_si: "Hz",
        label: "Kittel f0",
      },
      provenance: {
        model_id: TEST_KITTEL_MANIFEST.model_id,
        model_version: TEST_KITTEL_MANIFEST.model_version,
        contract_version: TEST_KITTEL_MANIFEST.contract_version,
        implementation_version: "0.1.0",
        formulation_id: "uniform_saturated",
        enabled_effects: [],
        effective_parameters_si: { Ms: 800000, B_ext: 0.1 },
        sampling: {},
        publications: TEST_KITTEL_MANIFEST.publications,
        implementation_validation_status: "verified_publication_reproduction",
        applicability_status: "compatible",
        input_sha256: "kittel-bound-sha",
      },
    };
    const evaluate = vi.fn(async () => kittelEvalResult);
    const executionClient: AnalyticalStudyExecutionClient = {
      evaluate,
      fit: vi.fn(),
      validate: vi.fn(),
    };

    const workspace = createAnalyzeWorkspaceStore();
    const derived = createDerivedDatasetRegistry();
    const model = workspace.createAnalyticalModelInstance({
      modelInstanceId: "ws-kittel-1",
      modelId: TEST_KITTEL_MANIFEST.model_id,
      modelVersion: TEST_KITTEL_MANIFEST.model_version,
      contractVersion: TEST_KITTEL_MANIFEST.contract_version,
      label: "Kittel · Permalloy",
      formulationId: "uniform_saturated",
      draftParams: { Ms: 800000, B_ext: 0.1 },
      samplingSpec: { quantity: "f0_scalar" },
    });

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const renderBound = async () => {
      const currentModel = workspace
        .get()
        .analyticalModels.find((m) => m.modelInstanceId === model.modelInstanceId)!;
      const cachedEval = currentModel.resultDatasetId
        ? (derived.getPayloadForDataset<EvaluateResultDto>(currentModel.resultDatasetId) ?? null)
        : null;
      await act(async () => {
        root.render(
          <AnalyticalStudyWorkspace
            boundEvaluateResult={cachedEval}
            boundModelInstance={currentModel}
            executionClient={executionClient}
            manifests={[TEST_KITTEL_MANIFEST]}
            onBoundDraftChange={(nextDraft) => {
              workspace.updateAnalyticalModelDraft(currentModel.modelInstanceId, {
                formulationId: nextDraft.formulationId,
                enabledEffects: nextDraft.enabledEffects,
                draftParams: nextDraft.parametersSi,
                samplingSpec: {
                  ...(nextDraft.sampling as Readonly<Record<string, unknown>>),
                  quantity: nextDraft.quantity,
                },
              });
            }}
            onBoundEvaluateBegin={(attemptId) => {
              workspace.beginAnalyticalModelCompute(currentModel.modelInstanceId, {
                attemptId,
                operation: "evaluate",
              });
            }}
            onBoundEvaluateComplete={(attemptId, res, d) => {
              const ds = derived.register({
                id: `derived:model:${currentModel.modelInstanceId}:${res.quantity}:${res.provenance.input_sha256}`,
                cacheKey: res.provenance.input_sha256,
                label: currentModel.label,
                parentSourceId: currentModel.modelInstanceId,
                parentSourceKind: "standalone-file",
                producerInstanceId: currentModel.modelInstanceId,
                outputId: res.quantity,
                outputRevision: currentModel.computeRevision + 1,
                datasetKind: "fmr_spectrum",
                recipe: buildAnalyticalDerivedDatasetRecipe(d.modelId, res.quantity),
                payload: res,
              });
              workspace.markAnalyticalModelComputed(currentModel.modelInstanceId, {
                attemptId,
                resultDatasetId: ds.id,
                provenance: toScientificModelProvenance(res.provenance),
              });
            }}
          />,
        );
      });
    };

    try {
      await renderBound();
      expect(container.textContent).toContain("Kittel · Permalloy");
      expect(container.textContent).toContain("Draft");

      // Click Evaluate -> persists into DerivedDatasetRegistry & marks Ready!
      const evalBtn = findElement(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("data-slot") === "button" &&
          el.textContent.trim() === "Evaluate",
        "Evaluate button",
      );
      await act(async () => {
        evalBtn.click();
      });
      await renderBound();

      const computedModel = workspace
        .get()
        .analyticalModels.find((m) => m.modelInstanceId === model.modelInstanceId)!;
      expect(evaluate).toHaveBeenCalledTimes(1);
      expect(computedModel.status).toBe("ready");
      expect(container.textContent).toContain("8.8800 GHz");

      // Attach a Linked FFT consumer to the Ready model, then edit Ms -> BOTH model & Linked ref turn Stale!
      const fftConsumer = workspace.createDraftInstance({
        instanceId: "ws-fft-consumer",
        moduleId: "analysis.fft-spectrum",
        label: "FFT · Free Layer",
        analyticalRefs: [
          createLinkedReferenceBinding({
            referenceId: "ref-link-kittel",
            modelInstance: computedModel,
            quantityKind: "f0_scalar",
          }),
        ],
      });
      workspace.updateAnalyticalModelDraft(model.modelInstanceId, {
        draftParams: { Ms: 950000, B_ext: 0.1 },
      });
      await renderBound();
      expect(container.textContent).toContain("Stale");
      const consumer = workspace
        .get()
        .instances.find((i) => i.instanceId === fftConsumer.instanceId)!;
      expect(consumer.analyticalRefs[0]?.status).toBe("stale");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

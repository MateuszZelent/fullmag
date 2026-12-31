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

import { KernelContext } from "@/kernel/KernelContext";
import {
  createAnalyzeWorkspaceStore,
  createDerivedDatasetRegistry,
} from "@/kernel/analysis";
import type { KernelApi } from "@/kernel/types";
import {
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import {
  buildAnalyticalDerivedDatasetRecipe,
  toScientificModelProvenance,
  type EvaluateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import {
  createLinkedReferenceBinding,
  type ComparisonSeriesEntry,
} from "@/shared/domain/analysis/comparisonModel";
import type { TrajectoryPostprocessResultWithTarget } from "@/shared/domain/analysis/targetScopeModel";

import {
  ComparisonWorkspace,
  WorkspaceBoundComparisonWorkspace,
} from "./comparisonWorkspace";

const FFT_SERIES: ComparisonSeriesEntry = {
  entryId: "fft-1",
  label: "FFT · Free Layer",
  sourceKind: "instance_output",
  provenanceLabel: "FFT Spectrum rev 1",
  status: "ready",
  availability: { state: "ready" },
  presentation: { visible: true, lineStyle: "solid" },
  payload: {
    kind: "curve_1d",
    xAxis: "frequency_hz",
    yAxis: "custom",
    xLabel: "Frequency f",
    xUnitSi: "Hz",
    yLabel: "PSD",
    yUnitSi: "1/Hz",
    quantityKind: "fft_psd",
    normalization: "psd_one_sided",
    sampleIds: ["b0", "b1", "b2"],
    xSi: [5e9, 8.88e9, 15e9],
    ySi: [0.01, 1.0, 0.02],
  },
};

const KS_SERIES: ComparisonSeriesEntry = {
  entryId: "ks-1",
  label: "Kalinikos–Slavin f(k)",
  sourceKind: "analytical_model",
  bindingMode: "link",
  provenanceLabel: "dispersion.kalinikos_slavin",
  status: "ready",
  availability: { state: "ready" },
  presentation: { visible: true, lineStyle: "dashed" },
  payload: {
    kind: "curve_1d",
    xAxis: "wavevector_rad_per_m",
    yAxis: "frequency_hz",
    xLabel: "Wavevector k",
    xUnitSi: "rad/m",
    yLabel: "Frequency f",
    yUnitSi: "Hz",
    quantityKind: "f_of_k",
    normalization: "absolute_si",
    sampleIds: ["k0", "k1", "k2"],
    xSi: [0, 5e6, 10e6],
    ySi: [8.1e9, 9.3e9, 10.7e9],
  },
};

const SIM_DISPERSION_SERIES: ComparisonSeriesEntry = {
  entryId: "sim-disp",
  label: "Simulation Dispersion f(k)",
  sourceKind: "simulation_data",
  provenanceLabel: "Space-Time FFT rev 2",
  status: "ready",
  availability: { state: "ready" },
  presentation: { visible: true, lineStyle: "solid" },
  payload: {
    kind: "curve_1d",
    xAxis: "wavevector_rad_per_m",
    yAxis: "frequency_hz",
    xLabel: "Wavevector k",
    xUnitSi: "rad/m",
    yLabel: "Frequency f",
    yUnitSi: "Hz",
    quantityKind: "f_of_k",
    normalization: "absolute_si",
    sampleIds: ["k0", "k1", "k2"],
    xSi: [0, 5e6, 10e6],
    ySi: [8.0e9, 9.2e9, 10.6e9],
  },
};

const KITTEL_F0_MARKER: ComparisonSeriesEntry = {
  entryId: "f0-marker",
  label: "Kittel f0",
  sourceKind: "analytical_model",
  bindingMode: "pin",
  provenanceLabel: "fmr.kittel (Pinned)",
  status: "ready",
  availability: { state: "ready" },
  presentation: { visible: true, lineStyle: "dashed" },
  payload: {
    kind: "scalar_marker",
    axis: "frequency_hz",
    label: "Kittel f0",
    unitSi: "Hz",
    valueSi: 8.88e9,
    quantityKind: "f0_scalar",
    suppliesAmplitude: false,
  },
};

describe("ComparisonWorkspace (Stage 1E & 1F UI blockers, markers, and explicit difference)", () => {
  it("blocks incompatible f(k) overlay on FFT frequency axis with explicit reason", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(<ComparisonWorkspace entries={[FFT_SERIES, KS_SERIES]} />);
      });
      const text = container.textContent;
      expect(text).toContain("Blocked");
      expect(text).toContain("incompatible_x_axis");
      expect(text).toContain("Overlaying them is blocked");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("shows f0_scalar as a frequency marker without amplitude and computes explicit difference for KS f(k) vs Sim f(k)", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      // 1. FFT + Kittel f0 marker (valid overlay, marker never fakes amplitude)
      await act(async () => {
        root.render(<ComparisonWorkspace entries={[FFT_SERIES, KITTEL_F0_MARKER]} />);
      });
      expect(container.textContent).toContain("Compatible");
      expect(container.textContent).toContain("Frequency marker (no amplitude)");

      // 2. Stage 1F: KS f(k) vs Simulation Dispersion f(k) -> compatible + explicit Compute Difference!
      await act(async () => {
        root.render(<ComparisonWorkspace entries={[SIM_DISPERSION_SERIES, KS_SERIES]} />);
      });
      expect(container.textContent).toContain("Compatible");

      const diffBtn = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent.includes("Compute Difference"),
        "Compute Difference button",
      );
      await act(async () => {
        diffBtn.click();
      });
      expect(container.textContent).toContain("3 aligned points");
      expect(container.textContent).toContain("RMSE:");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("wires WorkspaceBoundComparisonWorkspace live to AnalyzeWorkspaceStore and reflects Stale on linked model edits", async () => {
    const workspace = createAnalyzeWorkspaceStore();
    const derivedDatasets = createDerivedDatasetRegistry();

    const fft = workspace.createDraftInstance({
      instanceId: "cmp-fft-1",
      moduleId: "analysis.fft-spectrum",
      label: "FFT · Free Layer",
    });
    const fftResult: TrajectoryPostprocessResultWithTarget = {
      cache_key: "cmp-ck-1",
      cached: false,
      operation: "temporal_fft",
      frequencies_hz: [5e9, 8.88e9, 15e9],
      psd: [0.01, 1.0, 0.02],
      chi_real: [0, 0, 0],
      chi_imag: [0, 0, 0],
      peaks: [{ frequency_hz: 8.88e9, power: 1.0 }],
      k_axis_rad_per_m: [],
      k2_axis_rad_per_m: [],
      stft_times_s: [],
      python_script: "",
      psd_unit: "1/Hz",
    };
    const fftDs = derivedDatasets.register({
      id: "derived:cmp-ck-1",
      cacheKey: "cmp-ck-1",
      label: "FFT · Free Layer",
      parentSourceId: "src-1",
      parentSourceKind: "standalone-file",
      producerInstanceId: fft.instanceId,
      outputId: "spectrum",
      outputRevision: 1,
      datasetKind: "fmr_spectrum",
      recipe: {
        kind: "single-trajectory",
        spec: {
          path: "/runs/film/m.zarr",
          baseline: "mean",
          roi_crop_absorber: false,
          window: "hann",
          zero_pad_factor: 2,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: fftResult,
    });
    workspace.beginInstanceCompute(fft.instanceId, {
      attemptId: "att-1",
      operation: "temporal_fft",
    });
    workspace.markInstanceComputed(fft.instanceId, {
      attemptId: "att-1",
      resultDatasetId: fftDs.id,
    });

    const kittel = workspace.createAnalyticalModelInstance({
      modelInstanceId: "cmp-kittel-1",
      modelId: "fmr.kittel",
      label: "Kittel · Free Layer",
      draftParams: { Ms: 800000, B_ext: 0.1 },
      select: false,
    });
    const evalDto: EvaluateResultDto = {
      quantity: "f0_scalar",
      payload: {
        kind: "scalar",
        branch_id: "kittel_f0",
        value_si: 8.88e9,
        unit_si: "Hz",
        label: "Kittel f0",
      },
      provenance: {
        model_id: "fmr.kittel",
        model_version: "1.0.0",
        implementation_version: "0.1.0",
        formulation_id: "uniform_saturated",
        enabled_effects: [],
        effective_parameters_si: { Ms: 800000, B_ext: 0.1 },
        sampling: {},
        publications: [],
        implementation_validation_status: "verified_publication_reproduction",
        applicability_status: "compatible",
        input_sha256: "cmp-kittel-sha",
      },
    };
    const modelDs = derivedDatasets.register({
      id: "derived:model:cmp-kittel-1:f0_scalar:cmp-kittel-sha",
      cacheKey: "cmp-kittel-sha",
      label: "Kittel f0",
      parentSourceId: kittel.modelInstanceId,
      parentSourceKind: "standalone-file",
      producerInstanceId: kittel.modelInstanceId,
      outputId: "f0_scalar",
      outputRevision: 1,
      datasetKind: "fmr_spectrum",
      recipe: buildAnalyticalDerivedDatasetRecipe("fmr.kittel", "f0_scalar"),
      payload: evalDto,
    });
    workspace.beginAnalyticalModelCompute(kittel.modelInstanceId, {
      attemptId: "att-m",
      operation: "evaluate",
    });
    workspace.markAnalyticalModelComputed(kittel.modelInstanceId, {
      attemptId: "att-m",
      resultDatasetId: modelDs.id,
      provenance: toScientificModelProvenance(evalDto.provenance),
    });

    const cmp = workspace.createDraftInstance({
      instanceId: "cmp-ws-1",
      moduleId: "analysis.comparison",
      label: "Free Layer vs Kittel",
      inputBindings: [
        {
          kind: "instance_output",
          instanceId: fft.instanceId,
          outputId: "spectrum",
          outputRevision: "1",
          role: "series",
          label: "FFT · Free Layer",
        },
      ],
      analyticalRefs: [
        createLinkedReferenceBinding({
          referenceId: "ref-link-kittel",
          modelInstance: workspace
            .get()
            .analyticalModels.find((m) => m.modelInstanceId === kittel.modelInstanceId)!,
          quantityKind: "f0_scalar",
          evaluatedDatasetId: modelDs.id,
        }),
      ],
    });

    const mockKernel = {
      analyzeWorkspace: workspace,
      derivedDatasets,
    } as unknown as KernelApi;

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={mockKernel}>
            <WorkspaceBoundComparisonWorkspace instanceId={cmp.instanceId} />
          </KernelContext.Provider>,
        );
      });

      expect(container.textContent).toContain("Free Layer vs Kittel");
      expect(container.textContent).toContain("Compatible");
      expect(container.textContent).toContain("Frequency marker (no amplitude)");
      expect(container.textContent).not.toContain("Stale");

      // Edit Kittel Ms -> linked comparison marker turns Stale live!
      await act(async () => {
        workspace.updateAnalyticalModelDraft(kittel.modelInstanceId, {
          draftParams: { Ms: 950000, B_ext: 0.1 },
        });
      });
      expect(container.textContent).toContain("Stale");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

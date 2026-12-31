import { act, createContext, useContext, type ReactNode } from "react";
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

// Only canvas drawing is stubbed. The public field adapter and tree projection are real.
vi.mock("@/modules/analysis-plots/components/SpatialModeViewerPane", async (importOriginal) => {
  const plots = await importOriginal<typeof import("@/modules/analysis-plots/components/SpatialModeViewerPane")>();
  return {
    ...plots,
    SpatialModeViewerPane: ({ mode, primaryData }: SpatialModeViewerPaneProps) => (
      <div data-renderer-mode={mode}>
        {primaryData?.kind === "fdm-grid" && `${primaryData.nx}×${primaryData.ny} · ${primaryData.frequencyHz} Hz`}
      </div>
    ),
  };
});

// The in-memory DOM has no portal host or focus manager. Keep the form and event handlers real.
vi.mock("@/shared/ui/Dialog", () => {
  const part = ({ children }: { children: ReactNode }) => <div>{children}</div>;
  return {
    Dialog: ({ children, open }: { open: boolean; children: ReactNode }) => open ? <div>{children}</div> : null,
    DialogContent: part, DialogHeader: part, DialogTitle: part, DialogDescription: part, DialogFooter: part,
  };
});

vi.mock("@/shared/ui/Tabs", () => {
  const TabsCtx = createContext<{
    value: string;
    onValueChange: (next: string) => void;
  }>({ value: "", onValueChange: () => {} });

  function Tabs({
    value,
    onValueChange,
    children,
  }: {
    value: string;
    onValueChange: (next: string) => void;
    children?: ReactNode;
  }) {
    return (
      <TabsCtx.Provider value={{ value, onValueChange }}>
        <div data-tabs-value={value}>{children}</div>
      </TabsCtx.Provider>
    );
  }

  function TabsList({ children }: { children?: ReactNode }) {
    return <div role="tablist">{children}</div>;
  }

  function TabsTrigger({
    value,
    children,
  }: {
    value: string;
    children?: ReactNode;
  }) {
    const ctx = useContext(TabsCtx);
    return (
      <button
        aria-selected={ctx.value === value}
        onClick={() => ctx.onValueChange(value)}
        role="tab"
        type="button"
      >
        {children}
      </button>
    );
  }

  function TabsContent({
    value,
    children,
  }: {
    value: string;
    children?: ReactNode;
  }) {
    const ctx = useContext(TabsCtx);
    return ctx.value === value ? <div role="tabpanel">{children}</div> : null;
  }

  return { Tabs, TabsList, TabsTrigger, TabsContent };
});

import { KernelContext } from "@/kernel/KernelContext";
import {
  createAnalysisContextStore,
  createAnalyzeWorkspaceStore,
  createDerivedDatasetRegistry,
} from "@/kernel/analysis";
import { FftFieldRenderer } from "@/modules/analysis-plots/components/FftFieldRenderer";
import { FftFieldRendererContext } from "@/shared/analysis/FftSpatialModeView";
import { buildAnalyzeTreeProjection, type SpatialModeViewerPaneProps } from "@/modules/analysis-plots/public";
import type { KernelApi } from "@/kernel/types";
import {
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import {
  toScientificModelProvenance,
  type EvaluateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import { createLinkedReferenceBinding } from "@/shared/domain/analysis/comparisonModel";
import { extractFftSpatialField, FftSpectrumController, hasFftSpatialField } from "@/shared/domain/analysis/fftSpectrumModel";
import type {
  TrajectoryPipelineSpecWithTarget,
  TrajectoryPostprocessResultWithTarget,
} from "@/shared/domain/analysis/targetScopeModel";
import type { TrajectoryPostprocessingClient } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import { extractFftFieldView, readFftField } from "@/shared/analysis/fftFieldOutput";
import {
  FftSpectrumCenterWorkspace,
  formatFftAxisTick,
  WorkspaceBoundFftSpectrumCenter,
} from "./fftSpectrumWorkspace";

function makeResult(
  spec: TrajectoryPipelineSpecWithTarget,
  peakFreqHz: number,
  activeCells: number,
): TrajectoryPostprocessResultWithTarget {
  return {
    cache_key: `k:${activeCells}:${spec.focus_frequency_hz ?? 0}`,
    cached: false,
    operation: "temporal_fft",
    frequencies_hz: [4e9, peakFreqHz, 16e9],
    psd: [0.02, 1.0, 0.01],
    chi_real: [0, 0, 0],
    chi_imag: [0, 0, 0],
    peaks: [
      { frequency_hz: peakFreqHz, power: 1.0, fwhm_hz: 0.2e9, q_factor: 40 },
      { frequency_hz: 16e9, power: 0.01, fwhm_hz: 0.4e9, q_factor: 40 },
    ],
    k_axis_rad_per_m: [],
    k2_axis_rad_per_m: [],
    stft_times_s: [],
    python_script: "# fft script",
    psd_unit: "1/Hz",
    amplitude_spectrum: [0.1, 1.0, 0.08],
    power_spectrum: [0.002, 0.1, 0.001],
    spectrum_quantity: "magnetization_fft_uncalibrated",
    ...(spec.focus_frequency_hz != null
      ? {
          mode_slice_2d: {
            component: "mz",
            amplitude: [1, 0.5, 0.5, 0.2],
            phase: [0, 0.1, -0.1, 0],
            nx: 2,
            ny: 2,
            focus_frequency_hz: spec.focus_frequency_hz,
          },
        }
      : {}),
    resolved_target: {
      requested_scope: spec.target_scope ?? { kind: "entire_magnetic_domain" },
      discretization: "fdm_multilayer",
      domain_source: "target_domains.json",
      total_sample_count: 1000,
      active_sample_count: activeCells,
      weighting_rule: "fdm_uniform_active_mask",
    },
    simulation_provenance: {
      discretization: "fdm",
      requested_device: "gpu",
      resolved_device: "gpu",
    },
    compute_telemetry: {
      requested_device: "auto",
      resolved_device: "cpu",
      executed_mode: "cpu",
      backend_label: "rust-fft",
      estimated_vram_bytes: 0,
      free_vram_bytes: 0,
      usable_vram_bytes: 0,
      tile_count: 1,
      elapsed_ms: 3.2,
    },
  };
}

describe("FftSpectrumCenterWorkspace (Stage 1D UI compute counting & isolation)", () => {
  it("mounts 2 independent FFT workspaces with 0 auto-computes, runs 2 explicit computes, 0 on Peaks/peak clicks, and 1 on Extract Spatial Mode", async () => {
    const runTrajectoryPipeline = vi.fn(
      async (spec: TrajectoryPipelineSpecWithTarget) => {
        const isFree = spec.target_scope?.object_id === "obj_free";
        return makeResult(spec, isFree ? 8.88e9 : 11.4e9, isFree ? 400 : 800);
      },
    );
    const client = {
      listTrajectories: vi.fn(),
      inspectTrajectory: vi.fn(),
      runTrajectoryPipeline,
    } as unknown as TrajectoryPostprocessingClient;

    const controller = new FftSpectrumController({ client });
    controller.ensureInstance({
      instanceId: "fft-full",
      label: "FFT · Full",
      sourcePath: "/runs/film/m.zarr",
      targetScope: { kind: "entire_magnetic_domain" },
    });
    controller.ensureInstance({
      instanceId: "fft-free",
      label: "FFT · Free Layer",
      sourcePath: "/runs/film/m.zarr",
      targetScope: {
        kind: "ferromagnet",
        objectId: "obj_free",
        objectLabel: "Free Layer",
      },
    });

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <FftFieldRendererContext.Provider value={FftFieldRenderer}>
            <FftSpectrumCenterWorkspace controller={controller} instanceId="fft-full" />
            <FftSpectrumCenterWorkspace controller={controller} instanceId="fft-free" />
          </FftFieldRendererContext.Provider>,
        );
      });

      // ZERO computes on mount!
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(0);

      // Click Compute on both independent instances
      const fullHost = findElement(
        container,
        (el) => el.getAttribute("data-instance-id") === "fft-full",
        "FFT Full workspace",
      );
      const freeHost = findElement(
        container,
        (el) => el.getAttribute("data-instance-id") === "fft-free",
        "FFT Free Layer workspace",
      );

      const computeFullBtn = findElement(
        fullHost,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Compute",
        "Compute button for Full",
      );
      const computeFreeBtn = findElement(
        freeHost,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Compute",
        "Compute button for Free Layer",
      );

      await act(async () => {
        computeFullBtn.click();
        computeFreeBtn.click();
      });

      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(2);
      expect(fullHost.textContent).toContain("800 / 1,000 active cells/nodes");
      expect(freeHost.textContent).toContain("400 / 1,000 active cells/nodes");
      expect(freeHost.textContent).toContain("FDM · GPU");
      expect(freeHost.textContent).toContain("auto → cpu · rust-fft");

      // Click Peaks tab & click peak row -> ZERO computes!
      const peaksTabBtn = findElement(
        freeHost,
        (el) => el.getAttribute("role") === "tab" && el.textContent.includes("Peaks"),
        "Peaks tab trigger",
      );
      await act(async () => {
        peaksTabBtn.click();
      });
      const peakRow = findElement(
        freeHost,
        (el) => el.tagName === "TR" && el.getAttribute("data-peak-sample-id") !== null,
        "Peak row in Free Layer",
      );
      await act(async () => {
        peakRow.click();
      });
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(2);

      // Must show explicit `＋ Extract Spatial Mode (Compute)` button
      const extractBtn = findElement(
        freeHost,
        (el) =>
          el.tagName === "BUTTON" &&
          el.textContent.includes("＋ Extract Spatial Mode (Compute)"),
        "Extract Spatial Mode button",
      );
      await act(async () => {
        extractBtn.click();
      });
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(3);
      expect(runTrajectoryPipeline.mock.calls[2]![0].focus_frequency_hz).toBeCloseTo(8.88e9);
      expect(runTrajectoryPipeline.mock.calls[2]![0].target_scope?.object_id).toBe("obj_free");
      expect(freeHost.textContent).toContain("Mode field ready");
      expect(freeHost.textContent).toContain("2×2 · 8880000000 Hz");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("binds WorkspaceBoundFftSpectrumCenter to AnalyzeWorkspaceStore + DerivedDatasetRegistry with isolated instances and live Stale f0 markers", async () => {
    const runTrajectoryPipeline = vi.fn(
      async (spec: TrajectoryPipelineSpecWithTarget) => {
        const isFree = spec.target_scope?.object_id === "obj_free";
        return makeResult(spec, isFree ? 8.88e9 : 11.4e9, isFree ? 400 : 800);
      },
    );
    const client = {
      listTrajectories: vi.fn(),
      inspectTrajectory: vi.fn(),
      runTrajectoryPipeline,
    } as unknown as TrajectoryPostprocessingClient;

    const workspace = createAnalyzeWorkspaceStore();
    const derivedDatasets = createDerivedDatasetRegistry();
    const analysisContext = createAnalysisContextStore();
    const src = workspace.registerSource({
      kind: "saved-run",
      id: "saved:bilayer",
      runId: "bilayer",
      folderPath: "/runs/bilayer",
      label: "Bilayer",
    });
    workspace.setSourceInspection(src.id, {
      status: "ready",
      capabilities: null,
      datasets: [],
      isFemNodalTrajectory: false,
      spatialAxisCount: 3,
      isPartial: false,
      isSynthetic: false,
      inspectedRevision: "r1",
      errorMessage: null,
      trajectoryPath: "/runs/bilayer/m.zarr",
      targetCatalog: {
        discretization: "fdm_multilayer",
        domain_source: "target_domains.json",
        has_verified_magnetic_domain: true,
        total_sample_count: 1000,
        magnetic_sample_count: 800,
        coordinate_frame: "world_cartesian_m",
        default_target_kind: "entire_magnetic_domain",
        supports_index_roi: true,
        supports_physical_roi: true,
        supports_z_slice: true,
        objects: [
          {
            object_id: "obj_free",
            name: "Free Layer",
            active_sample_count: 400,
          },
        ],
        regions: [],
        allowed_target_kinds: ["entire_magnetic_domain", "ferromagnet"],
        method_support: [],
        warnings: [],
      },
    });

    const kittelModel = workspace.createAnalyticalModelInstance({
      modelInstanceId: "amodel-kittel",
      modelId: "fmr.kittel",
      label: "Kittel · Free Layer",
      draftParams: { Ms: 800000, B_ext: 0.1 },
      select: false,
    });
    const evalPayload: EvaluateResultDto = {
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
        input_sha256: "kittel-sha-1",
      },
    };
    const modelDataset = derivedDatasets.register({
      id: "derived:model:amodel-kittel:f0_scalar:kittel-sha-1",
      cacheKey: "kittel-sha-1",
      label: "Kittel f0",
      parentSourceId: kittelModel.modelInstanceId,
      parentSourceKind: "standalone-file",
      producerInstanceId: kittelModel.modelInstanceId,
      outputId: "f0_scalar",
      outputRevision: 1,
      datasetKind: "fmr_spectrum",
      recipe: {
        kind: "analytical-model",
        analyticalModelId: "fmr.kittel",
        spec: {
          path: "analytical://fmr.kittel",
          baseline: "raw",
          roi_crop_absorber: false,
          window: "rect",
          zero_pad_factor: 1,
          component: "mz",
          operation: "temporal_fft",
          persist_to_results: false,
        },
      },
      payload: evalPayload,
    });
    workspace.beginAnalyticalModelCompute(kittelModel.modelInstanceId, {
      attemptId: "att-k1",
      operation: "evaluate",
    });
    workspace.markAnalyticalModelComputed(kittelModel.modelInstanceId, {
      attemptId: "att-k1",
      resultDatasetId: modelDataset.id,
      provenance: toScientificModelProvenance(evalPayload.provenance),
    });

    const fftFull = workspace.createDraftInstance({
      instanceId: "ws-fft-full",
      moduleId: "analysis.fft-spectrum",
      label: "FFT · Full",
      sourceId: src.id,
      targetScope: { kind: "entire_magnetic_domain" },
    });
    const fftFree = workspace.createDraftInstance({
      instanceId: "ws-fft-free",
      moduleId: "analysis.fft-spectrum",
      label: "FFT · Free Layer",
      sourceId: src.id,
      targetScope: { kind: "ferromagnet", objectId: "obj_free", objectLabel: "Free Layer" },
      analyticalRefs: [
        createLinkedReferenceBinding({
          referenceId: "ref-kittel",
          modelInstance: workspace
            .get()
            .analyticalModels.find((m) => m.modelInstanceId === kittelModel.modelInstanceId)!,
          quantityKind: "f0_scalar",
          evaluatedDatasetId: modelDataset.id,
        }),
      ],
    });

    const mockKernel = {
      analyzeWorkspace: workspace,
      derivedDatasets,
      analysisContext,
    } as unknown as KernelApi;

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={mockKernel}>
            <WorkspaceBoundFftSpectrumCenter client={client} instanceId={fftFull.instanceId} />
            <WorkspaceBoundFftSpectrumCenter client={client} instanceId={fftFree.instanceId} />
          </KernelContext.Provider>,
        );
      });

      // ZERO auto-computes on mount
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(0);

      const fullEl = findElement(
        container,
        (el) => el.getAttribute("data-instance-id") === fftFull.instanceId,
        "Workspace FFT Full",
      );
      const freeEl = findElement(
        container,
        (el) => el.getAttribute("data-instance-id") === fftFree.instanceId,
        "Workspace FFT Free Layer",
      );

      expect(freeEl.textContent).toContain("8.880 GHz");
      expect(freeEl.textContent).not.toContain("· Stale");

      // Compute both instances explicitly
      const computeFull = findElement(
        fullEl,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Compute",
        "Compute Full",
      );
      const computeFree = findElement(
        freeEl,
        (el) => el.tagName === "BUTTON" && el.textContent.trim() === "Compute",
        "Compute Free",
      );
      await act(async () => {
        computeFull.click();
        computeFree.click();
      });

      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(2);
      expect(runTrajectoryPipeline.mock.calls[0]![0].path).toBe("/runs/bilayer/m.zarr");
      expect(fullEl.textContent).toContain("800 / 1,000 active cells/nodes");
      expect(freeEl.textContent).toContain("400 / 1,000 active cells/nodes");

      // Editing linked Kittel Ms marks ONLY linked marker Stale while FFT · Free Layer stays Ready!
      await act(async () => {
        workspace.updateAnalyticalModelDraft(kittelModel.modelInstanceId, {
          draftParams: { Ms: 920000, B_ext: 0.1 },
        });
      });
      expect(freeEl.textContent).toContain("· Stale");
      expect(
        workspace.get().instances.find((i) => i.instanceId === fftFree.instanceId)?.status,
      ).toBe("ready");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("opens a real mode under its FFT, survives switching instances and rejects stale or missing fields", async () => {
    const runTrajectoryPipeline = vi.fn(async (spec: TrajectoryPipelineSpecWithTarget): Promise<TrajectoryPostprocessResultWithTarget> => ({
      ...makeResult(spec, 8e9, 400), effective_grid_shape: [2, 2, 2],
    }));
    const client = { runTrajectoryPipeline } as unknown as TrajectoryPostprocessingClient;
    const workspace = createAnalyzeWorkspaceStore();
    const derivedDatasets = createDerivedDatasetRegistry();
    const analysisContext = createAnalysisContextStore();
    const kernel = { analyzeWorkspace: workspace, derivedDatasets, analysisContext } as unknown as KernelApi;
    const source = workspace.registerSource({
      kind: "saved-run", runId: "r1", id: "run:r1", folderPath: "/runs/r1", label: "r1",
    }, { revision: "r1" });
    for (const id of ["fft-a", "fft-b"]) {
      workspace.createDraftInstance({
        instanceId: id, moduleId: "analysis.fft-spectrum", label: id, sourceId: source.id,
        draftParams: { sourcePath: "/runs/r1/m.zarr" },
      });
    }
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const show = (id: string, viewId: string) => act(async () => {
      workspace.selectInstanceView(id, viewId);
      root.render(
        <KernelContext.Provider value={kernel}>
          <FftFieldRendererContext.Provider value={FftFieldRenderer}>
            <WorkspaceBoundFftSpectrumCenter key={id} client={client} instanceId={id} />
          </FftFieldRendererContext.Provider>
        </KernelContext.Provider>,
      );
    });
    const click = (label: string) => act(async () => {
      findElement(container, (el) =>
        el.tagName === "BUTTON" && el.textContent.trim().startsWith(label), label,
      ).click();
    });
    const instance = (id = "fft-a") => workspace.get().instances.find((i) => i.instanceId === id)!;
    const fieldView = () => instance().views.find((view) => view.kind === "spatial-mode");

    try {
      await show("fft-a", "spectrum");
      await click("Compute");
      await click("Peaks");
      await click("＋ Extract Spatial Mode");
      expect(container.textContent).toContain("Mode settings");
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(1);
      await click("Cancel");
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(1);
      await click("＋ Extract Spatial Mode");
      await click("Compute mode");
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(2);
      expect(runTrajectoryPipeline.mock.calls[1]![0]).toMatchObject({
        focus_frequency_hz: 8e9, path: "/runs/r1/m.zarr",
      });
      const mode = fieldView()!;
      expect(mode).toMatchObject({ frequencyHz: 8e9, outputRevision: "1", requiresCompute: false });
      expect(instance().resultRevision).toBe(1);
      expect(instance().activeViewId).toBe(mode.viewId);
      expect(buildAnalyzeTreeProjection(workspace.get(), new Set(["fft-a"])).sections[1]!.rows)
        .toContainEqual(expect.objectContaining({
          kind: "analysis-view", id: mode.viewId, parentId: "fft-a", selected: true,
        }));
      expect(container.textContent).toContain("2×2 · 8000000000 Hz");
      const field = analysisContext.get().activeResultFieldRef!;
      expect(field.datasetId).toBe(mode.datasetId);
      expect(derivedDatasets.getPayload(field.payloadLeaseId!)).toMatchObject({
        amplitude: [1, 0.5, 0.5, 0.2], phase: [0, 0.1, -0.1, 0],
      });

      expect(findElement(container, (el) => el.getAttribute("data-renderer-mode") === "2d", "FFT slice")).toBeTruthy();
      await click("Peaks");
      await click("Extract 3D volume");
      await click("Compute mode");
      expect(container.textContent).toContain("No 3D volume");
      expect(instance().views.filter((v) => v.kind === "spatial-mode")).toHaveLength(1);
      runTrajectoryPipeline.mockImplementationOnce(async (spec) => ({
        ...makeResult(spec, 8e9, 400),
        mode_volumes_3d: [{
          nx: 2, ny: 2, nz: 2, components: ["mz"], cell_size_m: [2e-9, 2e-9, 1e-9],
          focus_frequency_hz: 8e9, re: [1, 0, 0, 1, 0, 1, 1, 0], im: Array(8).fill(0),
        }],
      }));
      await click("Extract 3D volume");
      await click("Compute mode");
      expect(runTrajectoryPipeline.mock.calls.at(-1)?.[0]).toMatchObject({
        extract_mode_3d: true, focus_frequency_hz: 8e9, component: "mz",
      });
      expect(findElement(container, (el) => el.getAttribute("data-renderer-mode") === "3d", "FFT volume")).toBeTruthy();
      const fields = instance().views.filter((v) => v.kind === "spatial-mode");
      expect(fields).toHaveLength(2);
      expect(fields[1]?.sampleId).toBe(mode.sampleId);
      expect(fields[1]?.datasetId).not.toBe(mode.datasetId);
      await click("Peaks");
      // Both default profiles are cached. A different component must remain selectable.
      await click("Mode settings");
      expect(container.textContent).toContain("Mode profile");
      await click("Cancel");
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(4);
      await click("Open 3D volume");
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(4);

      // The second spectrum has the same cache key and peak frequency, but owns no mode.
      await show("fft-b", "spectrum");
      expect(analysisContext.get().activeResultFieldRef).toBeNull();
      await click("Compute");
      await click("Peaks");
      expect(instance("fft-b").views.some((v) => v.kind === "spatial-mode")).toBe(false);
      expect(container.textContent).not.toContain("Open cached Mode");
      await show("fft-a", mode.viewId);
      expect(container.textContent).toContain("2×2 · 8000000000 Hz");
      await click("Peaks");
      await click("Open cached Mode");
      expect(container.textContent).toContain("2×2 · 8000000000 Hz");
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(5);

      await act(async () => { derivedDatasets.remove(mode.datasetId!); });
      expect(analysisContext.get().activeResultFieldRef).toBeNull();
      expect(container.textContent).toContain("mode field is unavailable");
      await click("Peaks");
      expect(container.textContent).not.toContain("Open cached Mode");
      await click("Compute");
      expect(instance().resultRevision).toBe(2);
      expect(fieldView()).toBeUndefined();

      runTrajectoryPipeline.mockImplementationOnce(async (spec) => ({
        ...makeResult(spec, 8e9, 400), mode_slice_2d: undefined,
      }));
      await click("＋ Extract Spatial Mode");
      await click("Compute mode");
      expect(container.textContent).toContain("No usable spatial field");
      expect(fieldView()).toBeUndefined();
      expect(container.textContent).not.toContain("Open cached Mode");

      let finish!: () => void;
      runTrajectoryPipeline.mockImplementationOnce((spec) =>
        new Promise((resolve) => { finish = () => resolve(makeResult(spec, 8e9, 400)); }),
      );
      await click("＋ Extract Spatial Mode");
      await click("Compute mode");
      await click("Compute");
      await act(async () => { finish(); });
      expect(instance().resultRevision).toBe(3);
      expect(fieldView()).toBeUndefined();
      // Only the intentionally retained volume from revision 1 may remain. The late extraction must not publish.
      expect(derivedDatasets.listForProducer("fft-a").filter((d) => d.outputId?.startsWith("mode:"))
        .map((d) => d.id)).toEqual([fields[1]!.datasetId]);
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(9);

      await act(async () => {
        workspace.updateInstanceDraft("fft-a", { draftParams: { window: "blackman" } });
      });
      await click("Compute");
      expect(container.textContent).toContain("Choose a supported window in the Inspector");
      expect(runTrajectoryPipeline).toHaveBeenCalledTimes(9);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("extracts a frequency profile from the dispersion source, with all k and a parent revision", async () => {
    const workspace = createAnalyzeWorkspaceStore();
    const registry = createDerivedDatasetRegistry();
    const source = workspace.registerSource({
      kind: "standalone-file", id: "data", path: "wave.h5", label: "wave", format: "hdf5",
    });
    const instance = workspace.createDraftInstance({
      moduleId: "analysis.space-time-fft", label: "Space-time", sourceId: source.id,
    });
    const { instanceId } = instance;
    const parent = registry.register({
      id: "dsf", cacheKey: "key", label: "S(k,f)", parentSourceId: source.id,
      parentSourceKind: source.kind, producerInstanceId: instanceId, outputId: "dsf",
      outputRevision: 1, datasetKind: "dsf_1d", recipe: { kind: "single-trajectory", spec: {
        path: "wave.h5", operation: "dispersion_1d", component: "mz", baseline: "mean",
        t_start_s: 2e-10, window: "hann", zero_pad_factor: 2, roi_crop_absorber: false,
        f_min_hz: 8e9, f_max_hz: 12e9,
        persist_to_results: false,
      } },
    });
    workspace.beginInstanceCompute(instanceId, { attemptId: "line" });
    workspace.markInstanceComputed(instanceId, { attemptId: "line", resultDatasetId: parent.id });
    const runTrajectoryPipeline = vi.fn(async (spec: TrajectoryPipelineSpecWithTarget) => makeResult(spec, 8e9, 4));
    const client = { runTrajectoryPipeline } as unknown as TrajectoryPostprocessingClient;
    const current = () => workspace.get().instances[0]!;
    const sample = { sampleId: "frequency-bin:1", frequencyHz: 8e9 };
    for (const frequencyHz of [0, Number.NaN, 7e9, 13e9]) {
      await expect(extractFftFieldView(workspace, registry, current(), parent, client,
        { ...sample, frequencyHz }, false, false, "mx")).rejects.toThrow("frequency band");
    }
    expect(runTrajectoryPipeline).not.toHaveBeenCalled();
    await extractFftFieldView(workspace, registry, current(), parent, client, sample, false);
    expect(runTrajectoryPipeline.mock.calls[0]?.[0]).toMatchObject({
      path: "wave.h5", operation: "temporal_fft", component: "mz", t_start_s: 2e-10, focus_frequency_hz: 8e9,
    });
    const view = current().views.find((item) => item.sampleId === sample.sampleId)!;
    expect(view.label).toContain("8 GHz · all k");
    expect(readFftField(registry, parent, current(), view)).toMatchObject({
      datasetKind: "fft_spatial_mode", parentInputs: [{ id: "dsf", outputId: "dsf", revision: "1" }],
    });
    workspace.selectInstanceView(instanceId, "space-time-heatmap");
    workspace.selectInstanceView(instanceId, view.viewId);
    expect(runTrajectoryPipeline).toHaveBeenCalledTimes(1);
    expect(current().resultRevision).toBe(1);
    runTrajectoryPipeline.mockImplementationOnce(async (spec) => ({
      ...makeResult(spec, 8e9, 4), mode_volumes_3d: [{
        nx: 1, ny: 1, nz: 2, components: ["mz"], cell_size_m: [1e-9, 1e-9, 2e-9] as [number, number, number],
        focus_frequency_hz: 8e9, re: [1, -1], im: [0, 0],
      }],
    }));
    await extractFftFieldView(workspace, registry, current(), parent, client, sample, false, true);
    expect(runTrajectoryPipeline.mock.calls[1]?.[0]).toMatchObject({ extract_mode_3d: true, operation: "temporal_fft" });
    const volume = current().views.find((item) => item.viewId === current().activeViewId)!;
    expect(volume.label).toContain("3D");
    expect(volume.label).toContain("all k");
    expect(readFftField(registry, parent, current(), volume)?.id).not.toBe(view.datasetId);
    expect(readFftField(registry, parent, current(), view)?.id).toBe(view.datasetId);
    await extractFftFieldView(workspace, registry, current(), parent, client, sample, false, false, "mx");
    const mx = current().views.find((item) => item.viewId === current().activeViewId)!;
    expect(mx.viewId).not.toBe(view.viewId);
    expect(mx.label).toContain("mx");
    expect(readFftField(registry, parent, current(), mx)?.recipe.spec.component).toBe("mx");
    expect(readFftField(registry, parent, current(), view)?.recipe.spec.component).toBe("mz");
    await extractFftFieldView(workspace, registry, current(), parent, client, sample, false, false, "mx");
    expect(runTrajectoryPipeline).toHaveBeenCalledTimes(3);
    workspace.beginInstanceCompute(instanceId, { attemptId: "line-2" });
    workspace.markInstanceComputed(instanceId, { attemptId: "line-2", resultDatasetId: "dsf:rev2" });
    expect(readFftField(registry, parent, current(), view)).toBeNull();
  });

  it("accepts only the requested signed k in the slice and volume, even with a legacy backend", async () => {
    const spec: TrajectoryPipelineSpecWithTarget = {
      path: "wave.h5", operation: "temporal_fft", component: "mz", baseline: "mean",
      window: "hann", zero_pad_factor: 1, roi_crop_absorber: false, focus_frequency_hz: 8e9,
      mode_wavevector_rad_per_m: [-8e6], extract_mode_3d: true,
    };
    const runTrajectoryPipeline = vi.fn(async () => makeResult(spec, 8e9, 4));
    const extract = () => extractFftSpatialField(
      { runTrajectoryPipeline } as unknown as TrajectoryPostprocessingClient, spec,
      { sampleId: "frequency-bin:1:k-bin:0", frequencyHz: 8e9 }, 1, false,
    );
    const legacy = makeResult(spec, 8e9, 4);
    const volume = {
      nx: 2, ny: 2, nz: 2, components: ["mz"], cell_size_m: [2e-9, 2e-9, 2e-9] as [number, number, number],
      focus_frequency_hz: 8e9, re: Array(8).fill(1), im: Array(8).fill(0),
    };
    runTrajectoryPipeline.mockResolvedValueOnce({ ...legacy, mode_volumes_3d: [volume] });
    await expect(extract()).rejects.toThrow("wavevector");
    const slice = { ...legacy.mode_slice_2d!, mode_wavevector_rad_per_m: [-8e6] };
    runTrajectoryPipeline.mockResolvedValueOnce({ ...legacy, mode_slice_2d: slice,
      mode_volumes_3d: [{ ...volume, mode_wavevector_rad_per_m: [8e6] }] });
    await expect(extract()).rejects.toThrow("wavevector");
    runTrajectoryPipeline.mockResolvedValueOnce({ ...legacy, mode_slice_2d: slice,
      mode_volumes_3d: [{ ...volume, mode_wavevector_rad_per_m: [-8e6 - 1e-9] }] });
    expect((await extract()).modeSlice2D).toEqual(slice);
  });

  it("rejects a mismatched frequency, incomplete grid or non-finite spatial sample", () => {
    const mode = { sampleId: "p1", resultRevision: 3, frequencyHz: 8e9, extractedAtIso: "2026-01-01" };
    const slice = { nx: 2, ny: 1, amplitude: [1, 0.1], phase: [0, 0.5], focus_frequency_hz: 8e9 };
    expect(hasFftSpatialField({ ...mode, modeSlice2D: slice })).toBe(true);
    const volume = {
      nx: 1, ny: 1, nz: 2, focus_frequency_hz: 8e9, components: ["e1"], re: [1, 0], im: [0, 0],
      cell_size_m: [2e-9, 2e-9, 1e-9] as [number, number, number],
    };
    expect(hasFftSpatialField({ ...mode, modeVolume3D: volume })).toBe(false);
    expect(hasFftSpatialField({ ...mode, modeVolume3D: { ...volume, m0_dir: [1, 0, 0] } })).toBe(true);
    expect(hasFftSpatialField({ ...mode, modeVolume3D: { ...volume, components: ["mz"], cell_size_m: [1, 1, 0] } })).toBe(false);
    for (const invalid of [{ focus_frequency_hz: 9e9 }, { nx: 3 }, { phase: [0, Number.NaN] }]) {
      expect(hasFftSpatialField({ ...mode, modeSlice2D: { ...slice, ...invalid } })).toBe(false);
    }
  });

  it("formats FFT log-scale Y-axis ticks in concise scientific notation instead of 20-digit decimals", () => {
    expect(formatFftAxisTick(0)).toBe("0");
    expect(formatFftAxisTick(1e-20)).toBe("1e-20");
    expect(formatFftAxisTick(1e-10)).toBe("1e-10");
    expect(formatFftAxisTick(2.5e-14)).toBe("2.5e-14");
    expect(formatFftAxisTick(0.01)).toBe("0.01");
    expect(formatFftAxisTick(1)).toBe("1");
    expect(formatFftAxisTick(100)).toBe("100");
    expect(formatFftAxisTick(1e6)).toBe("1e6");
    expect(formatFftAxisTick(Number.NaN)).toBe("");
  });
});

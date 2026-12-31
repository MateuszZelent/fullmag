// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

import { KernelContext } from "@/kernel/KernelContext";
import {
  createAnalysisContextStore,
  createAnalyzeWorkspaceStore,
  createDerivedDatasetRegistry,
  type AnalysisInputBinding,
  type RegisterDerivedDatasetInput,
} from "@/kernel/analysis";
import type { KernelApi } from "@/kernel/types";
import { dispersionAnalysisPlugin } from "@/modules/analysis-dispersion/public";
import { resonanceAnalysisPlugin } from "@/modules/analysis-resonance/public";
import { resolveScientificChartPalette, type ScientificEChartProps } from "@/shared/charts/ScientificEChart";
import * as trajectory from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import { dispersionSample, resolveModeWavevector } from "./dispersionMode";
import { getPublishedSpectrum } from "./useParentSpectrum";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let chart: ScientificEChartProps;
vi.mock("@/shared/charts/ScientificEChart", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/shared/charts/ScientificEChart")>(),
  ScientificEChart: (props: ScientificEChartProps) => {
    chart = props;
    return <div data-chart={props.ariaLabel} />;
  },
}));

const cleanup: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const unmount of cleanup.splice(0)) await unmount();
  vi.unstubAllGlobals();
});

function setup(operation: "temporal_fft" | "dispersion_1d" | "dispersion_3d" = "temporal_fft") {
  const workspace = createAnalyzeWorkspaceStore();
  const registry = createDerivedDatasetRegistry();
  const analysisContext = createAnalysisContextStore();
  const kernel = { analyzeWorkspace: workspace, derivedDatasets: registry, analysisContext } as unknown as KernelApi;
  const source = workspace.registerSource({
    kind: "standalone-file", id: "file:1", path: "/signal.h5", format: "hdf5", label: "Signal",
  }, { revision: "v1" });
  const fft = operation === "temporal_fft";
  const plane = operation === "dispersion_3d";
  const plugin = fft ? resonanceAnalysisPlugin : dispersionAnalysisPlugin;
  const role = fft ? "spectrum" : "dispersion_input";
  const outputId = fft ? "spectrum" : "dsf";
  const producer = workspace.createDraftInstance({
    instanceId: "parent", moduleId: fft ? "analysis.fft-spectrum" : "analysis.space-time-fft",
    label: fft ? "Pulse spectrum" : "Travelling wave", sourceId: source.id,
  });
  const instance = (id: string) => workspace.get().instances.find((row) => row.instanceId === id)!;
  function publish(patch: Partial<RegisterDerivedDatasetInput<TrajectoryPostprocessResult>> = {}) {
    const revision = instance("parent").resultRevision + 1;
    const payload: TrajectoryPostprocessResult = {
      operation, cache_key: "same-key", cached: false, effective_grid_shape: [2, 1, 2],
      frequencies_hz: [0, 2e9, 4e9], psd: [0, 42, 7], psd_unit: "1/Hz", chi_real: [], chi_imag: [],
      peaks: [{ frequency_hz: 2e9, power: 42, fwhm_hz: 1e9 }, { frequency_hz: 4e9, power: 7 }],
      k_axis_rad_per_m: fft ? [] : [-8e6, 8e6],
      k2_axis_rad_per_m: plane ? [-5e6, 0, 5e6] : [],
      heatmap_2d: fft ? undefined : { shape: plane ? [2, 3] : [3, 2], values: [1, 2, 3, 4, 5, 6] },
      stft_times_s: [], python_script: "",
    };
    const id = `result:${revision}`;
    registry.register({
      id, cacheKey: payload.cache_key, payloadLeaseId: `lease:${id}`, label: "Spectrum",
      parentSourceId: source.id, parentSourceKind: source.kind, producerInstanceId: producer.instanceId,
      outputId, outputRevision: revision, datasetKind: fft ? "fmr_spectrum" : plane ? "dsf_3d" : "dsf_1d",
      recipe: { kind: "single-trajectory", spec: {
        path: "/signal.h5", operation, baseline: "initial", window: "hann", zero_pad_factor: 1,
        component: "mz", roi_crop_absorber: false,
      } },
      payload, ...patch,
    });
    workspace.markInstanceComputed("parent", { resultDatasetId: id, attemptId: instance("parent").activeAttempt?.attemptId });
  }
  const pin = {
    kind: "instance_output", instanceId: "parent", outputId, role, outputRevision: "1",
  } as const;
  function add(id: string, bindings: AnalysisInputBinding[] | "planned" = [pin], kind = fft ? "fmr" : "dispersion") {
    workspace.createDraftInstance({
      instanceId: id, moduleId: plugin.id, label: id, sourceId: bindings === "planned" ? null : source.id,
      inputBindings: bindings === "planned" ? [] : bindings,
      draftParams: bindings === "planned" ? { plannedParentBinding: { producerInstanceId: "parent", role, outputId } } : {},
      views: [{ viewId: kind, kind, outputKey: kind, label: kind, requiresCompute: false }],
    });
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  cleanup.push(async () => { await act(async () => root.unmount()); });
  const fetch = vi.fn();
  vi.stubGlobal("fetch", fetch);
  const show = (id: string) => act(async () => {
    workspace.selectInstanceView(id, instance(id).activeViewId);
    root.render(
      <KernelContext.Provider value={kernel}>
        {plugin.SyncController && <plugin.SyncController />}
        <plugin.CenterWorkspace moduleId={plugin.id} viewSurface="charts" splitMode="solo" instanceId={id} />
      </KernelContext.Provider>,
    );
  });
  return { workspace, registry, kernel, source, pin, instance, add, publish, show, container, fetch };
}

it("reads only the pinned FFT, offers an explicit fit and scopes selected peaks to each child", async () => {
  const { add, publish, show, container, fetch, instance } = setup();
  publish();
  add("a");
  add("b");
  await show("a");
  expect(container.textContent).toContain("Uncalibrated FFT spectrum");
  expect(chart.optionBuilder(resolveScientificChartPalette()).series).toMatchObject([
    { data: [[0, 0], [2, 42], [4, 7]] },
    { type: "scatter" },
  ]);
  await act(async () => chart.onPointSelect?.({ dataIndex: 0, seriesIndex: 1, value: [2, 42] }));
  expect(container.querySelector("output")?.textContent).toContain("Peak 2 GHz · FWHM 1 GHz");
  expect(container.textContent).not.toContain("Insufficient samples");
  const fit = Array.from(container.querySelectorAll("button")).find((button) => button.textContent === "Fit Lorentzian");
  await act(async () => fit?.click());
  expect(container.textContent).toContain("Insufficient samples");
  await show("b");
  expect(container.querySelector("output")).toBeNull();
  expect(container.textContent).not.toContain("Insufficient samples");
  expect(fetch).not.toHaveBeenCalled();
  expect(instance("parent").resultRevision).toBe(1);
});

it("requires explicit binding of a template and each new revision and never changes siblings", async () => {
  const { add, publish, show, container, fetch, instance, pin } = setup();
  add("planned", "planned");
  add("other");
  await show("planned");
  expect(container.querySelector("button")).toBeNull();
  await act(async () => publish());
  expect(container.querySelector("button")?.textContent).toContain("Use Pulse spectrum · r1");
  expect(container.querySelector("[data-chart]")).toBeNull();
  await act(async () => container.querySelector("button")?.click());
  expect(instance("planned")).toMatchObject({ inputBindings: [pin], sourceId: "file:1", sourceRevision: "v1" });
  expect(instance("planned").draftParams.plannedParentBinding).toBeUndefined();
  expect(container.querySelector("[data-chart]")).not.toBeNull();
  await act(async () => publish());
  expect(container.querySelector("[data-chart]")).toBeNull();
  expect(container.querySelector("button")?.textContent).toContain("Use Pulse spectrum · r2");
  await act(async () => container.querySelector("button")?.click());
  expect(instance("planned").inputBindings).toEqual([{ ...pin, outputRevision: "2" }]);
  expect(instance("other").inputBindings).toEqual([pin]);
  expect(fetch).not.toHaveBeenCalled();
});

it("isolates 1D dispersion bins and blocks IFC until the result has two wavevector axes", async () => {
  const { add, publish, show, container, fetch } = setup("dispersion_1d");
  publish();
  add("branches");
  add("contours", undefined, "ifc");
  await show("branches");
  await act(async () => chart.onPointSelect?.({ dataIndex: 2, seriesIndex: 0, value: [0, 1, 3] }));
  expect(container.querySelector("output")?.textContent).toBe("k = -8 rad/µm · f = 2 GHz · S = 3 1/Hz");
  expect(container.querySelector("button")).toBeNull();
  await show("contours");
  expect(container.textContent).toContain("require two wavevector axes");
  expect(container.querySelector("[data-chart]")).toBeNull();
  expect(fetch).not.toHaveBeenCalled();
});

it("displays the published (kx, ky) slice without recomputing, and hides it on eviction", async () => {
  const { add, publish, show, registry, container, fetch } = setup("dispersion_3d");
  publish();
  add("contours", undefined, "ifc");
  await show("contours");
  expect(container.querySelector("[data-chart]")?.getAttribute("data-chart")).toBe("Power slice over kₓ and kᵧ");
  expect(container.querySelector('[role="slider"]')).toBeNull();
  await act(async () => registry.evictAll());
  expect(container.querySelector("[data-chart]")).toBeNull();
  expect(container.querySelector("button")).toBeNull();
  expect(fetch).not.toHaveBeenCalled();
});

it("resolves native signed coordinates only for the published plane and a current cache key", () => {
  const { registry, publish } = setup("dispersion_3d");
  const map = {
    operation: "dispersion_3d", cache_key: "same-key", frequencies_hz: [0, 2e9, 4e9],
    k_axis_rad_per_m: [-8.123456789e6, 8e6], k2_axis_rad_per_m: [-5e6, 0, 5e6],
    surface_3d_freq_hz: { shape: [2, 3], values: [0, 0, 3e9, 2e9, 4e9, 0], focus_frequency_hz: 2.2e9 },
  } as TrajectoryPostprocessResult;
  publish({ payload: map });
  const parent = registry.get("result:1")!;
  const sample = dispersionSample(1, 2e9, [0, 1]);
  expect(resolveModeWavevector(registry, parent, sample)).toEqual([-8.123456789e6, 0]);
  expect(resolveModeWavevector(registry, parent, dispersionSample(1, 2e9, [1, 2]))).toEqual([8e6, 5e6]);
  expect(resolveModeWavevector(registry, parent, { ...sample, kBins: [1, 1] })).toBeNull();
  expect(resolveModeWavevector(registry, parent, dispersionSample(1, 2e9, [1, 3]))).toBeNull();
  expect(resolveModeWavevector(registry, parent, dispersionSample(1, 2e9, [1]))).toBeNull();
  expect(resolveModeWavevector(registry, parent, dispersionSample(2, 4e9, [1, 1]))).toBeNull();
  expect(resolveModeWavevector(registry, { ...parent, cacheKey: "changed" }, sample)).toBeNull();
  registry.evictAll();
  expect(resolveModeWavevector(registry, parent, sample)).toBeNull();
});

it("opens both mode views from a linked dispersion without activating the producer or repeating the request", async () => {
  const { add, publish, show, container, instance, workspace, kernel } = setup("dispersion_1d");
  Object.assign(kernel, { api: {} });
  workspace.beginInstanceCompute("parent", { attemptId: "map" });
  publish();
  add("linked");
  const run = vi.fn(async (spec: trajectory.TrajectoryPipelineSpec) => {
    const focus = { focus_frequency_hz: spec.focus_frequency_hz!, mode_wavevector_rad_per_m: spec.mode_wavevector_rad_per_m };
    return {
      operation: "temporal_fft", cached: false, cache_key: "mode",
      mode_slice_2d: { ...focus, nx: 2, ny: 1, component: spec.component, amplitude: [1, 1], phase: [0, 0.1] },
      mode_volumes_3d: [{ ...focus, nx: 2, ny: 1, nz: 2, components: [spec.component], cell_size_m: [2e-9, 3e-9, 4e-9],
        re: [1, 1, 1, 1], im: [0, 0, 0, 0] }],
    };
  });
  const spy = vi.spyOn(trajectory, "createTrajectoryPostprocessingClient").mockReturnValue({
    runTrajectoryPipeline: run,
  } as unknown as trajectory.TrajectoryPostprocessingClient);
  try {
    await show("linked");
    const selection = workspace.get().selection;
    const click = async (label: string) => {
      const root = document.querySelector("[data-mode-settings]") ?? container;
      const button = Array.from(root.querySelectorAll("button")).find((item) => item.textContent === label);
      expect(button, container.textContent ?? "").toBeDefined();
      await act(async () => button!.click());
    };
    expect(run).not.toHaveBeenCalled();
    await click("Pick mode");
    await act(async () => chart.onPointSelect?.({ dataIndex: 2, seriesIndex: 0, value: [] }));
    expect(run).not.toHaveBeenCalled();
    expect(document.querySelector("[data-mode-settings]")?.textContent).toContain("k = -8 rad/µm");
    await click("Cancel");
    expect(run).not.toHaveBeenCalled();
    await click("Extract mode · 2D + 3D");
    await click("Compute mode");
    expect(run.mock.calls[0]?.[0]).toMatchObject({
      path: "/signal.h5", component: "mz", operation: "temporal_fft", mode_wavevector_rad_per_m: [-8e6],
      focus_frequency_hz: 2e9, window: "hann", extract_mode_3d: true,
    });
    const children = instance("parent").views.filter((view) => view.kind === "spatial-mode");
    expect(children).toHaveLength(2);
    expect(container.querySelector("[data-chart]")).toBeNull();
    expect(children[0].datasetId).not.toBe(children[1].datasetId);
    expect(children.every((view) => view.label.includes("-8 rad/µm"))).toBe(true);
    await click("3D");
    await click("2D");
    await click("Back to dispersion");
    expect(container.querySelector("output")?.textContent).toContain("k = -8 rad/µm");
    await click("Open mode · 2D + 3D");
    expect(run).toHaveBeenCalledTimes(1);
    await click("Back to dispersion");
    await click("Mode settings · selected k");
    await click("mx");
    await click("Compute mode");
    expect(run).toHaveBeenCalledTimes(2);
    expect(run.mock.calls[1]?.[0]).toMatchObject({ component: "mx", mode_wavevector_rad_per_m: [-8e6] });
    expect(instance("parent").views.filter(view => view.kind === "spatial-mode")).toHaveLength(4);
    await click("3D");
    await click("2D");
    expect(run).toHaveBeenCalledTimes(2);
    expect(instance("parent").resultRevision).toBe(1);
    expect(workspace.get().selection).toEqual(selection);
  } finally {
    spy.mockRestore();
  }
});

it("rejects foreign, wrong-kind, synthetic and stale products even with a matching cache key", () => {
  const { workspace, registry, publish, instance, source } = setup();
  const published = () => getPublishedSpectrum(workspace.get(), registry, instance("parent"));
  publish({ producerInstanceId: "another" });
  expect(published()).toBeNull();
  publish({ parentSourceId: "another" });
  expect(published()).toBeNull();
  publish({ outputId: "peaks" });
  expect(published()).toBeNull();
  publish({ datasetKind: "dsf_1d" });
  expect(published()).toBeNull();
  publish({ isSynthetic: true });
  expect(published()).toBeNull();
  publish({ cacheKey: "different" });
  expect(published()).toBeNull();
  publish();
  expect(published()?.producerInstanceId).toBe("parent");
  workspace.registerSource(source, { revision: "v2" });
  expect(published()).toBeNull();
});

it("does not offer a fallback or rebinding for missing, incompatible or ambiguous inputs", async () => {
  const { pin, add, publish, show, container, fetch, workspace } = setup();
  publish();
  add("missing", [{ ...pin, instanceId: "other-parent" }]);
  add("bad-role", [{ ...pin, role: "dispersion_input" }]);
  add("ambiguous", [pin, pin]);
  add("source");
  workspace.changeInstanceSource("source", "different");
  for (const id of ["missing", "bad-role", "ambiguous", "source"]) {
    await show(id);
    expect(container.querySelector("[role=status]")).not.toBeNull();
    expect(container.querySelector("[data-chart],button")).toBeNull();
  }
  expect(fetch).not.toHaveBeenCalled();
});

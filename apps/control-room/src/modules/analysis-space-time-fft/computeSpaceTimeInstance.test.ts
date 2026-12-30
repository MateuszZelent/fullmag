import { describe, expect, it, vi } from "vitest";

import {
  createAnalyzeWorkspaceStore,
  createDerivedDatasetRegistry,
  type SourceInspectionRecord,
} from "@/kernel/analysis";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import { cancelSpaceTimeFft, computeSpaceTimeFft, readSpaceTimeFft } from "./computeSpaceTimeInstance";
import type { SpaceTimeFftComputeRunner } from "./spaceTimeFftModel";

const api = { getBaseUrl: () => "/v2", getExpectedApiInstance: () => null };
const sample: TrajectoryPostprocessResult = {
  operation: "dispersion_1d", cache_key: "same-input", cached: true,
  frequencies_hz: [0, 5e9, 10e9], psd: [0, 1, 0],
  chi_real: [], chi_imag: [], peaks: [], stft_times_s: [], python_script: "",
  k_axis_rad_per_m: [-1e6, 0], k2_axis_rad_per_m: [],
  heatmap_2d: { shape: [3, 2], values: [0, 0, 1, 3, 0, 0] },
};

function setup(change?: Partial<SourceInspectionRecord>, gridShape: [number, number, number] = [8, 4, 1]) {
  const workspace = createAnalyzeWorkspaceStore();
  const registry = createDerivedDatasetRegistry();
  const sourceId = "standalone-file:/ringdown.h5";
  workspace.registerSource({
    id: sourceId, kind: "standalone-file", path: "/ringdown.h5", format: "hdf5", label: "Ringdown",
  });
  workspace.setSourceInspection(sourceId, {
    status: "ready", capabilities: null, datasets: [], isFemNodalTrajectory: false, spatialAxisCount: 2,
    isPartial: false, isSynthetic: false, inspectedRevision: "r1", errorMessage: null,
    trajectoryInspect: {
      format: "hdf5", path: "/ringdown.h5", selected_array: "m", arrays: [],
      uniform_sampling: true, dt_s: 2e-12, nyquist_hz: 2.5e11, k_max_rad_per_m: 1e9,
      cell_size_m: [2e-9, 2e-9, 1e-9], grid_shape: gridShape,
      time_s_preview: [], mean_m_preview: [[], [], []],
    },
    ...change,
  });
  const create = (label: string) => workspace.createDraftInstance({
    label, sourceId, moduleId: "analysis.space-time-fft", targetScope: { kind: "all_recorded_samples" },
    draftParams: { operation: "dispersion_1d", window: "blackman_harris", spaceWindow: "hamming" },
  }).instanceId;
  const id = create("Dispersion A");
  const run = (runner: SpaceTimeFftComputeRunner, instanceId = id) =>
    computeSpaceTimeFft(instanceId, workspace, registry, api, runner);
  const instance = () => workspace.get().instances.find((row) => row.instanceId === id)!;
  return { workspace, registry, id, run, create, instance };
}

describe("Space-Time FFT in the Analyze tree", () => {
  it("honours the selected time, passband, component and transverse power reduction", async () => {
    const { workspace, id, run } = setup();
    workspace.patchInstanceDraftParams(id, {
      component: "mx_my", tStartS: 2e-12, tEndS: 48e-12, detrend: "linear",
      removeDcBin: true, fMinHz: 2e9, fMaxHz: 70e9, orthAvgMode: "incoherent_power",
    });
    const runPipeline = vi.fn<SpaceTimeFftComputeRunner["runPipeline"]>().mockResolvedValue(sample);
    await run({ runPipeline });
    expect(runPipeline.mock.calls[0]?.[0]).toMatchObject({
      component: "mx_my", t_start_s: 2e-12, t_end_s: 48e-12, detrend: "linear",
      remove_dc_bin: true, f_min_hz: 2e9, f_max_hz: 70e9, orth_avg_mode: "incoherent_power",
    });
  });

  it("resolves the propagation direction after cropping and refuses a missing axis or empty band", async () => {
    const { workspace, id, run, instance } = setup();
    workspace.updateInstanceDraft(id, { targetScope: { kind: "spatial_roi", roiBox: [2, 3, 0, 4] } });
    const runPipeline = vi.fn<SpaceTimeFftComputeRunner["runPipeline"]>().mockResolvedValue(sample);
    await run({ runPipeline });
    expect(runPipeline.mock.calls[0]?.[0]).toMatchObject({ axis_angle_deg: 90, roi_box: [2, 3, 0, 4] });
    for (const edit of [
      { axisAngleDeg: 0 }, { axisAngleDeg: 45 },
      { axisAngleDeg: 90, fMinHz: 10e9, fMaxHz: 5e9 },
      { fMinHz: 1e9, fMaxHz: 300e9 },
      { fMinHz: null, fMaxHz: null, methodId: "dispersion_3d" },
    ]) {
      workspace.patchInstanceDraftParams(id, edit);
      await run({ runPipeline });
      expect(instance().status).toBe("failed");
    }
    expect(runPipeline).toHaveBeenCalledTimes(1);
  });

  it("uses +Y for a single column and refuses an explicitly incompatible direction", async () => {
    const { workspace, id, run, instance } = setup(undefined, [1, 32, 1]);
    const runPipeline = vi.fn<SpaceTimeFftComputeRunner["runPipeline"]>().mockResolvedValue(sample);
    await run({ runPipeline });
    expect(runPipeline.mock.calls[0]?.[0].axis_angle_deg).toBe(90);
    workspace.patchInstanceDraftParams(id, { axisAngleDeg: 0 });
    await run({ runPipeline });
    expect(runPipeline).toHaveBeenCalledTimes(1);
    expect(instance().status).toBe("failed");
  });

  it("binds two equal cache keys to separate outputs and reopens either map without recomputing", async () => {
    const { workspace, registry, run, create, instance } = setup();
    const runPipeline = vi.fn<SpaceTimeFftComputeRunner["runPipeline"]>().mockResolvedValue(sample);
    const second = create("Dispersion B");
    expect(runPipeline).not.toHaveBeenCalled();
    await run({ runPipeline });
    await run({ runPipeline }, second);
    expect(runPipeline.mock.calls[0]?.[0]).toMatchObject({
      path: "/ringdown.h5", operation: "dispersion_1d", component: "mz", baseline: "mean",
      window: "blackman_harris", space_window: "hamming", target_scope: { kind: "all_recorded_samples" },
    });
    expect(registry.listAll().map((entry) => entry.datasetKind)).toEqual(["dsf_1d", "dsf_1d"]);
    expect(instance().views[0]).toMatchObject({ outputKey: "dsf", requiresCompute: false });
    workspace.selectInstanceView(instance().instanceId, "space-time-heatmap");
    expect(readSpaceTimeFft(instance(), registry)?.result.heatmap_2d?.values).toEqual(sample.heatmap_2d?.values);
    expect(runPipeline).toHaveBeenCalledTimes(2);
  });

  it("uses the chosen 2D method and requested slice, keeping its output separate from FMR", async () => {
    const { workspace, id, registry, run, instance } = setup();
    workspace.patchInstanceDraftParams(id, { methodId: "dispersion_3d", focusFrequencyHz: 5e9 });
    const runPipeline = vi.fn<SpaceTimeFftComputeRunner["runPipeline"]>().mockResolvedValue({
      ...sample, operation: "dispersion_3d", k2_axis_rad_per_m: [-2e6, 0, 2e6],
      heatmap_2d: { shape: [2, 3], values: [0, 0, 0, 1, 3, 0] },
    });
    await run({ runPipeline });
    expect(runPipeline.mock.calls[0]?.[0]).toMatchObject({ operation: "dispersion_3d", focus_frequency_hz: 5e9 });
    expect(readSpaceTimeFft(instance(), registry)?.outputKind).toBe("dsf_3d");
    expect(registry.listAll()[0]?.compatibleModules).not.toContain("analysis.resonance");
    workspace.patchInstanceDraftParams(id, { focusFrequencyHz: 10e9 });
    expect(instance().status).toBe("stale");
    expect(runPipeline).toHaveBeenCalledTimes(1);
  });

  it("blocks FEM nodal data and refuses a temporal result or a malformed map", async () => {
    const fem = setup({ isFemNodalTrajectory: true });
    const runPipeline = vi.fn<SpaceTimeFftComputeRunner["runPipeline"]>();
    await fem.run({ runPipeline });
    expect(runPipeline).not.toHaveBeenCalled();
    expect(fem.instance().status).toBe("failed");
    const grid = setup();
    for (const invalid of [{ ...sample, operation: "temporal_fft" as const }, { ...sample, heatmap_2d: undefined }]) {
      await grid.run({ runPipeline: async () => invalid });
      expect(grid.instance().status).toBe("failed");
      expect(grid.registry.listAll()).toHaveLength(0);
    }
  });

  it("ignores an aborted request even if the transport returns late", async () => {
    const { run, workspace, id, registry } = setup();
    const pending = run({ runPipeline: async () => sample });
    cancelSpaceTimeFft(workspace, id);
    await pending;
    expect(registry.listAll()).toHaveLength(0);
  });
});

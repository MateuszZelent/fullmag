import { describe, expect, it, vi } from "vitest";

import {
  buildFftSpectrumPipelineSpec,
  buildFftSpectrumPythonScript,
  computeFftDisplaySeries,
  FftSpectrumController,
  normalizeFftDraftParams,
  resolveSourcePathForFft,
} from "./fftSpectrumModel";
import type {
  TrajectoryInspectWithTarget,
  TrajectoryPipelineSpecWithTarget,
  TrajectoryPostprocessResultWithTarget,
} from "./targetScopeModel";
import type { TrajectoryPostprocessingClient } from "./trajectoryPostprocessingApi";

function makeInspect(fem = false): TrajectoryInspectWithTarget {
  return {
    format: "zarr_v3",
    path: "/runs/bilayer/m.zarr",
    selected_array: "m",
    arrays: [],
    dt_s: 1e-12,
    uniform_sampling: true,
    nyquist_hz: 500e9,
    k_max_rad_per_m: 1e8,
    cell_size_m: [5e-9, 5e-9, 5e-9],
    time_s_preview: [0, 1e-12],
    mean_m_preview: [[1, 1], [0, 0], [0, 0]],
    axis_order: fem ? "fem_nodal" : "t_z_y_x_c",
    target_catalog: {
      discretization: fem ? "fem_nodal" : "fdm_multilayer",
      domain_source: fem ? "fem_mesh.json" : "target_domains.json",
      has_verified_magnetic_domain: true,
      topology_fingerprint: fem ? "fem-fp-1" : "fdm-fp-1",
      coordinate_frame: "world_cartesian_m",
      total_sample_count: 1000,
      magnetic_sample_count: 800,
      default_target_kind: "entire_magnetic_domain",
      allowed_target_kinds: [
        "entire_magnetic_domain",
        "all_recorded_samples",
        "ferromagnet",
        "region",
      ],
      supports_index_roi: !fem,
      supports_physical_roi: true,
      supports_z_slice: !fem,
      objects: [
        {
          object_id: "obj_free",
          name: "Free Layer",
          active_sample_count: 400,
        },
        {
          object_id: "obj_fixed",
          name: "Fixed Layer",
          active_sample_count: 400,
        },
      ],
      regions: [],
      method_support: [],
      warnings: [],
    },
    simulation_provenance: {
      discretization: fem ? "fem" : "fdm",
      requested_device: "gpu",
      resolved_device: "gpu",
      precision: "fp64",
    },
  };
}

function makeFftResult(
  spec: TrajectoryPipelineSpecWithTarget,
  peakFreqHz: number,
  activeCount: number,
): TrajectoryPostprocessResultWithTarget {
  return {
    cache_key: `key:${spec.target_scope?.kind ?? "all"}:${spec.target_scope?.object_id ?? "full"}:${spec.focus_frequency_hz ?? "spec"}`,
    cached: false,
    operation: "temporal_fft",
    frequencies_hz: [5e9, peakFreqHz, 15e9],
    psd: [0.01, 1.0, 0.02],
    chi_real: [0, 0, 0],
    chi_imag: [0, 0, 0],
    peaks: [
      { frequency_hz: peakFreqHz, power: 1.0, fwhm_hz: 0.25e9, q_factor: 35 },
      { frequency_hz: 15e9, power: 0.02, fwhm_hz: 0.5e9, q_factor: 30 },
    ],
    k_axis_rad_per_m: [],
    k2_axis_rad_per_m: [],
    stft_times_s: [],
    python_script: "",
    psd_unit: "1/Hz",
    amplitude_spectrum: [0.1, 1.0, 0.14],
    power_spectrum: [0.001, 0.1, 0.002],
    spectrum_quantity: "magnetization_fft_uncalibrated",
    fem_nodal: spec.roi_box === null && activeCount === 400 ? undefined : false,
    ...(spec.focus_frequency_hz != null
      ? {
          mode_slice_2d: {
            amplitude: [0.5, 1.0, 0.5, 0.2],
            phase: [0, 0.5, -0.5, 0],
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
      active_sample_count: activeCount,
      weighting_rule: "fdm_uniform_active_mask",
      mask_sha256: `sha:${activeCount}`,
    },
    simulation_provenance: {
      discretization: "fdm",
      requested_device: "gpu",
      resolved_device: "gpu",
    },
    compute_telemetry: {
      requested_device: spec.compute_device ?? "auto",
      resolved_device: "cpu",
      executed_mode: "cpu",
      backend_label: "rust-fft",
      estimated_vram_bytes: 0,
      free_vram_bytes: 0,
      usable_vram_bytes: 0,
      tile_count: 1,
      elapsed_ms: 4.5,
    },
  };
}

function makeMockClient(
  runImpl: (
    spec: TrajectoryPipelineSpecWithTarget,
    opts?: { signal?: AbortSignal },
  ) => Promise<TrajectoryPostprocessResultWithTarget>,
  inspectMeta = makeInspect(false),
) {
  const runTrajectoryPipeline = vi.fn(runImpl);
  const inspectTrajectory = vi.fn(async () => inspectMeta);
  const fetchFemTrajectoryMode = vi.fn();
  const client = {
    listTrajectories: vi.fn(),
    inspectTrajectory,
    runTrajectoryPipeline,
    fetchFemTrajectoryMode,
  } as unknown as TrajectoryPostprocessingClient;
  return { client, runPipeline: runTrajectoryPipeline, inspectTrajectory, fetchFemTrajectoryMode };
}

describe("FftSpectrumController (Stage 1D compute-call invariants & race isolation)", () => {
  it("runs 2 independent FFTs with exactly 2 computes, 0 computes on view/peak clicks, and 1 compute on Extract Spatial Mode", async () => {
    const { client, runPipeline } = makeMockClient(async (spec) => {
      const isFree = spec.target_scope?.object_id === "obj_free";
      return makeFftResult(spec, isFree ? 8.88e9 : 11.2e9, isFree ? 400 : 800);
    });

    const controller = new FftSpectrumController({ client });
    controller.ensureInstance({
      instanceId: "fft-full",
      label: "FFT · Full",
      sourcePath: "/runs/bilayer/m.zarr",
      targetScope: { kind: "entire_magnetic_domain" },
    });
    await controller.inspectSource("fft-full");
    controller.duplicateInstance("fft-full", "fft-free", "FFT · Free Layer");
    controller.setTargetScope("fft-free", {
      kind: "ferromagnet",
      objectId: "obj_free",
      objectLabel: "Free Layer",
    });

    // Zero computes before explicit Compute!
    expect(runPipeline).toHaveBeenCalledTimes(0);

    // 1st explicit Compute (Full) + 2nd explicit Compute (Free Layer)
    await controller.computeInstance("fft-full");
    await controller.computeInstance("fft-free");
    expect(runPipeline).toHaveBeenCalledTimes(2);

    const full = controller.getInstance("fft-full")!;
    const free = controller.getInstance("fft-free")!;
    expect(full.result?.resolved_target?.active_sample_count).toBe(800);
    expect(free.result?.resolved_target?.active_sample_count).toBe(400);
    expect(full.peaks[0]!.frequencyHz).toBeCloseTo(11.2e9);
    expect(free.peaks[0]!.frequencyHz).toBeCloseTo(8.88e9);

    // Switching views & clicking peaks must trigger ZERO backend computes!
    controller.selectView("fft-free", "peaks");
    controller.selectPeak("fft-free", free.peaks[0]!.sampleId);
    controller.selectView("fft-free", "spectrum");
    controller.selectView("fft-free", "peaks");
    controller.selectPeak("fft-free", free.peaks[1]!.sampleId);
    controller.selectPeak("fft-free", free.peaks[0]!.sampleId);
    controller.updatePresentation("fft-free", { yScale: "linear", displayQuantity: "amplitude" });
    expect(runPipeline).toHaveBeenCalledTimes(2);
    expect(controller.getInstance("fft-free")!.status).toBe("ready");

    // Explicit `＋ Extract Spatial Mode (Compute)` triggers EXACTLY 1 extraction!
    const extracted = await controller.extractSpatialModeForPeak(
      "fft-free",
      free.peaks[0]!.sampleId,
    );
    expect(extracted?.modeSlice2D?.focus_frequency_hz).toBeCloseTo(8.88e9);
    expect(runPipeline).toHaveBeenCalledTimes(3);
    expect(runPipeline.mock.calls[2]![0].target_scope?.object_id).toBe("obj_free");

    // Re-selecting or re-opening that already cached peak triggers ZERO computes!
    await controller.extractSpatialModeForPeak("fft-free", free.peaks[0]!.sampleId);
    expect(runPipeline).toHaveBeenCalledTimes(3);
    expect(controller.getInstance("fft-full")!.cachedModesBySampleId).toEqual({});
  });

  it("isolates cancellation, source change, and late responses across attempts and instances (Carbon #4)", async () => {
    let resolveSlow!: (val: TrajectoryPostprocessResultWithTarget) => void;
    let callIdx = 0;
    const { client, runPipeline } = makeMockClient((spec) => {
      callIdx += 1;
      if (callIdx === 1) {
        return new Promise((res) => {
          resolveSlow = res;
        });
      }
      return Promise.resolve(makeFftResult(spec, 9.5e9, 400));
    });

    const controller = new FftSpectrumController({ client });
    controller.ensureInstance({
      instanceId: "fft-a",
      label: "FFT A",
      sourcePath: "/runs/a/m.zarr",
    });
    controller.ensureInstance({
      instanceId: "fft-b",
      label: "FFT B",
      sourcePath: "/runs/b/m.zarr",
    });

    // Start slow compute on A, then cancel A & start compute on B
    const slowPromise = controller.computeInstance("fft-a");
    expect(controller.getInstance("fft-a")!.status).toBe("running");

    controller.cancelCompute("fft-a");
    expect(controller.getInstance("fft-a")!.status).toBe("draft");

    await controller.computeInstance("fft-b");
    expect(controller.getInstance("fft-b")!.status).toBe("ready");

    // Late response for cancelled attempt on A arrives: MUST be ignored!
    resolveSlow(makeFftResult(runPipeline.mock.calls[0]![0], 7.1e9, 800));
    await slowPromise;
    expect(controller.getInstance("fft-a")!.result).toBeNull();
    expect(controller.getInstance("fft-a")!.status).toBe("draft");
    expect(controller.getInstance("fft-b")!.peaks[0]!.frequencyHz).toBeCloseTo(9.5e9);

    // Mid-run edit on A freezes invocation-time params and publishes Stale!
    let resolveMidRun!: (val: TrajectoryPostprocessResultWithTarget) => void;
    runPipeline.mockImplementationOnce(
      () =>
        new Promise((res) => {
          resolveMidRun = res;
        }),
    );
    const midRunPromise = controller.computeInstance("fft-a");
    controller.patchDraftParams("fft-a", { window: "blackman_harris" });
    expect(controller.getInstance("fft-a")!.status).toBe("running");
    resolveMidRun(makeFftResult(runPipeline.mock.calls[2]![0], 8.2e9, 800));
    await midRunPromise;

    const afterMidRun = controller.getInstance("fft-a")!;
    expect(afterMidRun.status).toBe("stale");
    expect(afterMidRun.committedSnapshot?.draftParams.window).toBe("hann");
    expect(afterMidRun.draftParams.window).toBe("blackman_harris");
  });

  it("blocks index roi_box on FEM nodal trajectories and computes safe display series + Python script", () => {
    const femInspect = makeInspect(true);
    const spec = buildFftSpectrumPipelineSpec({
      sourcePath: "/runs/fem/m.zarr",
      draftParams: {
        ...controllerDefaultParams(),
        component: "transverse",
      },
      targetScope: { kind: "spatial_roi", roiBox: [0, 8, 0, 8], zRange: [0, 1] },
      inspectMeta: femInspect,
    });
    expect(spec.roi_box).toBeNull();
    expect(spec.z_range).toBeNull();

    const series = computeFftDisplaySeries(makeFftResult(spec, 10e9, 400), "psd", "log");
    expect(series.isUncalibrated).toBe(true);
    expect(series.yUnit).toBe("1/Hz");
    expect(series.frequenciesGHz).toEqual([5, 10, 15]);

    const ctrl = new FftSpectrumController({
      client: makeMockClient(async (s) => makeFftResult(s, 10e9, 400)).client,
    });
    const inst = ctrl.ensureInstance({
      instanceId: "fft-py",
      label: "FFT Free Layer",
      sourcePath: "/runs/bilayer/m.zarr",
      targetScope: { kind: "ferromagnet", objectId: "obj_free", objectLabel: "Free Layer" },
    });
    const py = buildFftSpectrumPythonScript(inst);
    expect(py).toContain("TARGET_SCOPE");
    expect(py).toContain("obj_free");
  });

  it("maps Inspector draftParams methodId and inspected trajectoryPath into FFT pipeline specs", () => {
    const normalized = normalizeFftDraftParams({
      component: "mx",
      window: "blackman_harris",
      zeroPadFactor: 4,
      baseline: "mean",
      methodId: "temporal_fft_incoherent",
    });
    expect(normalized.component).toBe("mx");
    expect(normalized.window).toBe("blackman_harris");
    expect(normalized.zeroPadFactor).toBe(4);
    expect(normalized.baseline).toBe("mean");
    expect(normalized.fftMethod).toBe("incoherent_power");

    expect(
      resolveSourcePathForFft(
        { kind: "saved-run", id: "run:1", runId: "1", folderPath: "/runs/bilayer", label: "Bilayer" },
        {},
        "/runs/bilayer/m.zarr",
      ),
    ).toBe("/runs/bilayer/m.zarr");
  });
});

function controllerDefaultParams() {
  const ctrl = new FftSpectrumController({
    client: makeMockClient(async (s) => makeFftResult(s, 10e9, 400)).client,
  });
  return ctrl.ensureInstance({ instanceId: "tmp" }).draftParams;
}

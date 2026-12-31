import { describe, expect, it, vi } from "vitest";

import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  buildStftSpec,
  DEFAULT_STFT_PARAMS,
  executeStftCompute,
  generateStftPythonScript,
  type StftComputeRunner,
} from "./stftModel";

describe("analysis-stft stftModel", () => {
  it("runs STFT with preserved window/hop/target_scope mask parity on FDM and physical ROI on FEM", async () => {
    const runPipeline = vi.fn(
      async (): Promise<TrajectoryPostprocessResult> => ({
        cache_key: "stft-key-1",
        cached: false,
        operation: "stft",
        frequencies_hz: [0, 4e9, 8e9],
        psd: [0.1, 0.9, 0.2],
        chi_real: [0, 0, 0],
        chi_imag: [0, 0, 0],
        peaks: [],
        k_axis_rad_per_m: [],
        k2_axis_rad_per_m: [],
        stft_times_s: [0.5e-9, 1.0e-9, 1.5e-9],
        python_script: "",
      }),
    );
    const runner: StftComputeRunner = { runPipeline };

    const out = await executeStftCompute(
      {
        ...DEFAULT_STFT_PARAMS,
        path: "/data/fem_ringdown.zarr",
        stftWindowSamples: 64,
        stftHopSamples: 16,
        window: "hann",
        targetScope: {
          kind: "physical_box",
          minM: [0, 0, 0],
          maxM: [50e-9, 50e-9, 10e-9],
          coordinateFrame: "world_cartesian_m",
          weightRule: "fem_p1_lumped_volume_clipped",
        },
      },
      { discretization: "fem_nodal", totalFrames: 512, uniformSamplingHint: true },
      runner,
    );

    expect(runPipeline).toHaveBeenCalledTimes(1);
    expect(out.timesS).toHaveLength(3);
    expect(out.appliedTargetScope.weight_rule).toBe("fem_p1_lumped_volume_clipped");

    const py = generateStftPythonScript(
      { ...DEFAULT_STFT_PARAMS, path: "/data/fem_ringdown.zarr", stftWindowSamples: 64, stftHopSamples: 16 },
      out.appliedTargetScope,
    );
    expect(py).toContain("STFT_WINDOW_SAMPLES = 64");
    expect(py).toContain("STFT_HOP_SAMPLES = 16");
  });

  it("refuses irregular sampling, invalid window/hop, and index roi_box on FEM nodal trajectories", () => {
    const irregular = buildStftSpec(
      { ...DEFAULT_STFT_PARAMS, path: "/data/sim.zarr", stftWindowSamples: 4, stftHopSamples: 2 },
      { discretization: "fdm", totalFrames: 10, timeSamplesS: [0, 1e-12, 2e-12, 5e-12, 6e-12] },
    );
    expect(irregular.ok).toBe(false);
    if (!irregular.ok) expect(irregular.code).toBe("irregular_time_sampling");

    const badHop = buildStftSpec(
      { ...DEFAULT_STFT_PARAMS, path: "/data/sim.zarr", stftWindowSamples: 32, stftHopSamples: 64 },
      { discretization: "fdm", totalFrames: 256, uniformSamplingHint: true },
    );
    expect(badHop.ok).toBe(false);
    if (!badHop.ok) expect(badHop.code).toBe("invalid_stft_window");

    const femIndexRoi = buildStftSpec(
      {
        ...DEFAULT_STFT_PARAMS,
        path: "/data/fem.zarr",
        stftWindowSamples: 32,
        stftHopSamples: 8,
        targetScope: { kind: "spatial_roi", roiBox: [0, 8, 0, 8] },
      },
      { discretization: "fem_nodal", totalFrames: 256, uniformSamplingHint: true },
    );
    expect(femIndexRoi.ok).toBe(false);
    if (!femIndexRoi.ok) expect(femIndexRoi.code).toBe("invalid_target_scope");
  });
});

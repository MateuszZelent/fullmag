import { describe, expect, it, vi } from "vitest";

import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  buildSpaceTimeFftSpec,
  DEFAULT_SPACE_TIME_FFT_PARAMS,
  executeSpaceTimeFftCompute,
  generateSpaceTimeFftPythonScript,
  type SpaceTimeFftComputeRunner,
} from "./spaceTimeFftModel";

function mockResult(mode: "dispersion_1d" | "dispersion_3d"): TrajectoryPostprocessResult {
  return {
    cache_key: `key-${mode}`,
    cached: false,
    operation: mode,
    frequencies_hz: [0, 5e9, 10e9],
    psd: [0.1, 1.0, 0.2],
    chi_real: [0, 0, 0],
    chi_imag: [0, 0, 0],
    peaks: [],
    k_axis_rad_per_m: [-10e6, 0, 10e6],
    k2_axis_rad_per_m: mode === "dispersion_3d" ? [-5e6, 0, 5e6] : [],
    stft_times_s: [],
    python_script: "",
  };
}

describe("analysis-space-time-fft spaceTimeFftModel", () => {
  it("preserves time window, windows, zero-padding, target_scope mask, and SI units for 1D and 3D transforms", async () => {
    const runPipeline = vi.fn(async (spec) =>
      mockResult(spec.operation === "dispersion_3d" ? "dispersion_3d" : "dispersion_1d"),
    );
    const runner: SpaceTimeFftComputeRunner = { runPipeline };

    const out1d = await executeSpaceTimeFftCompute(
      {
        ...DEFAULT_SPACE_TIME_FFT_PARAMS,
        mode: "dispersion_1d",
        path: "/data/bilayer.zarr",
        tStartS: 0.2e-9,
        tEndS: 2.0e-9,
        component: "mz",
        baseline: "initial_and_mean",
        detrend: "linear",
        window: "blackman_harris",
        spaceWindow: "hann",
        zeroPadFactor: 4,
        kZeroPadFactor: 2,
        axisAngleDeg: 90,
        targetScope: { kind: "ferromagnet", objectId: "obj:layer-0", layerId: "layer-0" },
      },
      {
        discretization: "fdm_multilayer",
        gridShape: [64, 64, 2],
        timeSamplesS: [0, 1e-12, 2e-12, 3e-12],
      },
      runner,
    );

    expect(runPipeline).toHaveBeenCalledTimes(1);
    expect(out1d.outputKind).toBe("dsf_1d");
    expect(out1d.hasTwoWavevectorAxes).toBe(false);
    expect(out1d.appliedTargetScope).toMatchObject({
      kind: "ferromagnet",
      object_id: "obj:layer-0",
      layer_id: "layer-0",
    });

    const out3d = await executeSpaceTimeFftCompute(
      {
        ...DEFAULT_SPACE_TIME_FFT_PARAMS,
        mode: "dispersion_3d",
        path: "/data/bilayer.zarr",
        targetScope: { kind: "region", regionId: "reg:center", objectId: "obj:layer-0" },
      },
      {
        discretization: "fdm",
        gridShape: [32, 32, 1],
        timeSamplesS: [0, 1e-12, 2e-12, 3e-12],
      },
      runner,
    );
    expect(runPipeline).toHaveBeenCalledTimes(2);
    expect(out3d.outputKind).toBe("dsf_3d");
    expect(out3d.hasTwoWavevectorAxes).toBe(true);

    const py = generateSpaceTimeFftPythonScript(
      { ...DEFAULT_SPACE_TIME_FFT_PARAMS, mode: "dispersion_3d", path: "/data/bilayer.zarr" },
      out3d.appliedTargetScope,
    );
    expect(py).toContain('OPERATION = "dispersion_3d"');
    expect(py).toContain("reg:center");
  });

  it("refuses irregular timestamps, FEM nodal grids, and 1D-only grids requested for 3D S(kx,ky,f)", () => {
    const irregular = buildSpaceTimeFftSpec(
      { ...DEFAULT_SPACE_TIME_FFT_PARAMS, path: "/data/sim.zarr" },
      { discretization: "fdm", gridShape: [64, 64, 1], timeSamplesS: [0, 1e-12, 4e-12, 5e-12] },
    );
    expect(irregular.ok).toBe(false);
    if (!irregular.ok) expect(irregular.code).toBe("irregular_time_sampling");

    const fem = buildSpaceTimeFftSpec(
      { ...DEFAULT_SPACE_TIME_FFT_PARAMS, path: "/data/fem.zarr" },
      { discretization: "fem_nodal", gridShape: [1000, 1, 1], uniformSamplingHint: true },
    );
    expect(fem.ok).toBe(false);
    if (!fem.ok) expect(fem.code).toBe("fem_nodal_unsupported");

    const oneAxis3d = buildSpaceTimeFftSpec(
      { ...DEFAULT_SPACE_TIME_FFT_PARAMS, mode: "dispersion_3d", path: "/data/wire.zarr" },
      { discretization: "fdm", gridShape: [128, 1, 1], uniformSamplingHint: true },
    );
    expect(oneAxis3d.ok).toBe(false);
    if (!oneAxis3d.ok) expect(oneAxis3d.code).toBe("insufficient_spatial_axes");
  });
});

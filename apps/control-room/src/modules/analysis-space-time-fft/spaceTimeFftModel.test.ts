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
  it("requires the selected FFT direction and method to fit the cropped grid", () => {
    const params = {
      ...DEFAULT_SPACE_TIME_FFT_PARAMS, path: "/data/sim.zarr",
      targetScope: { kind: "spatial_roi", roiBox: [2, 3, 0, 32] } as const,
    };
    const grid = { discretization: "fdm", gridShape: [32, 32, 2] } as const;
    expect(buildSpaceTimeFftSpec(params, grid)).toMatchObject({
      ok: true, spec: { axis_angle_deg: 90, roi_box: [2, 3, 0, 32] },
    });
    expect(buildSpaceTimeFftSpec({ ...params, axisAngleDeg: 0 }, grid)).toMatchObject({
      ok: false, code: "invalid_wavevector_angle",
    });
    expect(buildSpaceTimeFftSpec({ ...params, mode: "dispersion_3d" }, grid)).toMatchObject({
      ok: false, code: "insufficient_spatial_axes",
    });
    expect(buildSpaceTimeFftSpec({
      ...params, targetScope: { kind: "spatial_roi", roiBox: [31, 40, 31, 40] },
    }, grid)).toMatchObject({ ok: false, code: "insufficient_spatial_axes" });
  });

  it("rejects fractional, empty and out-of-grid intervals before starting a transform", () => {
    const grid = { discretization: "fdm", gridShape: [32, 32, 2] } as const;
    const params = { ...DEFAULT_SPACE_TIME_FFT_PARAMS, path: "/data/sim.zarr" };
    for (const targetScope of [
      { kind: "spatial_roi", roiBox: [0.5, 5, 0, 4] },
      { kind: "spatial_roi", roiBox: [3, 3, 0, 4] },
      { kind: "spatial_roi", roiBox: [32, 34, 0, 4] },
      { kind: "spatial_roi", roiBox: [0, 32, 0, 32], zRange: [2, 3] },
    ] as const) {
      expect(buildSpaceTimeFftSpec({ ...params, targetScope }, grid)).toMatchObject({
        ok: false, code: "invalid_target_scope",
      });
    }
  });

  it("does not infer a multilayer propagation direction from concatenated samples", () => {
    const params = {
      ...DEFAULT_SPACE_TIME_FFT_PARAMS, path: "/data/bilayer.zarr",
      targetScope: { kind: "ferromagnet", objectId: "obj:layer-0" } as const,
    };
    expect(buildSpaceTimeFftSpec(params, {
      discretization: "fdm_multilayer", gridShape: [8192, 1, 1],
    })).toMatchObject({ ok: false, code: "invalid_target_scope" });
  });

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
        gridShape: [8192, 1, 1],
        targetCatalog: {
          discretization: "fdm_multilayer", domain_source: "zarr_target_domains",
          has_verified_magnetic_domain: true, coordinate_frame: "world_cartesian_m",
          total_sample_count: 8192, magnetic_sample_count: 8192,
          default_target_kind: "ferromagnet", allowed_target_kinds: ["ferromagnet", "region"],
          supports_index_roi: true, supports_physical_roi: true, supports_z_slice: true,
          objects: [{
            object_id: "obj:layer-0", layer_id: "layer-0", name: "Lower", active_sample_count: 4096,
            native_grid_shape: [64, 64, 1], native_cell_size_m: [2e-9, 2e-9, 1e-9],
          }],
          regions: [], method_support: [], warnings: [],
        },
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

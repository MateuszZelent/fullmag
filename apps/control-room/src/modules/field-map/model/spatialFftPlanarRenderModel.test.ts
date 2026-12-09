import { describe, expect, it } from "vitest";

import type { DecodedSpatialFftField, MtjSpatialFftMetadataResource } from "@/kernel/api/apiTypes";
import { buildSpatialFftPlanarRenderModel } from "./spatialFftPlanarRenderModel";

describe("buildSpatialFftPlanarRenderModel", () => {
  const field: DecodedSpatialFftField = {
    amplitudes: new Float64Array([0.1, 0.2, 0.6, 0.9, 0.3, 0.4, 0.7, 1.2]),
    phasesRad: new Float64Array([-1.5, -0.5, 0.5, 1.5, -2.0, -1.0, 1.0, 2.0]),
    grid: [2, 2, 2],
    pointCount: 8,
    quantityId: "mtj_spatial_fft",
    nComp: 2,
  };

  const meta = {
    available_points: [],
    binary_url: "/v2/sessions/current/analysis/spatial-fft/stage_rf/field.bin",
    frequency_hz: 7.25e9,
    grid_xyz: [2, 2, 2],
    n_comp: 2,
    point_index: 1,
    quantity_id: "mtj_spatial_fft",
    sample_count: 8,
    source_component: "mz",
    stage_id: "stage_rf",
    time_sample_count: 128,
    window_function: "hann",
  } satisfies MtjSpatialFftMetadataResource;

  it("maps amplitude slice to a valid 2D FieldMapRenderModel for PlanarOverlaySurface", () => {
    const model = buildSpatialFftPlanarRenderModel(field, {
      bounds: [-40e-9, -40e-9, 40e-9, 40e-9],
      displayMode: "amplitude",
      meta,
      zSliceIndex: 1,
    });
    expect(model).not.toBeNull();
    expect(model!.canonicalUnit).toBe("1");
    expect(model!.resolution).toEqual([2, 2]);
    expect(Array.from(model!.scalar)).toEqual([0.3, 0.4, 0.7, 1.2]);
    expect(model!.range).toEqual({ min: 0.3, max: 1.2 });
    expect(model!.layers.raster).toBe(true);
    expect(model!.sampleIdentity).toContain("mtj-spatial-fft:stage_rf:1:z1:amplitude");
  });

  it("maps phase slice with [-pi, pi] manual range", () => {
    const model = buildSpatialFftPlanarRenderModel(field, {
      bounds: [-40e-9, -40e-9, 40e-9, 40e-9],
      displayMode: "phase_rad",
      meta,
      zSliceIndex: 0,
    });
    expect(model).not.toBeNull();
    expect(model!.canonicalUnit).toBe("rad");
    expect(model!.range).toEqual({ min: -Math.PI, max: Math.PI });
    expect(Array.from(model!.scalar)).toEqual([-1.5, -0.5, 0.5, 1.5]);
  });

  it("returns null for empty input", () => {
    expect(
      buildSpatialFftPlanarRenderModel(null, {
        bounds: [-40e-9, -40e-9, 40e-9, 40e-9],
      }),
    ).toBeNull();
  });
});

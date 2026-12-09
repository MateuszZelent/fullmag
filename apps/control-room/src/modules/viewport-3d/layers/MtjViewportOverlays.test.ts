import { describe, expect, it, vi } from "vitest";

import type { DecodedSpatialFftField, HysteresisPointSchema, MtjSpatialFftMetadataResource } from "@/kernel/api/apiTypes";
import type { Viewport3DColors } from "../viewport3dTypes";
import { createSpatialFftOverlayResources } from "./SpatialFftModeLayer";
import { buildSpatialFftOverlayModel } from "./useSpatialFftOverlay";
import {
  buildVortexCoreOverlayModel,
  createVortexCoreOverlayResources,
  vortexCoreSamplesFromHysteresisPoints,
} from "./VortexCoreOverlayLayer";

const MOCK_COLORS: Pick<Viewport3DColors, "accent" | "danger" | "field" | "wire"> = {
  accent: "rgb(137, 180, 250)",
  danger: "rgb(243, 139, 168)",
  field: "rgb(148, 226, 213)",
  wire: "rgb(166, 173, 200)",
};

describe("MTJ 3D Viewport Overlays", () => {
  it("builds vortex core trajectory and marker geometry and disposes all GPU resources", () => {
    const points = [
      {
        field_value_mT: -20,
        m_avg: [0.1, 0.2, 0.0],
        m_ip: 0.22,
        m_oop: 0.0,
        m_parallel: 0.1,
        point_id: 0,
        status: "converged",
        vortex_core_x_m: -15e-9,
        vortex_core_y_m: 8e-9,
        vortex_core_polarity: 1,
        vortex_core_chirality: 1,
        vortex_core_radius_m: 14e-9,
        vortex_core_local_energy_j: 2.1e-18,
      },
      {
        field_value_mT: 0,
        m_avg: [0.0, 0.0, 0.05],
        m_ip: 0.0,
        m_oop: 0.05,
        m_parallel: 0.0,
        point_id: 1,
        status: "converged",
        vortex_core_x_m: 4e-9,
        vortex_core_y_m: -3e-9,
        vortex_core_polarity: -1,
        vortex_core_chirality: 1,
        vortex_core_radius_m: 14e-9,
        vortex_core_local_energy_j: 1.9e-18,
      },
    ] as HysteresisPointSchema[];

    const samples = vortexCoreSamplesFromHysteresisPoints(points, 2.5e-9);
    expect(samples).toHaveLength(2);
    const model = buildVortexCoreOverlayModel(samples);
    expect(model).not.toBeNull();
    expect(model!.latestCore.polarity).toBe(-1);
    expect(model!.latestCore.z_m).toBeCloseTo(2.5e-9, 15);

    const resources = createVortexCoreOverlayResources(model!, MOCK_COLORS);
    expect(resources.trajectoryGeometry).not.toBeNull();
    expect(resources.trajectoryMaterial).not.toBeNull();
    expect(resources.trajectoryGeometry!.getAttribute("position").count).toBe(2);

    const trajGeomSpy = vi.spyOn(resources.trajectoryGeometry!, "dispose");
    const trajMatSpy = vi.spyOn(resources.trajectoryMaterial!, "dispose");
    const markGeomSpy = vi.spyOn(resources.markerGeometry, "dispose");
    const markMatSpy = vi.spyOn(resources.markerMaterial, "dispose");

    resources.dispose();
    expect(trajGeomSpy).toHaveBeenCalledTimes(1);
    expect(trajMatSpy).toHaveBeenCalledTimes(1);
    expect(markGeomSpy).toHaveBeenCalledTimes(1);
    expect(markMatSpy).toHaveBeenCalledTimes(1);
  });

  it("builds spatial-FFT amplitude and phase 3D overlays and disposes buffers cleanly", () => {
    const field: DecodedSpatialFftField = {
      amplitudes: new Float64Array([0.1, 0.4, 0.8, 1.0, 0.2, 0.3, 0.5, 0.9]),
      phasesRad: new Float64Array([-Math.PI, -1.0, 0.0, Math.PI, -0.5, 0.25, 0.75, 1.5]),
      grid: [2, 2, 2],
      pointCount: 8,
      quantityId: "mtj_spatial_fft",
      nComp: 2,
    };
    const meta = {
      available_points: [],
      binary_url: "/v2/sessions/current/analysis/spatial-fft/stage_rf/field.bin",
      frequency_hz: 6.4e9,
      grid_xyz: [2, 2, 2],
      n_comp: 2,
      point_index: 2,
      quantity_id: "mtj_spatial_fft",
      sample_count: 8,
      source_component: "mz",
      stage_id: "stage_rf",
      time_sample_count: 256,
      window_function: "hann",
    } satisfies MtjSpatialFftMetadataResource;

    const ampModel = buildSpatialFftOverlayModel(field, meta, {
      bounds: [-50e-9, -50e-9, 0, 50e-9, 50e-9, 10e-9],
      displayMode: "amplitude",
      zSliceIndex: 0,
    });
    expect(ampModel).not.toBeNull();
    expect(ampModel!.pointCount).toBe(4);
    expect(ampModel!.frequencyGHz).toBeCloseTo(6.4, 6);
    expect(ampModel!.minValue).toBeCloseTo(0.1, 6);
    expect(ampModel!.maxValue).toBeCloseTo(1.0, 6);

    const phaseModel = buildSpatialFftOverlayModel(field, meta, {
      bounds: [-50e-9, -50e-9, 0, 50e-9, 50e-9, 10e-9],
      displayMode: "phase_rad",
    });
    expect(phaseModel).not.toBeNull();
    expect(phaseModel!.pointCount).toBe(8);
    expect(phaseModel!.minValue).toBeCloseTo(-Math.PI, 6);
    expect(phaseModel!.maxValue).toBeCloseTo(Math.PI, 6);

    const resources = createSpatialFftOverlayResources(ampModel!, MOCK_COLORS);
    expect(resources.geometry.getAttribute("position").count).toBe(4);
    expect(resources.geometry.getAttribute("color").count).toBe(4);

    const geomSpy = vi.spyOn(resources.geometry, "dispose");
    const matSpy = vi.spyOn(resources.material, "dispose");
    resources.dispose();
    expect(geomSpy).toHaveBeenCalledTimes(1);
    expect(matSpy).toHaveBeenCalledTimes(1);
  });
});

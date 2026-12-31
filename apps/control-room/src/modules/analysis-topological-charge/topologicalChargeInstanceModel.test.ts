import { describe, expect, it } from "vitest";

import {
  buildTopologicalChargeDataset,
  importSkyrmionReportForTopologicalCharge,
  selectChargeLayerById,
  selectChargeSampleById,
} from "./topologicalChargeInstanceModel";

describe("topologicalChargeInstanceModel", () => {
  it("preserves null Q(t) gaps from fullmag.skyrmion.v1 and keeps Q(z) unavailable", () => {
    const raw = JSON.stringify({
      schema: "fullmag.skyrmion.v1",
      source: "fege_layer15",
      layer: 15,
      samples: [
        { time_s: 0, q: -1.0, x_m: 0, y_m: 0, vx_m_s: 0, vy_m_s: 0, energy_J: 1e-20, status: "ok" },
        { time_s: 1e-11, q: null, x_m: null, y_m: null, vx_m_s: null, vy_m_s: null, energy_J: null, status: "topology_lost" },
        { time_s: 2e-11, q: -0.96, x_m: 1e-9, y_m: 0, vx_m_s: 1, vy_m_s: 0, energy_J: 1e-20, status: "ok" },
      ],
    });

    const ds = importSkyrmionReportForTopologicalCharge(raw);
    expect(ds.validSampleCount).toBe(2);
    expect(ds.gapCount).toBe(1);
    expect(ds.timeSeries[1]?.qTop).toBeNull();
    expect(ds.meanQTop).toBeCloseTo(-0.98, 6);
    expect(ds.qZProfileAvailable).toBe(false);
    expect(ds.trust).toBe("diagnostic");
  });

  it("supports qualified Q(t) + Q(z) profiles with sort-invariant sampleId and layerId selection", () => {
    const ds = buildTopologicalChargeDataset({
      sourceLabel: "fege-3d-slab",
      datasetRevision: "rev-7",
      origin: "spatial_trajectory",
      trust: "qualified",
      timeSeries: [
        { sampleId: "t-1", timeS: 1e-10, qTop: -0.998, trust: "qualified", status: "ok" },
        { sampleId: "t-0", timeS: 0, qTop: -0.999, trust: "qualified", status: "ok" },
      ],
      thicknessProfile: [
        { layerId: "z-2", layerIndex: 2, zCoordinateM: 6e-9, qLayer: -0.99, trust: "qualified" },
        { layerId: "z-0", layerIndex: 0, zCoordinateM: 0, qLayer: -0.97, trust: "qualified" },
      ],
    });

    expect(ds.qZProfileAvailable).toBe(true);
    expect(ds.trust).toBe("qualified");
    expect(selectChargeSampleById(ds.timeSeries, "t-0")?.timeS).toBe(0);
    expect(selectChargeLayerById(ds.thicknessProfile, "z-2")?.layerIndex).toBe(2);
  });
});

import { describe, expect, it } from "vitest";

import {
  classifyFmrSpectrumOrigin,
  effectiveSpaceTimeGridShape,
  evaluateWindowWeights,
  inspectTimeSamplingUniformity,
  preprocessTimeSeries,
  serializeTargetScopeForPipeline,
} from "./stage2SignalPipeline";

describe("stage2SignalPipeline", () => {
  it("clips only index intervals and keeps the FFT lattice for masks and physical bounds", () => {
    const grid = [8, 4, 3] as const;
    const selection = {
      kind: "custom_selection", topologyFingerprint: "grid-v1", customIndices: [39, 47],
    } as const;
    expect(effectiveSpaceTimeGridShape(grid, {
      ...selection, roiBox: [7, 10, 0, 4], zRange: [1, 10],
    })).toEqual([1, 4, 2]);
    expect(effectiveSpaceTimeGridShape(grid, selection)).toEqual(grid);
    expect(effectiveSpaceTimeGridShape(grid, {
      kind: "physical_box", minM: [0, 0, 0], maxM: [1e-9, 8e-9, 3e-9],
    })).toEqual(grid);
  });

  it("accepts uniform time sampling and rejects irregular or non-monotonic timestamps", () => {
    const uniform = inspectTimeSamplingUniformity([0, 1e-12, 2e-12, 3e-12, 4e-12]);
    expect(uniform.status).toBe("uniform");
    expect(uniform.dtMedianS).toBeCloseTo(1e-12, 18);
    expect(uniform.nyquistHz).toBeCloseTo(0.5e12, 6);
    expect(uniform.refusalReason).toBeNull();

    const irregular = inspectTimeSamplingUniformity([0, 1e-12, 2.5e-12, 3.1e-12, 6e-12]);
    expect(irregular.status).toBe("irregular");
    expect(irregular.refusalReason).toContain("Irregular time sampling");

    const nonMonotonic = inspectTimeSamplingUniformity([0, 2e-12, 2e-12, 4e-12]);
    expect(nonMonotonic.status).toBe("irregular");
    expect(nonMonotonic.nonMonotonicCount).toBe(1);
  });

  it("preserves time window, baseline subtraction, linear detrend, and window coherent gain", () => {
    const timesS = [0, 1e-12, 2e-12, 3e-12, 4e-12, 5e-12];
    const values = [10, 12, 14, 16, 18, 20]; // exact linear ramp: 10 + 2e12 * t
    const res = preprocessTimeSeries({
      timesS,
      values,
      tStartS: 1e-12,
      tEndS: 4e-12,
      baseline: "initial",
      detrend: "linear",
      window: "hann",
    });

    expect(res.timesS).toEqual([1e-12, 2e-12, 3e-12, 4e-12]);
    expect(res.originalIndices).toEqual([1, 2, 3, 4]);
    for (const v of res.values) {
      expect(Math.abs(v)).toBeLessThan(1e-12);
    }
    expect(res.windowCoherentGain).toBeGreaterThan(0);
    expect(evaluateWindowWeights(8, "kaiser", 6.0)).toHaveLength(8);
    expect(evaluateWindowWeights(8, "tukey", 0.5)).toHaveLength(8);
  });

  it("serializes target_scope cleanly for FDM and rejects index roi_box on FEM nodal meshes", () => {
    const femReject = serializeTargetScopeForPipeline(
      { kind: "spatial_roi", roiBox: [0, 10, 0, 10] },
      "fem_nodal",
    );
    expect(femReject.ok).toBe(false);
    if (!femReject.ok) {
      expect(femReject.code).toBe("fem_index_roi_unsupported");
    }

    const femPhysical = serializeTargetScopeForPipeline(
      {
        kind: "region",
        regionId: "reg:free-layer",
        objectId: "obj:film",
        physicalRoiM: {
          minM: [0, 0, 0],
          maxM: [100e-9, 100e-9, 20e-9],
          coordinateFrame: "world_cartesian_m",
        },
        topologyFingerprint: "fem-v3-abc",
        weightRule: "fem_p1_lumped_volume_clipped",
      },
      "fem_nodal",
    );
    expect(femPhysical.ok).toBe(true);
    if (femPhysical.ok) {
      expect(femPhysical.target_scope).toMatchObject({
        kind: "region",
        region_id: "reg:free-layer",
        object_id: "obj:film",
        topology_fingerprint: "fem-v3-abc",
        weight_rule: "fem_p1_lumped_volume_clipped",
      });
    }

    const missingFp = serializeTargetScopeForPipeline(
      { kind: "custom_selection", customIndices: [0, 1, 2] },
      "fdm",
    );
    expect(missingFp.ok).toBe(false);
    if (!missingFp.ok) {
      expect(missingFp.code).toBe("missing_topology_fingerprint");
    }
  });

  it("strictly distinguishes raw FFT spectrum from calibrated susceptibility via metadata", () => {
    const rawFft = classifyFmrSpectrumOrigin({
      spectrumQuantity: "power_spectral_density",
      sourceKind: "temporal_fft",
    });
    expect(rawFft.kind).toBe("raw_fft_power");
    expect(rawFft.calibrated).toBe(false);
    expect(rawFft.warning).toContain("NOT calibrated susceptibility");

    const calibrated = classifyFmrSpectrumOrigin({
      spectrumQuantity: "dynamic_susceptibility_chi",
      calibratedSusceptibility: true,
      excitationFieldAmplitudeT: 1e-4,
      sourceKind: "response_sweep",
    });
    expect(calibrated.kind).toBe("calibrated_susceptibility");
    expect(calibrated.calibrated).toBe(true);
    expect(calibrated.warning).toBeNull();
  });
});

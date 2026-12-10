import { describe, expect, it } from "vitest";

import {
  buildFourierDispersionHeatmap,
  parseNativeFourierSpectrumPayload,
  pickNearestFourierMode,
  type NativeEigenFourierSpectrumPayload,
} from "./dispersionModel";

function oneModePayload(
  kVectorsRadPerM: readonly (readonly [number, number, number])[],
  intensityTotal: readonly number[],
  intensityByComponent: Readonly<Record<string, readonly number[]>> = {},
): NativeEigenFourierSpectrumPayload {
  return {
    schemaVersion: "eigen_fourier_spectrum.v2",
    weighting: "fem_volume",
    normalization: "v2_volume_weighted_mean",
    components: ["x", "y", "z"],
    kVectorsRadPerM,
    modes: [{
      modeIndex: 0,
      modeId: "mode-0000",
      frequencyGHz: 1.25,
      intensityTotal,
      intensityByComponent,
      fieldAvailable: true,
    }],
  };
}

describe("Fourier dispersion physical coordinates", () => {
  it("sorts a nonuniform k line, exposes exact Voronoi edges and integrates sample weights over k", () => {
    const payload = oneModePayload(
      [[20e6, 0, 0], [-10e6, 0, 0], [0, 0, 0]],
      [0.2, 0.8, 0.5],
    );
    const grid = buildFourierDispersionHeatmap(payload, { nFreqBins: 49 });

    expect(grid.kAxisRadPerUm).toEqual([-10, 0, 20]);
    expect(grid.kCellEdgesRadPerUm).toEqual([-15, -5, 10, 30]);
    expect(grid.kSampleIndices).toEqual([1, 2, 0]);
    expect(grid.kVectorsRadPerM).toEqual([[-10e6, 0, 0], [0, 0, 0], [20e6, 0, 0]]);
    expect(grid.kCoordinatesKind).toBe("signed_projection");
    expect(grid.kAxisDirection).toEqual([1, 0, 0]);
    expect(grid.kAxisOriginRadPerM).toEqual([20e6, 0, 0]);
    expect(grid.modePeaks[0]?.kCoordRadPerUm).toBe(-10);
    expect(grid.modePeaks[0]?.kVectorRadPerM).toEqual([-10e6, 0, 0]);
    // Voronoi widths are 10, 15, and 20 rad/um: 0.8*10 + 0.5*15 + 0.2*20 = 19.5.
    expect(grid.modePeaks[0]?.integratedIntensityRadPerUm).toBeCloseTo(19.5, 10);
    expect(grid.simulated1DPoints[0]?.kxRadPerUm).toBe(-10);
    expect(grid.simulated1DPoints[0]?.kyRadPerUm).toBe(0);
    expect(grid.simulated1DPoints[0]?.kzRadPerUm).toBe(0);
    const centerFrequencyIndex = grid.freqAxisGHz.findIndex((f) => Math.abs(f - 1.25) < 1e-12);
    expect(grid.linearValues[centerFrequencyIndex]).toBeCloseTo(1, 12);
    expect(grid.linearValues[2 * grid.nF + centerFrequencyIndex]).toBeCloseTo(0.25, 12);
  });

  it("keeps oblique and single-sample wavevectors exact when selecting a Fourier mode", () => {
    const payload = oneModePayload([[6e6, 8e6, 0]], [1]);
    const grid = buildFourierDispersionHeatmap(payload, { nFreqBins: 48 });
    expect(grid.kCoordinatesKind).toBe("signed_projection");
    expect(grid.kAxisRadPerUm).toEqual([10]);
    expect(grid.kCellEdgesRadPerUm).toEqual([10, 10]);
    const selected = pickNearestFourierMode(grid, 10, 1.25, { payload });
    expect(selected?.kVectorRadPerM).toEqual([6e6, 8e6, 0]);
    expect(grid.simulated1DPoints[0]).toMatchObject({ kxRadPerUm: 6, kyRadPerUm: 8, kzRadPerUm: 0 });
  });

  it("matches standing-wave partners by exact opposite 3D k and does not infer a mirror from projection only", () => {
    const offsetLine = oneModePayload(
      [[-10e6, 20e6, 0], [10e6, 20e6, 0]],
      [0.5, 1],
    );
    const offsetGrid = buildFourierDispersionHeatmap(offsetLine, { nFreqBins: 48 });
    expect(offsetGrid.modePeaks[0]?.mirrorKCoordRadPerUm).toBeNull();
    expect(offsetGrid.modePeaks[0]?.mirrorKVectorRadPerM).toBeNull();

    const symmetric = oneModePayload(
      [[-10e6, 0, 0], [0, 0, 0], [10e6, 0, 0]],
      [0.8, 0.01, 1],
    );
    const symmetricGrid = buildFourierDispersionHeatmap(symmetric, { nFreqBins: 48 });
    expect(symmetricGrid.modePeaks[0]?.mirrorKCoordRadPerUm).toBe(-10);
    expect(symmetricGrid.modePeaks[0]?.mirrorKVectorRadPerM).toEqual([-10e6, 0, 0]);
    const selected = pickNearestFourierMode(symmetricGrid, -10, 1.25, { payload: symmetric });
    expect(selected?.kVectorRadPerM).toEqual([-10e6, 0, 0]);
  });

  it("does not substitute total intensity when a requested component is absent", () => {
    const payload = oneModePayload([[0, 0, 0], [10e6, 0, 0]], [1, 0.5]);
    const grid = buildFourierDispersionHeatmap(payload, { component: "y", nFreqBins: 48 });
    expect(grid.missingComponentModeCount).toBe(1);
    expect(grid.maxRawIntensity).toBe(0);
    expect(grid.modePeaks[0]?.peakIntensity).toBe(0);
    expect(pickNearestFourierMode(grid, 0, 1.25, { payload })).toBeNull();
  });

  it("preserves v2 projection provenance and wrapper revision/stage context", () => {
    const parsed = parseNativeFourierSpectrumPayload({
      schema_version: "eigen_fourier_spectrum.v2",
      weighting: "fem_volume",
      normalization: "v2_volume_weighted_mean",
      observable: "delta_m",
      observable_unit: "1",
      window: "hann",
      phase_convention: "exp_minus_i_k_dot_r_minus_r0",
      phase_origin_m: [1e-9, 2e-9, 0],
      total_weight_m3: 4e-24,
      region_id: "film",
      k_grid: { kind: "line", count: 2 },
      projection_nodes: { artifact_path: "eigen/fourier/nodes.bin", node_count: 4 },
      run_id: "run-data",
      generation_id: "gen-data",
      components: ["z"],
      k_vectors_rad_per_m: [[0, 0, 0]],
      modes: [{ mode_index: 0, frequency_hz: 1.25e9, intensity_total: [1], intensity_by_component: { z: [1] } }],
    }, {
      runId: "run-context",
      generationId: "gen-context",
      artifactRevision: "revision-3",
      stageId: "stage-7",
    });
    expect(parsed).toMatchObject({
      schemaVersion: "eigen_fourier_spectrum.v2",
      runId: "run-data",
      generationId: "gen-data",
      artifactRevision: "revision-3",
      stageId: "stage-7",
      observableUnit: "1",
      phaseConvention: "exp_minus_i_k_dot_r_minus_r0",
      phaseOriginM: [1e-9, 2e-9, 0],
      totalWeightM3: 4e-24,
      regionId: "film",
      kGrid: { kind: "line", count: 2 },
      projectionNodes: { artifact_path: "eigen/fourier/nodes.bin", node_count: 4 },
    });
  });
});

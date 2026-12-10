import { describe, expect, it } from "vitest";

import {
  groupBlochDispersionBands,
  loadNativeBlochDispersionForSource,
  parseNativeBlochDispersionPayload,
} from "./blochDispersionLoader";
import {
  computeBlochPathCoordinatesRadPerUm,
  extractFourierModePeaksFromPayload,
  formatBlochWavevector,
  formatFourierPeakWavevector,
  formatModeWavevectorBadge,
  getModeWavevectorSortKey,
} from "./eigenWavevector";

describe("eigenWavevector domain helpers", () => {
  it("extracts dominant Fourier peak wavevectors and standing-wave mirror pairs from eigen_fourier_spectrum.v1", () => {
    const payload = {
      schema_version: "eigen_fourier_spectrum.v1",
      weighting: "fem_volume",
      components: ["x", "y", "z"],
      k_vectors_rad_per_m: [
        [-30e6, 0, 0],
        [-20e6, 0, 0],
        [0, 0, 0],
        [20e6, 0, 0],
        [30e6, 0, 0],
      ],
      modes: [
        {
          mode_index: 0,
          frequency_hz: 0.95e9,
          intensity_total: [0.05, 0.1, 1.0, 0.1, 0.05],
        },
        {
          mode_index: 3,
          frequency_hz: 1.02e9,
          intensity_total: [0.95, 0.1, 0.02, 0.1, 0.88],
        },
        {
          mode_index: 7,
          frequency_hz: 1.45e9,
          intensity_total: [0.05, 0.9, 0.01, 0.08, 0.02],
        },
      ],
    };

    const extracted = extractFourierModePeaksFromPayload(payload);
    expect(extracted).not.toBeNull();
    expect(extracted!.axisLabel).toBe("k_x");
    expect(extracted!.kPointCount).toBe(5);
    expect(extracted!.kMinRadPerUm).toBeCloseTo(-30, 5);
    expect(extracted!.kMaxRadPerUm).toBeCloseTo(30, 5);

    const m0 = extracted!.peaksByModeIndex.get(0)!;
    expect(m0.peakKRadPerUm).toBeCloseTo(0, 5);
    expect(m0.isStandingMirrorPair).toBe(false);

    const m3 = extracted!.peaksByModeIndex.get(3)!;
    expect(m3.peakKRadPerUm).toBeCloseTo(-30, 5);
    expect(m3.peakKVectorRadPerM).toEqual([-30e6, 0, 0]);
    expect(m3.isStandingMirrorPair).toBe(true);
    expect(m3.secondaryPeakKRadPerUm).toBeCloseTo(30, 5);

    const m7 = extracted!.peaksByModeIndex.get(7)!;
    expect(m7.peakKRadPerUm).toBeCloseTo(-20, 5);
    expect(m7.isStandingMirrorPair).toBe(false);
  });

  it("formats Bloch and Fourier wavevectors cleanly for compact and full diagnostics contexts", () => {
    expect(formatBlochWavevector([0, 0, 0])).toBe("k = 0 (Γ)");
    expect(formatBlochWavevector([12.5e6, 0, 0])).toBe("k_x = 12.50\u2009rad/μm");
    expect(formatBlochWavevector([-3e6, 0, 0], { sampleLabel: "DE", compact: true })).toBe(
      "DE · k_x=\u22123.0",
    );
    expect(formatBlochWavevector([10e6, 5e6, 0], { compact: false })).toBe(
      "k = (10.00, 5.00, 0)\u2009rad/μm",
    );

    const ftLabel = formatFourierPeakWavevector(
      {
        axisLabel: "k_x",
        peakKRadPerUm: -23.4,
        secondaryPeakKRadPerUm: 23.4,
        isStandingMirrorPair: true,
      },
      { includeK0Context: true },
    );
    expect(ftLabel).toBe("k = 0 · FT k_x* = \u221223.4\u2009rad/μm (mirror 23.4)");

    // Compact badge suppresses redundant k=0 on uniform FMR without Fourier peaks
    expect(
      formatModeWavevectorBadge({
        kVectorRadPerM: [0, 0, 0],
        isMultiK: false,
        compact: true,
      }),
    ).toBeNull();
    // Compact badge shows FT k_x* when Fourier peak exists on a k=0 eigenmode
    expect(
      formatModeWavevectorBadge({
        kVectorRadPerM: [0, 0, 0],
        fourierPeak: {
          modeIndex: 3,
          axisLabel: "k_x",
          axisUnit: [1, 0, 0],
          peakKRadPerUm: -29.5,
          peakKVectorRadPerM: [-29.5e6, 0, 0],
          peakIntensity: 1,
          secondaryPeakKRadPerUm: 29.5,
          isStandingMirrorPair: true,
        },
        isMultiK: false,
        compact: true,
      }),
    ).toBe("k_x* \u221229.5");
  });

  it("computes deterministic wavevector sort keys and collinear vs multi-segment path coordinates", () => {
    expect(
      getModeWavevectorSortKey({
        kVectorRadPerM: [0, 0, 0],
        fourierPeak: {
          modeIndex: 1,
          axisLabel: "k_x",
          axisUnit: [1, 0, 0],
          peakKRadPerUm: -25,
          peakKVectorRadPerM: [-25e6, 0, 0],
          peakIntensity: 1,
          secondaryPeakKRadPerUm: null,
          isStandingMirrorPair: false,
        },
      }),
    ).toBe(-25);

    const collinear = computeBlochPathCoordinatesRadPerUm([
      [-10e6, 0, 0],
      [0, 0, 0],
      [15e6, 0, 0],
    ]);
    expect(collinear.isCollinear).toBe(true);
    expect(collinear.axisLabel).toBe("k_x (rad/μm)");
    expect(collinear.coordsRadPerUm).toEqual([-10, 0, 15]);
    const negativeX = computeBlochPathCoordinatesRadPerUm([[1e6, 0, 0], [0, 0, 0]]);
    expect(negativeX.directionUnit).toEqual([1, 0, 0]);

    const barelyBent = computeBlochPathCoordinatesRadPerUm([
      [0, 0, 0], [1e6, 0, 0], [2e6, 1e4, 0],
    ]);
    expect(barelyBent.isCollinear).toBe(false);
    expect(barelyBent.coordinatesKind).toBe("path_arclength");

    const bent = computeBlochPathCoordinatesRadPerUm([
      [0, 0, 0],
      [3e6, 0, 0],
      [0, 0, 0],
      [0, 3e6, 0],
    ]);
    expect(bent.isCollinear).toBe(false);
    expect(bent.axisLabel).toBe("k-path s (rad/μm)");
    expect(bent.coordsRadPerUm).toEqual([0, 3, 6, 9]);

    const retraced = computeBlochPathCoordinatesRadPerUm(
      [[0, 0, 0], [1e6, 0, 0], [0, 0, 0]],
      { preserveTraversal: true },
    );
    expect(retraced.isCollinear).toBe(true);
    expect(retraced.coordinatesKind).toBe("path_arclength");
    expect(retraced.axisLabel).toBe("k-path s (rad/μm)");
    expect(retraced.coordsRadPerUm).toEqual([0, 1, 2]);
  });

  it("preserves per-sample field indices and tracked branches across a crossing", () => {
    const items = [0, 1].flatMap((sample) => [0, 1].map((local) => ({
      sample_id: `k-${sample}`, sample_index: sample, k_vector: [sample * 1e6, 0, 0],
      display_index: local + 8, branch_id: String(local ^ sample), frequency_hz: (2 + local) * 1e9,
      item_id: `s${sample}-m${local}`, field_ref: null, status: { completeness: "spectrum_only" },
    })));
    const parsed = parseNativeBlochDispersionPayload({ items });
    expect(parsed?.branchCount).toBe(2);
    expect(parsed?.modes.map((mode) => [mode.sampleIndex, mode.modeIndex, mode.branchId])).toEqual([
      [0, 8, "0"], [0, 9, "1"], [1, 8, "1"], [1, 9, "0"],
    ]);
    expect(groupBlochDispersionBands(parsed!.modes).map((branch) => branch.modes.map((mode) => mode.id))).toEqual([
      ["s0-m0", "s1-m1"], ["s0-m1", "s1-m0"],
    ]);
    expect(parsed?.modes.every((mode) => !mode.hasSpatialVector)).toBe(true);
    const native = parseNativeBlochDispersionPayload({
      schema_version: "eigen_spectrum.v3",
      samples: [0, 1].map((sample) => ({
        sample_index: sample, k_vector: [sample * 1e6, 0, 0],
        modes: [{ raw_mode_index: 35, frequency_hz: 3e9, mode_field_available: true }],
      })),
    });
    expect(native?.branchCount).toBe(0);
    expect(native?.branchTracking).toBe("untracked");
    expect(native?.modes[1]?.quantityId).toBe("analysis:eigen:sample-0001:mode-0035");
  });


  it("refuses an unscoped run with multiple eigensolve datasets", async () => {
    let itemPageCalls = 0;
    const payload = await loadNativeBlochDispersionForSource(
      {
        kind: "saved-run",
        id: "run:ambiguous-bloch",
        runId: "ambiguous-bloch",
        label: "Ambiguous Bloch run",
      },
      {
        fetchDatasets: async () => ({
          run_id: "ambiguous-bloch",
          items: ["stage-a", "stage-b"].map((stageId) => ({
            dataset_id: `dataset-${stageId}`,
            run_id: "ambiguous-bloch",
            stage_id: stageId,
            product_kind: "modal_eigen",
          })),
        } as never),
        fetchDatasetItems: async () => {
          itemPageCalls += 1;
          return null as never;
        },
      },
    );
    expect(payload).toBeNull();
    expect(itemPageCalls).toBe(0);
  });

  it("loads all scoped Bloch dataset pages beyond 4000 items when legacy pages omit counts", async () => {
    const itemCount = 4001;
    let pageCalls = 0;
    const payload = await loadNativeBlochDispersionForSource(
      {
        kind: "saved-run",
        id: "run:long-bloch",
        runId: "long-bloch",
        folderPath: "/results/long-bloch",
        projectId: "project-long-bloch",
        label: "Long Bloch run",
        discretization: "fem",
      },
      {
        datasetId: "bloch-dataset",
        stageId: "bloch-stage",
        fetchDatasets: async () => ({
          run_id: "long-bloch",
          items: [{
            dataset_id: "bloch-dataset",
            run_id: "long-bloch",
            stage_id: "bloch-stage",
            product_kind: "modal_eigen",
          }, {
            dataset_id: "other-dataset",
            run_id: "long-bloch",
            stage_id: "other-stage",
            product_kind: "modal_eigen",
          }],
        } as never),
        fetchDatasetItems: async (_runId, _datasetId, query) => {
          pageCalls += 1;
          const start = query?.cursor ? Number(query.cursor) : 0;
          const end = Math.min(itemCount, start + 200);
          const items = Array.from({ length: end - start }, (_, offset) => {
            const sampleIndex = start + offset;
            return {
              item_id: `item-${sampleIndex}`,
              sample_id: `sample-${sampleIndex}`,
              sample_index: sampleIndex,
              mode_index: 0,
              k_vector: [sampleIndex * 1e3, 0, 0],
              frequency_hz: 1e9 + sampleIndex,
            };
          });
          return {
            run_id: "long-bloch",
            dataset_id: "bloch-dataset",
            items,
            ...(end < itemCount ? { next_cursor: String(end) } : {}),
          } as never;
        },
      },
    );
    expect(pageCalls).toBe(21);
    expect(payload?.modes).toHaveLength(itemCount);
    expect(payload).toMatchObject({
      datasetId: "bloch-dataset",
      stageId: "bloch-stage",
      branchCount: 0,
      branchTracking: "untracked",
    });
  });

  it("parses multi-k Bloch dispersion payloads and returns null for single-k k=0 FMR runs", () => {
    const singleK = parseNativeBlochDispersionPayload({
      samples: [
        {
          sample_index: 0,
          k_rad_per_m: [0, 0, 0],
          modes: [{ mode_index: 0, frequency_hz: 1.0e9 }],
        },
      ],
    });
    expect(singleK).toBeNull();

    const multiK = parseNativeBlochDispersionPayload(
      {
        samples: [
          {
            sample_index: 0,
            sample_id: "k-0",
            label: "Γ",
            k_rad_per_m: [0, 0, 0],
            modes: [
              {
                mode_index: 0,
                frequency_hz: 2.1e9,
                mode_field_id: "analysis:eigen:sample-0000:mode-0000",
                mode_field_available: true,
              },
            ],
          },
          {
            sample_index: 1,
            sample_id: "k-1",
            label: "DE",
            k_rad_per_m: [0, 5e6, 0],
            modes: [
              {
                mode_index: 0,
                frequency_hz: 3.4e9,
                mode_field_id: "analysis:eigen:sample-0001:mode-0000",
                mode_field_available: true,
              },
            ],
          },
        ],
      },
      null,
      { runId: "run-bloch-1", discretization: "fem" },
    );

    expect(multiK).not.toBeNull();
    expect(multiK!.samples).toHaveLength(2);
    expect(multiK!.modes).toHaveLength(2);
    expect(multiK!.isCollinear).toBe(true);
    expect(multiK!.axisLabel).toBe("k_y (rad/μm)");
    expect(multiK!.modes[1]!.sampleIndex).toBe(1);
    expect(multiK!.modes[1]!.kVectorRadPerM).toEqual([0, 5e6, 0]);
    expect(multiK!.modes[1]!.quantityId).toBe("analysis:eigen:sample-0001:mode-0000");
  });
  it("decodes v2 Fourier spectra and retains exact full-vector mirror identity", () => {
    const v2 = {
      schema_version: "eigen_fourier_spectrum.v2",
      weighting: "fem_volume",
      normalization: "v2_volume_weighted_mean",
      phase_convention: "exp_minus_i_k_dot_r_minus_r0",
      k_vectors_rad_per_m: [[-10e6, 20e6, 0], [10e6, 20e6, 0]],
      modes: [{ mode_index: 2, intensity_total: [0.1, 1.0] }],
    };
    const extracted = extractFourierModePeaksFromPayload(v2);
    expect(extracted?.axisLabel).toBe("k_x");
    expect(extracted?.coordinatesKind).toBe("signed_projection");
    const peak = extracted!.peaksByModeIndex.get(2)!;
    expect(peak.peakKVectorRadPerM).toEqual([10e6, 20e6, 0]);
    // Same scalar x projection with a transverse offset is not the physical vector -k.
    expect(peak.isStandingMirrorPair).toBe(false);
    expect(peak.secondaryPeakKVectorRadPerM).toBeNull();
  });

  it("uses affine-line displacement to classify a signed k projection", () => {
    const offsetLine = computeBlochPathCoordinatesRadPerUm([
      [7e6, 5e6, 0],
      [10e6, 5e6, 0],
      [15e6, 5e6, 0],
    ]);
    expect(offsetLine.isCollinear).toBe(true);
    expect(offsetLine.coordinatesKind).toBe("signed_projection");
    expect(offsetLine.axisLabel).toBe("k_x (rad/μm)");
    expect(offsetLine.coordsRadPerUm).toEqual([7, 10, 15]);
    expect(offsetLine.directionUnit).toEqual([1, 0, 0]);
    expect(offsetLine.originRadPerM).toEqual([7e6, 5e6, 0]);
  });

  it("does not infer branch identity from repeated local mode indices", () => {
    const parsed = parseNativeBlochDispersionPayload({
      items: [0, 1].map((sample) => ({
        sample_id: `sample-${sample}`,
        sample_index: sample,
        k_vector: [sample * 1e6, 0, 0],
        mode_index: 0,
        frequency_hz: (1 + sample) * 1e9,
        field_ref: {},
      })),
    });
    expect(parsed?.branchTracking).toBe("untracked");
    expect(parsed?.branchCount).toBe(0);
    expect(parsed?.modes.every((mode) => mode.branchId === undefined && !mode.hasSpatialVector)).toBe(true);
    const bands = groupBlochDispersionBands(parsed!.modes);
    expect(bands).toHaveLength(1);
    expect(bands[0]?.tracked).toBe(false);
    expect(bands[0]?.modes).toHaveLength(2);
  });

  it("rejects inconsistent sample identities and a repeated single-k dataset", () => {
    expect(parseNativeBlochDispersionPayload({
      items: [
        { sample_id: "same", sample_index: 0, k_vector: [0, 0, 0], mode_index: 0, frequency_hz: 1e9 },
        { sample_id: "same", sample_index: 1, k_vector: [1e6, 0, 0], mode_index: 0, frequency_hz: 1.1e9 },
      ],
    })).toBeNull();
    expect(parseNativeBlochDispersionPayload({
      items: [
        { sample_id: "k0", sample_index: 0, k_vector: [1e6, 0, 0], mode_index: 0, frequency_hz: 1e9 },
        { sample_id: "k1", sample_index: 1, k_vector: [1e6, 0, 0], mode_index: 0, frequency_hz: 1.1e9 },
      ],
    })).toBeNull();
  });

});

import { describe, expect, it } from "vitest";

import { groupBlochDispersionBands, parseNativeBlochDispersionPayload } from "./blochDispersionLoader";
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

    const bent = computeBlochPathCoordinatesRadPerUm([
      [0, 0, 0],
      [3e6, 0, 0],
      [0, 0, 0],
      [0, 3e6, 0],
    ]);
    expect(bent.isCollinear).toBe(false);
    expect(bent.axisLabel).toBe("k-path s (rad/μm)");
    expect(bent.coordsRadPerUm).toEqual([0, 3, 6, 9]);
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
    expect(native?.branchCount).toBe(1);
    expect(native?.modes[1]?.quantityId).toBe("analysis:eigen:sample-0001:mode-0035");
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
});

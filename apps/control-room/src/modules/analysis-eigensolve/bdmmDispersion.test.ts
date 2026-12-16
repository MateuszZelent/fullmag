import { describe, expect, it } from "vitest";

import { buildBdmmPlotPoints, parseBdmmHarmonics } from "./bdmmDispersion";
import { loadNativeEigenModesForSource, parseNativeEigenModesPayload } from "./eigensolveModel";

const harmonic = {
  order: -1,
  k_rad_per_m: [-2e7, 0, 0],
  coherent_xyz: [2, 0, 1],
  incoherent_xyz: [2, 4, 1],
};

describe("BDMM unfolded dispersion", () => {
  it("preserves harmonics at repeated mode indices when the catalog has only legacy items", async () => {
    const samples = [0, 1].map((index) => ({
      sample_index: index,
      modes: [{ raw_mode_index: 0, mode_index: 0, frequency_hz: (5 + index) * 1e9, harmonics: [harmonic] }],
    }));
    const result = await loadNativeEigenModesForSource(
      { kind: "saved-run", runId: "run-A", discretization: "fdm" } as never,
      {
        fetchDatasets: async () => ({ run_id: "run-A", items: [{
          dataset_id: "ds", stage_id: "stripes", product_kind: "modal_eigen", item_count: 2,
        }] }) as never,
        fetchDatasetItems: async () => ({
          dataset_id: "ds", dataset_revision: "rev", total_count: 2,
          items: samples.map(({ sample_index: i }) => ({
            item_id: `mode-${i}`, sample_id: `legacy-sample-${i}`, item_kind: "eigen_mode",
            mode_index: 0, frequency_hz: (5 + i) * 1e9,
          })),
        }) as never,
        fetchSpectrumV2: async () => ({
          status: "ready", run_id: "run-A", stage_id: "stripes",
          payload: { schema_version: "eigen_spectrum.v2", solver_model: "fdm_bdmm", samples },
        }) as never,
      },
    );
    expect(result.modes.map((mode) => mode.sampleIndex)).toEqual([0, 1]);
    for (const mode of result.modes) {
      expect(mode).toMatchObject({ datasetId: "ds", datasetRevision: "rev" });
      expect(mode.bdmmHarmonics).toHaveLength(1);
    }
  });

  it("retains every sample and distinguishes raw mode identity from the envelope index", () => {
    const first = { raw_mode_index: 4, mode_index: 0, band_index: 3,
      envelope_offset_bytes: 0, frequency_hz: 5e9, harmonics: [harmonic] };
    const second = { ...first, raw_mode_index: 7, band_index: 9,
      envelope_offset_bytes: 48, frequency_hz: 6e9 };
    const modes = parseNativeEigenModesPayload({ schema_version: "eigen_spectrum.v2", solver_model: "fdm_bdmm",
      modes: [first], samples: [
        { sample_index: 0, modes: [first] }, { sample_index: 1, modes: [second] },
      ],
    });
    expect(modes.map((mode) => [mode.sampleIndex, mode.modeIndex, mode.bdmmModeIndex, mode.bdmmEnvelopeOffsetBytes]))
      .toEqual([[0, 4, 0, 0], [1, 7, 0, 48]]);
    expect(modes.every((mode) => mode.discretization === "fdm")).toBe(true);
  });

  it("parses signed harmonics from the existing spectrum and switches thickness weights", () => {
    const modes = parseNativeEigenModesPayload({ schema_version: "eigen_spectrum.v2", solver_model: "fdm_bdmm",
      period_m: 1e-7, samples: [{ sample_index: 0, k_rad_per_m: [0, 0, 0], modes: [{
        raw_mode_index: 0, mode_index: 0, band_index: 2, frequency_hz: 5e9, harmonics: [harmonic],
      }] }],
    });
    expect(modes[0]?.bdmmBandIndex).toBe(2);
    const coherent = buildBdmmPlotPoints(modes, "coherent");
    const incoherent = buildBdmmPlotPoints(modes, "incoherent");
    expect(coherent.points[0]).toMatchObject({ order: -1, kRadPerUm: -20, frequencyGHz: 5, strength: 3 });
    expect(incoherent.points[0]).toMatchObject({ xyz: [2, 4, 1], strength: 7 });
    expect(incoherent.points[0]?.color).not.toBe(coherent.points[0]?.color);
  });

  it("shows three zones by default and lets the user inspect higher harmonics", () => {
    const parsed = parseBdmmHarmonics([harmonic, { ...harmonic, order: 2 }]);
    const modes = [{ id: "mode", frequencyGHz: 5, bdmmHarmonics: parsed }];
    expect(buildBdmmPlotPoints(modes, "coherent").points.map(p => p.order)).toEqual([-1]);
    expect(buildBdmmPlotPoints(modes, "coherent", 20000, "all").points).toHaveLength(2);
  });

  it("omits invalid weights and limits chart points without changing source modes", () => {
    expect(parseBdmmHarmonics([{ ...harmonic, coherent_xyz: [-1, 0, 0] }])).toBeUndefined();
    const parsed = parseBdmmHarmonics([harmonic, { ...harmonic, order: 0 }, { ...harmonic, order: 1 }]);
    const modes = [{ id: "mode", frequencyGHz: 5, bdmmHarmonics: parsed }];
    const data = buildBdmmPlotPoints(modes, "coherent", 2);
    expect(data.total).toBe(3);
    expect(data.points).toHaveLength(2);
    expect(parsed).toHaveLength(3);
  });
});

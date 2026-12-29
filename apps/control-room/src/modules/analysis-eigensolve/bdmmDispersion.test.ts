import { describe, expect, it } from "vitest";

import { isFemBdmmSpectrum, parseFemBdmmHarmonics, readFemBdmmMode } from "@/shared/domain/analysis/femBdmm";
import { buildBdmmPlotPoints, buildFemBdmmPlotPoints, parseBdmmHarmonics } from "./bdmmDispersion";
import { loadNativeEigenModesForSource, parseNativeEigenModesPayload } from "./eigensolveModel";

const harmonic = {
  order: -1,
  k_rad_per_m: [-2e7, 0, 0],
  coherent_xyz: [2, 0, 1],
  incoherent_xyz: [2, 4, 1],
};

describe("BDMM unfolded dispersion", () => {
  it.each(["eigen_spectrum.v2", "eigen_spectrum.v3"])(
    "loads %s FEM Bloch weights on a 3D path with repeated raw indices", async (schema_version) => {
      const harmonic3 = (orders: number[], k: number[], weights: number[]) =>
        ({ orders, k_rad_per_m: k, weights_xyz: weights });
      const harmonics = [
        harmonic3([0, 0, 0], [1e6, 2e6, 3e6], [0.2, 0.3, 0.1]),
        harmonic3([0, 1, 0], [1e6, 2e6, 9e6], [0.1, 0, 0.2]),
      ];
      const samples = [0, 1].map((sample_index) => ({
        sample_index, k_vector: [1e6, 2e6, 3e6], path_s: sample_index * 5e6,
        modes: [{ raw_mode_index: 8, frequency_real_hz: (5 + sample_index) * 1e9, bloch_harmonics: harmonics }],
      }));
      const payload = {
        schema_version, solver_id: "fem_cpu_slepc", modes: samples[0]!.modes,
        bdmm: { schema_version: "fem_bdmm.v1", translations_m: [[0, 0, 1e-7], [0, 1e-7, 0]],
          reciprocal_rad_per_m: [[0, 0, 6e7], [0, 6e7, 0]], projection: "consistent_p1_envelope" },
        samples,
      };
      expect(isFemBdmmSpectrum(payload)).toBe(true);
      const result = await loadNativeEigenModesForSource(
        { kind: "saved-run", runId: "run-A", discretization: "fem" } as never,
        {
          fetchDatasets: async () => ({ run_id: "run-A", items: [{
            dataset_id: "ds", stage_id: "bands", product_kind: "modal_eigen", item_count: 2,
          }] }) as never,
          fetchDatasetItems: async () => ({
            dataset_id: "ds", dataset_revision: "rev", total_count: 2,
            items: [0, 1].map((i) => ({ item_id: `legacy-${i}`, sample_id: `legacy-${i}`,
              item_kind: "eigen_mode", display_index: 8, frequency_hz: (5 + i) * 1e9 })),
          }) as never,
          fetchSpectrumV2: async () => ({ status: "ready", run_id: "run-A", stage_id: "bands", payload }) as never,
        },
      );
      expect(result.modes.map((m) => [m.sampleIndex, m.modeIndex, m.pathS])).toEqual([[0, 8, 0], [1, 8, 5e6]]);
      expect(result.modes.every((m) => m.datasetId === "ds" && m.femBdmmHarmonics?.length === 2)).toBe(true);
      const zero = buildFemBdmmPlotPoints(result.modes, "0,0,0");
      expect(zero.orders[0]).toEqual([0, 0, 0]);
      expect(zero.points.map((p) => [p.pathRadPerUm, p.frequencyGHz])).toEqual([[0, 5], [5, 6]]);
      expect(buildFemBdmmPlotPoints(result.modes, "0,1,0").points[0]?.harmonic.weights).toEqual([0.1, 0, 0.2]);
      expect(readFemBdmmMode(payload, 1, 8)?.kVector).toEqual([1e6, 2e6, 3e6]);
      expect(readFemBdmmMode(payload, 1, 0)).toBeNull();
    },
  );

  it("rejects malformed FEM harmonics without affecting ordinary spectra", () => {
    expect(isFemBdmmSpectrum({ schema_version: "eigen_spectrum.v2", samples: [] })).toBe(false);
    expect(parseFemBdmmHarmonics([{ orders: [0, 0, 1.5], k_rad_per_m: [0, 0, 0], weights_xyz: [1, 0, 0] }])).toBeUndefined();
    expect(parseFemBdmmHarmonics([{ orders: [0, 0, 0], k_rad_per_m: [0, 0, 0], weights_xyz: [-1, 0, 0] }])).toBeUndefined();
  });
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

  it("projects y-propagating BDMM spectra onto k_y, unfolds nonzero FEM reciprocal zones, and prioritizes strongest harmonics under limit", () => {
    const kyHarmonics = parseBdmmHarmonics([
      { order: -1, k_rad_per_m: [0, -15e6, 0], coherent_xyz: [0.01, 0.01, 0.01], incoherent_xyz: [0.01, 0.01, 0.01] },
      { order: 0, k_rad_per_m: [0, 5e6, 0], coherent_xyz: [0, 0, 0.9], incoherent_xyz: [0, 0, 0.9] },
      { order: 1, k_rad_per_m: [0, 25e6, 0], coherent_xyz: [0, 0, 0.4], incoherent_xyz: [0, 0, 0.4] },
    ]);
    const yData = buildBdmmPlotPoints([{ id: "m-y", frequencyGHz: 8.5, bdmmHarmonics: kyHarmonics }], "coherent", 2);
    expect(yData.axisLabel).toBe("kᵧ (rad/μm)");
    // Top-2 strongest harmonics (orders 0 and 1) must be kept in order, dropping weak order -1
    expect(yData.points.map((p) => [p.order, p.kRadPerUm])).toEqual([
      [0, 5],
      [1, 25],
    ]);

    // Collinear 1D signed FEM BDMM path q in [-5, +5] rad/um with G = 20 rad/um
    const femModes = [
      {
        id: "s0",
        frequencyGHz: 4.0,
        pathS: 0,
        kVectorRadPerM: [-5e6, 0, 0] as const,
        femBdmmHarmonics: [
          { orders: [-1, 0, 0] as const, k_rad_per_m: [-25e6, 0, 0], kRadPerM: [-25e6, 0, 0] as const, weights: [0, 0, 0.2] as const },
          { orders: [0, 0, 0] as const, k_rad_per_m: [-5e6, 0, 0], kRadPerM: [-5e6, 0, 0] as const, weights: [0, 0, 0.7] as const },
          { orders: [1, 0, 0] as const, k_rad_per_m: [15e6, 0, 0], kRadPerM: [15e6, 0, 0] as const, weights: [0, 0, 0.1] as const },
        ],
      },
      {
        id: "s1",
        frequencyGHz: 4.5,
        pathS: 10e6,
        kVectorRadPerM: [5e6, 0, 0] as const,
        femBdmmHarmonics: [
          { orders: [-1, 0, 0] as const, k_rad_per_m: [-15e6, 0, 0], kRadPerM: [-15e6, 0, 0] as const, weights: [0, 0, 0.8] as const },
          { orders: [0, 0, 0] as const, k_rad_per_m: [5e6, 0, 0], kRadPerM: [5e6, 0, 0] as const, weights: [0, 0, 0.6] as const },
          { orders: [1, 0, 0] as const, k_rad_per_m: [25e6, 0, 0], kRadPerM: [25e6, 0, 0] as const, weights: [0, 0, 0.3] as const },
        ],
      },
    ];
    const minusOne = buildFemBdmmPlotPoints(femModes, "-1,0,0");
    const zeroZone = buildFemBdmmPlotPoints(femModes, "0,0,0");
    const plusOne = buildFemBdmmPlotPoints(femModes, "1,0,0");
    expect(minusOne.points.map((p) => p.pathRadPerUm)).toEqual([-20, -10]);
    expect(zeroZone.points.map((p) => p.pathRadPerUm)).toEqual([0, 10]);
    expect(plusOne.points.map((p) => p.pathRadPerUm)).toEqual([20, 30]);
    // Under limit = 1, the stronger (-1,0,0) point (s1, weight 0.8 > 0.2) is kept
    expect(buildFemBdmmPlotPoints(femModes, "-1,0,0", 1).points.map((p) => p.modeId)).toEqual(["s1"]);
  });
});

import { describe, expect, it } from "vitest";

import { createDerivedDatasetRegistry } from "@/kernel/analysis";
import { DEFAULT_PERMALLOY_PARAMS } from "@/shared/domain/analysis/magnonicsPhysics";
import type { ComplexModeVector } from "@/shared/domain/analysis/modeDiagnostics";
import { createBoundedModeLruLoader } from "./bulkModeLoader";
import {
  buildQualitativeFmrEnvelope,
  getReportedModeEtaCoverage,
  getReportedModeEtaForPlot,
  parseNativeEigenModesPayload,
  resolveEigensolveBundle,
} from "./eigensolveModel";

function circularVector(nodeCount: number): ComplexModeVector {
  const reX = new Float64Array(nodeCount).fill(1);
  const imY = new Float64Array(nodeCount).fill(1);
  return {
    reX,
    imX: new Float64Array(nodeCount),
    reY: new Float64Array(nodeCount),
    imY,
    reZ: new Float64Array(nodeCount),
    imZ: new Float64Array(nodeCount),
  };
}

describe("FMR modal weight and linewidth provenance", () => {
  it("keeps eta unavailable without a source value and only builds a complete qualitative envelope", () => {
    const parsed = parseNativeEigenModesPayload({
      samples: [{
        modes: [{ mode_id: "m0", raw_mode_index: 0, frequency_hz: 5.26e9 }],
      }],
    });
    expect(parsed[0]!.eta).toBeNaN();
    expect(parsed[0]!.etaProvenance).toBe("unavailable");

    const vectorBacked = resolveEigensolveBundle({
      activeSource: null,
      activeDerivedDatasetId: null,
      registry: createDerivedDatasetRegistry(),
      loader: createBoundedModeLruLoader(),
      sortBy: "frequency",
      selectedModeId: parsed[0]!.id,
      allowClientStiffnessEstimate: false,
      material: DEFAULT_PERMALLOY_PARAMS,
      explicitModes: [{
        ...parsed[0]!,
        inlineVector: circularVector(8),
        hasSpatialVector: true,
      }],
    });
    expect(vectorBacked.modes[0]!.eta).toBeNaN();
    expect(vectorBacked.modes[0]!.etaProvenance).toBe("unavailable");
    expect(getReportedModeEtaCoverage(vectorBacked.modes)).toEqual({
      reported: 0,
      total: 1,
      complete: false,
    });

    const partialCoverage = Array.from({ length: 160 }, (_, index) => ({
      ...parsed[0]!,
      eta: index < 10 ? 0.25 : Number.NaN,
    }));
    expect(getReportedModeEtaCoverage(partialCoverage)).toEqual({
      reported: 10,
      total: 160,
      complete: false,
    });
    expect(getReportedModeEtaForPlot(Number.NaN)).toBeNull();
    expect(getReportedModeEtaForPlot(0)).toBe(0);

    const widths = parseNativeEigenModesPayload({
      samples: [{
        modes: [
          { mode_id: "raw-width", raw_mode_index: 0, frequency_hz: 5e9, linewidth_ghz: 0.24 },
          { mode_id: "alpha-width", raw_mode_index: 1, frequency_hz: 5e9, alpha_eff: 0.02 },
          {
            mode_id: "complex-width",
            raw_mode_index: 2,
            frequency_real_hz: 5e9,
            frequency_imag_hz: 0.1e9,
            alpha_eff: 0.03,
          },
        ],
      }],
    });
    expect(widths[0]!.linewidthFwhmGHz).toBeCloseTo(0.24, 6);
    expect(widths[0]!.linewidthProvenance).toBe("solver_reported");
    expect(widths[1]!.linewidthFwhmGHz).toBeCloseTo(0.2, 6);
    expect(widths[1]!.linewidthProvenance).toBe("effective_damping");
    expect(widths[2]!.linewidthFwhmGHz).toBeCloseTo(0.2, 6);
    expect(widths[2]!.linewidthProvenance).toBe("complex_eigenfrequency");

    const envelopeModes = [
      {
        ...parsed[0]!,
        eta: 0.05,
        etaProvenance: "reported" as const,
        linewidthFwhmGHz: 0.05,
        linewidthProvenance: "solver_reported" as const,
      },
      {
        ...parsed[0]!,
        id: "m1",
        frequencyGHz: 8.86,
        eta: 0.92,
        etaProvenance: "reported" as const,
        linewidthFwhmGHz: 0.08,
        linewidthProvenance: "solver_reported" as const,
      },
    ];
    const envelope = buildQualitativeFmrEnvelope(envelopeModes);
    expect(envelope).not.toBeNull();
    expect(Math.max(...envelope!.relativeAmplitude)).toBeCloseTo(1, 12);
    expect(envelope!.freqsGHz[envelope!.relativeAmplitude.indexOf(1)]).toBeCloseTo(8.86, 1);
    expect(buildQualitativeFmrEnvelope([
      envelopeModes[0]!,
      { ...envelopeModes[1]!, eta: Number.NaN, etaProvenance: "unavailable" },
    ])).toBeNull();
    expect(buildQualitativeFmrEnvelope([
      envelopeModes[0]!,
      { ...envelopeModes[1]!, linewidthFwhmGHz: Number.NaN, linewidthProvenance: "unavailable" },
    ])).toBeNull();
  });
});

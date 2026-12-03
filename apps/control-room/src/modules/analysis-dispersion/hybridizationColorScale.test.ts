import { describe, expect, it } from "vitest";

import {
  clampHybridizationIndex,
  classifyHybridizationRegime,
  formatHybridizationIndex,
  interpolateHybridizationColor,
  meanHybridizationIndex,
} from "./hybridizationColorScale";
import { buildEigenDispersionChartModel } from "@/shared/domain/analysis/frequencyDomainChartModels";

describe("hybridizationColorScale", () => {
  const stops = {
    magnon: "rgb(0, 100, 200)",
    polaron: "rgb(150, 50, 200)",
    phonon: "rgb(250, 150, 50)",
  } as const;

  it("clamps and classifies chi_ph regimes across [0, 1]", () => {
    expect(clampHybridizationIndex(-0.5)).toBe(0);
    expect(clampHybridizationIndex(1.5)).toBe(1);
    expect(clampHybridizationIndex(Number.NaN)).toBe(0);

    expect(classifyHybridizationRegime(0.08)).toBe("magnon-like");
    expect(classifyHybridizationRegime(0.5)).toBe("hybridized polaron");
    expect(classifyHybridizationRegime(0.92)).toBe("phonon-like");
    expect(formatHybridizationIndex(0.5)).toBe("0.500 (hybridized polaron)");
  });

  it("interpolates smoothly from magnon (0) through polaron (0.5) to phonon (1)", () => {
    expect(interpolateHybridizationColor(0.0, stops)).toBe("rgb(0, 100, 200)");
    expect(interpolateHybridizationColor(0.5, stops)).toBe("rgb(150, 50, 200)");
    expect(interpolateHybridizationColor(1.0, stops)).toBe("rgb(250, 150, 50)");
    expect(interpolateHybridizationColor(0.25, stops)).toBe("rgb(75, 75, 200)");
    expect(interpolateHybridizationColor(0.75, stops)).toBe("rgb(200, 100, 125)");
  });

  it("computes mean hybridization index ignoring missing entries", () => {
    expect(meanHybridizationIndex([null, undefined])).toBeNull();
    expect(meanHybridizationIndex([0.1, null, 0.9])).toBeCloseTo(0.5, 12);
  });

  it("propagates mode_hybridization_index from dispersion CSV onto chart series points", () => {
    const csv = [
      "sample_index,raw_mode_index,path_s_rad_per_m,frequency_hz,branch_id,mode_hybridization_index",
      "0,0,0,4.92e9,0,0.08",
      "1,0,1.0e7,5.08e9,0,0.52",
      "2,0,2.0e7,5.31e9,0,0.91",
    ].join("\n");
    const model = buildEigenDispersionChartModel({
      status: "ready",
      text: csv,
    });
    expect(model.points.map((p) => p.modeHybridizationIndex)).toEqual([
      0.08,
      0.52,
      0.91,
    ]);
    expect(model.series[0]?.points.map((p) => p.modeHybridizationIndex)).toEqual([
      0.08,
      0.52,
      0.91,
    ]);
  });
});

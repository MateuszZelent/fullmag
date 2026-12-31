import { describe, expect, it } from "vitest";

import {
  checkLinewidthReferenceCompatibility,
  evaluateLinewidthDampingFit,
  type LinewidthDataPoint,
} from "./linewidthDampingModel";

describe("analysis-linewidth-damping linewidthDampingModel", () => {
  it("recovers exact Gilbert damping alpha and inhomogeneous broadening df0 with ellipticity", () => {
    const alphaTrue = 0.008;
    const df0HzTrue = 40e6;
    const ellip = 1.25;
    const freqsHz = [5e9, 10e9, 15e9, 20e9];
    const points: LinewidthDataPoint[] = freqsHz.map((f, i) => ({
      sampleId: `pt-${i}`,
      itemId: `run-${i}`,
      branchId: "fmr-main",
      frequencyHz: f,
      linewidthHz: df0HzTrue + 2 * alphaTrue * ellip * f,
      definition: "fwhm_hz",
      ellipticity: ellip,
      calibrated: true,
    }));

    const res = evaluateLinewidthDampingFit(points);
    expect(res.ok).toBe(true);
    expect(res.alpha!).toBeCloseTo(alphaTrue, 8);
    expect(res.deltaF0Hz!).toBeCloseTo(df0HzTrue, 2);
    expect(res.rSquared!).toBeCloseTo(1.0, 8);
    expect(res.sampleIdsUsed).toEqual(["pt-0", "pt-1", "pt-2", "pt-3"]);
    expect(res.warnings).toEqual([]);
    expect(res.autoAnalyticOverlayEnabled).toBe(false);
  });

  it("blocks mixed or mismatched FWHM/HWHM linewidth definitions cleanly", () => {
    const mixed = evaluateLinewidthDampingFit([
      { sampleId: "p0", frequencyHz: 8e9, linewidthHz: 0.2e9, definition: "fwhm_hz" },
      { sampleId: "p1", frequencyHz: 12e9, linewidthHz: 0.15e9, definition: "hwhm_hz" },
    ]);
    expect(mixed.ok).toBe(false);
    expect(mixed.blockedReason).toContain("Mixed linewidth definitions");

    expect(checkLinewidthReferenceCompatibility("fwhm_hz", "hwhm_hz").compatible).toBe(false);
    expect(checkLinewidthReferenceCompatibility("fwhm_hz", undefined).compatible).toBe(false);
    expect(checkLinewidthReferenceCompatibility("fwhm_hz", "fwhm_hz").compatible).toBe(true);
  });
});

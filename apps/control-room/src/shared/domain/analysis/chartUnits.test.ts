import { describe, expect, it } from "vitest";

import {
  chartDisplayUnitOptions,
  convertChartUnitValue,
  convertFieldOrFluxValue,
  MU_0_T_PER_A_PER_M,
  resolveChartUnit,
} from "./chartUnits";

describe("resolveChartUnit", () => {
  it("resolves canonical dimensionless units without an SI display prefix", () => {
    expect(resolveChartUnit("1")).toMatchObject({
      canonicalUnit: "1",
      dimension: "dimensionless",
      scaleToCanonical: 1,
    });
    expect(resolveChartUnit("")).toMatchObject({
      canonicalUnit: "1",
      dimension: "dimensionless",
      scaleToCanonical: 1,
    });
  });

  it("offers only compatible display units to chart controls", () => {
    expect(chartDisplayUnitOptions("s")).toEqual(
      expect.arrayContaining(["fs", "ps", "ns", "µs", "ms", "s"]),
    );
    expect(chartDisplayUnitOptions("s")).not.toContain("J");
    expect(chartDisplayUnitOptions("J")).toEqual(
      expect.arrayContaining(["zJ", "aJ", "fJ", "pJ", "nJ", "J"]),
    );
    expect(chartDisplayUnitOptions("T")).toEqual(
      expect.arrayContaining(["nT", "µT", "mT", "T"]),
    );
    expect(chartDisplayUnitOptions("1/s")).toEqual(
      expect.arrayContaining(["1/s", "1/ns", "1/ps"]),
    );
    expect(chartDisplayUnitOptions("A/m")).toEqual(
      expect.arrayContaining(["mA/m", "A/m", "kA/m", "MA/m"]),
    );
  });

  it("converts micromagnetic energy, time, flux density, and rate units accurately", () => {
    expect(convertChartUnitValue(1e-18, "J", "aJ")).toBeCloseTo(1, 10);
    expect(convertChartUnitValue(3.5e-15, "J", "fJ")).toBeCloseTo(3.5, 10);
    expect(convertChartUnitValue(4e-20, "J", "zJ")).toBeCloseTo(40, 10);
    expect(convertChartUnitValue(5e-14, "s", "fs")).toBeCloseTo(50, 10);
    expect(convertChartUnitValue(0.15, "T", "mT")).toBeCloseTo(150, 10);
    expect(convertChartUnitValue(2e9, "1/s", "1/ns")).toBeCloseTo(2, 10);
    expect(convertFieldOrFluxValue(1e6, "A/m", "mT")).toBeCloseTo(
      1e6 * MU_0_T_PER_A_PER_M * 1e3,
      8,
    );
  });
});

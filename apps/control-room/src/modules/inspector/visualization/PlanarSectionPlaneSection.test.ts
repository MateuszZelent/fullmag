import { describe, expect, it } from "vitest";

import type { PlanarSectionGeometry } from "@/kernel/visualization/planarSectionModel";

import { sectionFractionFromLength, sectionFractionFromNanometres } from "./PlanarSectionPlaneSection.model";
import { planarCropFromEdit } from "./PlanarCropViewSection.model";

const geometry = {
  plane: "xy", normal: "z", u: "x", v: "y",
  normalMin: -10e-9, normalMax: 30e-9, normalExtent: 40e-9,
  layerCount: null, layerSpacing: null, nativeResolution: null,
} as PlanarSectionGeometry;

const mmGeometry = {
  plane: "xy", normal: "z", u: "x", v: "y",
  normalMin: 0, normalMax: 4e-3, normalExtent: 4e-3,
  layerCount: null, layerSpacing: null, nativeResolution: null,
} as PlanarSectionGeometry;

describe("2D section and crop inputs", () => {
  it("converts nm and adaptive SI lengths to a clamped slice fraction", () => {
    expect(sectionFractionFromNanometres("10", geometry)).toBeCloseTo(0.5, 12);
    expect(sectionFractionFromNanometres("-50", geometry)).toBe(0);
    expect(sectionFractionFromNanometres("90", geometry)).toBe(1);
    expect(sectionFractionFromNanometres("abc", geometry)).toBeNull();
    expect(sectionFractionFromNanometres("", geometry)).toBeNull();
    expect(sectionFractionFromLength("2", mmGeometry, "mm")).toBeCloseTo(0.5, 12);
    expect(sectionFractionFromLength("1000 µm", mmGeometry, "mm")).toBeCloseTo(0.25, 12);
  });

  it("validates one crop limit against the other three across adaptive SI units", () => {
    const base = { u_min_m: -25e-9, u_max_m: 25e-9, v_min_m: -30e-9, v_max_m: 30e-9 };
    const edited = planarCropFromEdit(base, "v_max_m", "10");
    expect("crop" in edited && edited.crop.v_max_m).toBeCloseTo(10e-9);
    expect(planarCropFromEdit(base, "u_min_m", "25")).toEqual({ error: "Minimum must be below the maximum." });
    expect(planarCropFromEdit(base, "v_max_m", "-40")).toEqual({ error: "Maximum must be above the minimum." });
    expect(planarCropFromEdit(base, "u_max_m", "x")).toEqual({ error: "Enter a finite value in nm." });

    const microBase = { u_min_m: -20e-6, u_max_m: 20e-6, v_min_m: -10e-6, v_max_m: 10e-6 };
    const microEdited = planarCropFromEdit(microBase, "u_min_m", "-5", "µm");
    expect("crop" in microEdited && microEdited.crop.u_min_m).toBeCloseTo(-5e-6);
    expect(planarCropFromEdit(microBase, "u_max_m", "x", "µm")).toEqual({ error: "Enter a finite value in µm." });
  });
});

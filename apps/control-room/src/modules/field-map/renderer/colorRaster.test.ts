import { describe, expect, it } from "vitest";

import { colorizeScalarRaster, finiteScalarRange } from "./colorRaster";

describe("scalar raster colorization", () => {
  it("ignores masked and non-finite samples when resolving automatic range", () => {
    expect(
      finiteScalarRange([Number.NaN, -2, 4, 100], [0, 0, 0, 1]),
    ).toEqual({ max: 4, min: -2 });
  });

  it("writes transparent masked pixels and opaque finite samples", () => {
    const pixels = colorizeScalarRaster(
      new Float32Array([0, 1]),
      { max: 1, min: 0 },
      new Uint8Array([0, 1]),
    );
    expect([...pixels]).toEqual([68, 1, 84, 255, 0, 0, 0, 0]);
  });

  it("renders partial and overlap-ambiguous support while masking empty and undefined", () => {
    const values = new Float32Array([0, 1, 2, 3, 4]);
    const mask = new Uint8Array([0, 1, 2, 3, 4]);

    expect(finiteScalarRange(values, mask)).toEqual({ max: 4, min: 0 });
    const pixels = colorizeScalarRaster(values, { max: 4, min: 0 }, mask);
    expect([0, 1, 2, 3, 4].map((index) => pixels[index * 4 + 3])).toEqual([
      255,
      0,
      255,
      0,
      255,
    ]);
  });

  it("uses colormap and opacity as presentation-only color inputs", () => {
    expect(
      [...colorizeScalarRaster([0, 1], { max: 1, min: 0 }, undefined, {
        colormap: "grayscale",
        opacity: 0.5,
      })],
    ).toEqual([0, 0, 0, 128, 255, 255, 255, 128]);
  });

  it("renders every supported scientific palette with distinct colors", () => {
    const palettes = ["coolwarm", "inferno", "jet", "magma", "twilight", "viridis"];
    const colors = palettes.map((colormap) =>
      [...colorizeScalarRaster([0.5], { max: 1, min: 0 }, undefined, { colormap })].slice(0, 3).join(","),
    );

    expect(new Set(colors).size).toBe(palettes.length);
  });

  it("samples cyclic twilight consistently with the shared scalar palette stops", () => {
    const pixels = colorizeScalarRaster(
      new Float32Array([0, 0.5, 1]),
      { min: 0, max: 1 },
      undefined,
      { colormap: "twilight" },
    );
    expect([...pixels]).toEqual([
      47, 20, 54, 255,
      226, 217, 226, 255,
      47, 20, 54, 255,
    ]);
  });

  it("maps a finite constant field to the palette midpoint instead of its low endpoint", () => {
    expect(
      [...colorizeScalarRaster([5], { max: 5, min: 5 }, undefined, { colormap: "viridis" })],
    ).toEqual([51, 144, 132, 255]);
  });

  it("uses the deterministic zero range for empty support and rejects invalid opacity", () => {
    expect(finiteScalarRange([Number.NaN], [1])).toEqual({ min: 0, max: 0 });
    expect(() => colorizeScalarRaster([1], { min: 0, max: 1 }, undefined, { opacity: 2 })).toThrow(
      "Planar raster opacity must be finite and within [0, 1]",
    );
  });
});

describe("direction raster colouring", () => {
  it("colours occupied pixels by world direction and leaves empty pixels transparent", async () => {
    const { colorizeDirectionRaster } = await import("./colorRaster");
    const pixels = colorizeDirectionRaster(
      new Float64Array([1, 0, 0, 0, 0, 1, 0, 0, -1]),
      // Occupancy codes: 0 occupied, 1 empty.
      new Uint8Array([0, 0, 1]),
    );
    expect(Array.from(pixels.slice(0, 4))).toEqual([255, 0, 0, 255]);
    expect(Array.from(pixels.slice(4, 8))).toEqual([255, 255, 255, 255]);
    expect(Array.from(pixels.slice(8, 12))).toEqual([0, 0, 0, 0]);
  });
});

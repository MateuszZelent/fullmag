import { describe, expect, it } from "vitest";

import { computeContourLevels, marchingSquares, marchingSquaresMultiLevel } from "./marchingSquares";

describe("marching squares", () => {
  it("produces the golden diagonal crossing for one active corner", () => {
    expect(marchingSquares([1, 0, 0, 0], 2, 2, 0.5)).toEqual([
      [0, 0.5, 0.5, 0],
    ]);
  });

  it("does not draw contours through masked holes", () => {
    expect(
      marchingSquares([1, 0, 0, 0], 2, 2, 0.5, [0, 0, 1, 0]),
    ).toEqual([]);
  });

  it("draws through explicitly renderable overlap-ambiguous support", () => {
    expect(
      marchingSquares([1, 0, 0, 0], 2, 2, 0.5, [4, 4, 4, 4]),
    ).toEqual([[0, 0.5, 0.5, 0]]);
  });

  it("computes evenly spaced multi-level iso-contours (2D-09)", () => {
    const levels = computeContourLevels(0, 8, 7);
    expect(levels).toEqual([1, 2, 3, 4, 5, 6, 7]);
    const segments = marchingSquaresMultiLevel([0, 8, 0, 8], 2, 2, levels);
    expect(segments).toHaveLength(7);
  });
});

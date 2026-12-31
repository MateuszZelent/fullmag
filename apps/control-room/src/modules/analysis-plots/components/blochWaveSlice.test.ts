import { describe, expect, it } from "vitest";

import {
  type ComplexModeSlice2D,
  computeModeScalarField,
} from "@/shared/domain/analysis/modeDiagnostics";

import { repeatBlochSlice } from "./blochWaveSlice";

const a = 500e-9;
const k = (2 * Math.PI) / (3 * a);
function unit(): ComplexModeSlice2D {
  return {
    plane: "xy", sliceCoordinate: 0, sliceFraction: 0.5,
    nu: 2, nv: 2, uMin: -a / 2, uMax: a / 2, vMin: -a / 2, vMax: a / 2,
    occupancyMask: Uint8Array.of(1, 0, 1, 1),
    vector: {
      reX: Float64Array.of(1, 0, 0.5, 0), imX: Float64Array.of(0, 0, -Math.sqrt(3) / 2, 1),
      reY: Float64Array.of(0, 0, 1, 1), imY: Float64Array.of(1, 0, 0, 0),
      reZ: Float64Array.of(2, 0, -1, 0), imZ: Float64Array.of(0, 0, 0, -2),
    },
  };
}

describe("FDM Bloch phase between periodic cells", () => {
  it("translates the signed component by +a along y in T/3 without phasing the unit cell twice", () => {
    const source = unit();
    const tiled = repeatBlochSlice(source, [0, k, 0], 3);
    const center = 2 * tiled.nu + 2;
    const north = center + 2 * tiled.nu;
    expect([tiled.nu, tiled.nv]).toEqual([6, 6]);
    expect(tiled.vMin).toBeCloseTo(-1.5 * a, 15);
    expect(tiled.uMax).toBeCloseTo(1.5 * a, 15);
    expect(tiled.vector.imX[center + tiled.nu]).toBe(source.vector.imX[2]);
    expect(tiled.vector.imX[north]).toBeCloseTo(-Math.sqrt(3) / 2);
    expect(tiled.vector.reY[north]).toBeCloseTo(Math.sqrt(3) / 2);
    expect(tiled.vector.reZ[north]).toBeCloseTo(-1);
    expect(tiled.occupancyMask[north + 1]).toBe(0);
    const frame = (phase: number) => computeModeScalarField(tiled.vector, "phasor", phase,
      undefined, { component: "x", phasorConvention: "exp_plus_i_omega_t" }).values;
    expect(frame(0)[north]).toBeCloseTo(-0.5);
    expect(frame((2 * Math.PI) / 3)[north]).toBeCloseTo(frame(0)[center]);
    expect(frame((2 * Math.PI) / 3)[north + tiled.nu]).toBeCloseTo(frame(0)[center + tiled.nu]);
  });

  it("respects signed diagonal translations, the zone edge and a one-cell view", () => {
    const source = unit();
    expect(repeatBlochSlice(source, [k, k, 0], 1)).toBe(source);
    const tiled = repeatBlochSlice(source, [-k, k, 0], 6);
    const center = 6 * tiled.nu + 6;
    expect(tiled.vector.imX[center + 2]).toBeCloseTo(Math.sqrt(3) / 2);
    expect(tiled.vector.reX[center + 2 + 2 * tiled.nu]).toBeCloseTo(1);
    expect(repeatBlochSlice(source, [Math.PI / a, 0, 0], 3).vector.reX[16]).toBeCloseTo(-1);
    expect(repeatBlochSlice(source, [0, 0, 0], 3).vector.reX[16]).toBeCloseTo(1);
  });
});

import { describe, expect, it } from "vitest";

import { applyMechanicalDisplacementWarp } from "./MeshPartLayer.model";
import {
  projectTensorField,
  type TensorFieldDescriptor,
} from "@/kernel/api/tensorFieldProjection";
import type { DecodedFieldVector } from "@/kernel/api/codecs/types";

describe("applyMechanicalDisplacementWarp & SymmetricVoigt6 projections", () => {
  it("warps only vertices inside mech_node_indices and leaves airbox vertices untouched", () => {
    // 3 parent vertices: nodes 0, 1 are mechanical; node 2 is an airbox vertex
    const basePositions = new Float32Array([
      0, 0, 0,
      1, 0, 0,
      5, 5, 5,
    ]);
    const displacementField = {
      quantityId: "u",
      nComp: 3,
      pointCount: 2,
      values: new Float64Array([
        0.1, 0.2, 0.3,
        -0.1, 0.4, 0.0,
      ]),
      nodeIndices: new Uint32Array([0, 1]),
    };

    const warped = applyMechanicalDisplacementWarp({
      basePositions,
      displacementField,
      warpScale: 10,
      isAirboxPart: false,
    });
    expect(warped).not.toBe(basePositions);
    // Node 0: [0,0,0] + 10 * [0.1, 0.2, 0.3] = [1, 2, 3]
    expect(warped[0]).toBeCloseTo(1, 5);
    expect(warped[1]).toBeCloseTo(2, 5);
    expect(warped[2]).toBeCloseTo(3, 5);
    // Node 1: [1,0,0] + 10 * [-0.1, 0.4, 0] = [0, 4, 0]
    expect(warped[3]).toBeCloseTo(0, 5);
    expect(warped[4]).toBeCloseTo(4, 5);
    expect(warped[5]).toBeCloseTo(0, 5);
    // Node 2 (airbox): strictly unchanged!
    expect(warped[6]).toBeCloseTo(5, 5);
    expect(warped[7]).toBeCloseTo(5, 5);
    expect(warped[8]).toBeCloseTo(5, 5);

    // Airbox parts are NEVER warped even if warpScale > 0
    expect(
      applyMechanicalDisplacementWarp({
        basePositions,
        displacementField,
        warpScale: 10,
        isAirboxPart: true,
      }),
    ).toBe(basePositions);

    // Zero warp scale returns base array unchanged
    expect(
      applyMechanicalDisplacementWarp({
        basePositions,
        displacementField,
        warpScale: 0,
        isAirboxPart: false,
      }),
    ).toBe(basePositions);
  });

  it("computes exact von_mises, trace, and tensor shear yz/xz on SymmetricVoigt6 fields", () => {
    const voigt6Descriptor: TensorFieldDescriptor = {
      rank: 2,
      shape: [3, 3],
      layout: "symmetric_voigt_6",
      axes: ["spatial", "spatial"],
      component_labels: ["xx", "yy", "zz", "yz", "xz", "xy"],
    };
    // Single point: sxx=100, syy=40, szz=10, syz=20, sxz=-10, sxy=5
    const sigma: DecodedFieldVector = {
      dtype: "float64",
      quantityId: "sigma",
      nComp: 6,
      pointCount: 1,
      valueCount: 6,
      grid: [1, 1, 1],
      values: new Float64Array([100, 40, 10, 20, -10, 5]),
    };
    const vm = projectTensorField(sigma, voigt6Descriptor, "von_mises");
    const expectedVm = Math.sqrt(
      0.5 * ((100 - 40) ** 2 + (40 - 10) ** 2 + (10 - 100) ** 2 + 6 * (20 ** 2 + (-10) ** 2 + 5 ** 2)),
    );
    expect(vm.nComp).toBe(1);
    expect(vm.values[0]).toBeCloseTo(expectedVm, 12);

    const tr = projectTensorField(sigma, voigt6Descriptor, "trace");
    expect(tr.values[0]).toBeCloseTo(150, 12);

    const yz = projectTensorField(sigma, voigt6Descriptor, "yz");
    expect(yz.values[0]).toBeCloseTo(20, 12);

    const xz = projectTensorField(sigma, voigt6Descriptor, "xz");
    expect(xz.values[0]).toBeCloseTo(-10, 12);
  });
});

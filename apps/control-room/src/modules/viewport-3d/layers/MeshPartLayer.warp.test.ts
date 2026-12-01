import { describe, expect, it } from "vitest";

import { isVisualizationAirboxIdentity } from "@/kernel/selection/selectionTypes";
import {
  applyMechanicalDisplacementWarp,
  resolveMechanicalDisplacementRevisionToken,
} from "./MeshPartLayer.model";
import {
  buildWarpedFdmPointPositions,
  prepareFdmCuboidInstanceMatrices,
} from "./FdmCuboidLayer.model";
import type { FdmCuboidInstanceModel } from "./fdmCuboidBuildModel";
import { createViewport3DIndexedPointGeometry } from "../viewport3dPointGeometry";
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

    // C1: Canonical airbox role="air" with non-"__air__" id (e.g. "airbox" or "air_domain")
    // MUST be identified as airbox and NEVER warped!
    const canonicalAirParts = [
      { id: "airbox", object_id: "airbox", role: "air" },
      { id: "air_domain", object_id: "air_domain", role: "air" },
      { id: "__air__", object_id: "__air__", role: "air" },
    ];
    for (const airPart of canonicalAirParts) {
      expect(isVisualizationAirboxIdentity(airPart)).toBe(true);
      expect(
        applyMechanicalDisplacementWarp({
          basePositions,
          displacementField,
          warpScale: 10,
          isAirboxPart: isVisualizationAirboxIdentity(airPart),
        }),
      ).toBe(basePositions);
    }

    // Solid & magnetic parts are NOT airbox
    expect(isVisualizationAirboxIdentity({ id: "yig_film", object_id: "yig_film", role: "magnetic_object" })).toBe(false);
    expect(isVisualizationAirboxIdentity({ id: "ggg_sub", object_id: "ggg_sub", role: "solid_object" })).toBe(false);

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

  it("advances FDM & FEM warp revision tokens across live time-step updates with identical pointCount (C4)", () => {
    const model: FdmCuboidInstanceModel = {
      cellIndices: new Uint32Array([0, 1]),
      centers: new Float32Array([0, 0, 0, 1, 0, 0]),
      count: 2,
      grid: [2, 1, 1],
      matrices: new Float32Array([
        1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1,
        1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 1, 0, 0, 1,
      ]),
      matrixContentRevision: "base-mat-v1",
      membershipRevision: "base-mem-v1",
      objectIds: new Uint32Array([0, 0]),
      origin: [0, 0, 0],
      spacing: [1, 1, 1],
    };

    const uStep1: DecodedFieldVector = {
      dtype: "float64",
      quantityId: "u",
      nComp: 3,
      pointCount: 2,
      valueCount: 6,
      grid: [2, 1, 1],
      values: new Float64Array([0.01, 0.0, 0.0, 0.02, 0.0, 0.0]),
    };
    const uStep2: DecodedFieldVector = {
      dtype: "float64",
      quantityId: "u",
      nComp: 3,
      pointCount: 2,
      valueCount: 6,
      grid: [2, 1, 1],
      values: new Float64Array([0.05, -0.01, 0.0, 0.08, 0.02, 0.0]),
    };

    const prep1a = prepareFdmCuboidInstanceMatrices(model, null, "fdm-test", {
      displacementField: uStep1,
      warpScale: 100,
    });
    const prep1b = prepareFdmCuboidInstanceMatrices(model, null, "fdm-test", {
      displacementField: uStep1,
      warpScale: 100,
    });
    const prep2 = prepareFdmCuboidInstanceMatrices(model, null, "fdm-test", {
      displacementField: uStep2,
      warpScale: 100,
    });

    // Same immutable buffer -> stable revision (no redundant GPU upload)
    expect(prep1a.contentRevision).toBe(prep1b.contentRevision);
    // Updated live frame with identical pointCount & warpScale -> MUST advance contentRevision & matrices!
    expect(prep2.contentRevision).not.toBe(prep1a.contentRevision);
    expect(prep1a.matrices[12]).toBeCloseTo(1.0, 5);
    expect(prep2.matrices[12]).toBeCloseTo(5.0, 5);

    // FEM displacement revision token also advances on new buffer or value change
    const tok1 = resolveMechanicalDisplacementRevisionToken(uStep1);
    const tok2 = resolveMechanicalDisplacementRevisionToken(uStep2);
    expect(tok1).not.toBe(tok2);

    // FDM points pass centers warp identically to cuboid matrices
    const warpedPoints = buildWarpedFdmPointPositions({
      model,
      geometryScope: "full",
      displacementField: uStep2,
      warpScale: 100,
    });
    expect(warpedPoints).not.toBeNull();
    expect(warpedPoints![0]).toBeCloseTo(5.0, 5);
    expect(warpedPoints![1]).toBeCloseTo(-1.0, 5);
    expect(warpedPoints![3]).toBeCloseTo(9.0, 5);
    expect(warpedPoints![4]).toBeCloseTo(2.0, 5);

    // Unwarped points when warpScale === 0 match model.centers
    expect(
      buildWarpedFdmPointPositions({
        model,
        geometryScope: "full",
        displacementField: uStep2,
        warpScale: 0,
      }),
    ).toBe(model.centers);
  });

  it("warps both surface vertices and point overlays when coloring by sigma:von_mises with active u carrier (I2)", () => {
    const basePositions = new Float32Array([0, 0, 0, 1, 0, 0]);
    const uCarrier = {
      quantityId: "u",
      nComp: 3,
      pointCount: 2,
      values: new Float64Array([0.2, 0.3, 0.4, -0.1, 0.5, 0.2]),
      nodeIndices: new Uint32Array([0, 1]),
    };
    const warpedPositions = applyMechanicalDisplacementWarp({
      basePositions,
      displacementField: uCarrier,
      warpScale: 5,
      isAirboxPart: false,
    });
    const pointGeom = createViewport3DIndexedPointGeometry(
      { nodeCount: 2, positions: warpedPositions },
      { nodeIndices: new Uint32Array([0, 1]) },
    );
    expect(pointGeom).not.toBeNull();
    const posAttr = pointGeom!.getAttribute("position");
    expect(posAttr.getX(0)).toBeCloseTo(1.0, 5);
    expect(posAttr.getY(0)).toBeCloseTo(1.5, 5);
    expect(posAttr.getZ(0)).toBeCloseTo(2.0, 5);
    expect(posAttr.getX(1)).toBeCloseTo(0.5, 5);
    expect(posAttr.getY(1)).toBeCloseTo(2.5, 5);
    expect(posAttr.getZ(1)).toBeCloseTo(1.0, 5);
    pointGeom!.dispose();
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

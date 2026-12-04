import { describe, expect, it } from "vitest";

import type { Viewport3DPrimitiveObject } from "../viewport3dPrimitiveModel";
import {
  applyViewport3DTrimPreset,
  DEFAULT_VIEWPORT_3D_TRIM_STATE,
} from "../viewport3dTrimModel";
import {
  buildPrimitiveCutCapData,
  resolveActiveTrimCutPlanes,
  sliceFemVolumeByTrim,
} from "./viewport3dVolumeCutCap";

const sphereBounds = {
  center: [0, 0, 0] as [number, number, number],
  radius: 100e-9,
  size: [200e-9, 200e-9, 200e-9] as [number, number, number],
};

function makePrimitive(
  kind: Viewport3DPrimitiveObject["kind"],
  size: [number, number, number] = [200e-9, 200e-9, 200e-9],
): Viewport3DPrimitiveObject {
  return {
    bounds: {
      center: [0, 0, 0],
      radius: Math.hypot(...size) / 2,
      size,
    },
    csgPreview: null,
    fallbackLabel: "primitive",
    geometryKey: `object:${kind}`,
    kind,
    label: kind,
    localSize: size,
    magnetizationTexturePreview: null,
    meshState: "primitive-only",
    objectId: `obj-${kind}`,
    sceneRevision: 1,
  };
}

describe("viewport3dVolumeCutCap", () => {
  it("builds an exact circular interior disk for a half-cut 3D sphere", () => {
    const halfX = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-x");
    const cap = buildPrimitiveCutCapData(makePrimitive("sphere"), halfX, sphereBounds);
    expect(cap).not.toBeNull();
    expect(cap!.indices.length).toBeGreaterThan(100);

    // Every vertex must lie on the cut plane x = 0 and within sphere radius 100 nm
    let maxR = 0;
    for (let i = 0; i < cap!.positionsWorld.length; i += 3) {
      const x = cap!.positionsWorld[i]!;
      const y = cap!.positionsWorld[i + 1]!;
      const z = cap!.positionsWorld[i + 2]!;
      expect(Math.abs(x)).toBeLessThan(1e-12);
      const r = Math.hypot(y, z);
      expect(r).toBeLessThanOrEqual(100e-9 + 1e-12);
      maxR = Math.max(maxR, r);
      // Outward normal faces +X (into removed half)
      expect(cap!.normalsWorld[i]).toBeCloseTo(1, 5);
    }
    expect(maxR).toBeCloseTo(100e-9, 10);
  });

  it("builds three orthogonal quarter-disk caps meeting at the center for an octant sphere cutaway", () => {
    const octant = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "octant");
    const planes = resolveActiveTrimCutPlanes(octant, sphereBounds);
    expect(planes).toHaveLength(3);

    const cap = buildPrimitiveCutCapData(makePrimitive("sphere"), octant, sphereBounds);
    expect(cap).not.toBeNull();

    let countX = 0;
    let countY = 0;
    let countZ = 0;
    for (let i = 0; i < cap!.positionsWorld.length; i += 3) {
      const x = cap!.positionsWorld[i]!;
      const y = cap!.positionsWorld[i + 1]!;
      const z = cap!.positionsWorld[i + 2]!;
      const nx = cap!.normalsWorld[i]!;
      const ny = cap!.normalsWorld[i + 1]!;
      const nz = cap!.normalsWorld[i + 2]!;
      // All octant cut vertices must lie in the removed octant's boundary closure: x>=0, y<=0, z>=0
      expect(x).toBeGreaterThanOrEqual(-1e-12);
      expect(y).toBeLessThanOrEqual(1e-12);
      expect(z).toBeGreaterThanOrEqual(-1e-12);
      if (Math.abs(nx) > 0.9) countX += 1;
      if (Math.abs(ny) > 0.9) countY += 1;
      if (Math.abs(nz) > 0.9) countZ += 1;
    }
    expect(countX).toBeGreaterThan(20);
    expect(countY).toBeGreaterThan(20);
    expect(countZ).toBeGreaterThan(20);
  });

  it("builds interior cut caps for boxes and cylinders", () => {
    const slab = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "slab-z");
    const boxCap = buildPrimitiveCutCapData(makePrimitive("box"), slab, sphereBounds);
    expect(boxCap).not.toBeNull();
    expect(boxCap!.indices.length).toBeGreaterThan(100);

    const cylHalf = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-x");
    const cylCap = buildPrimitiveCutCapData(makePrimitive("cylinder"), cylHalf, sphereBounds);
    expect(cylCap).not.toBeNull();
    expect(cylCap!.indices.length).toBeGreaterThan(20);
  });

  it("slices a FEM volume element mesh and linearly interpolates nodal scalar and vector fields onto the cut plane", () => {
    // Unit cube hex8 from [0,0,0] to [1,1,1] with scalar = x and vector = (x, y, z)
    const positions = new Float32Array([
      0, 0, 0, // 0
      1, 0, 0, // 1
      1, 1, 0, // 2
      0, 1, 0, // 3
      0, 0, 1, // 4
      1, 0, 1, // 5
      1, 1, 1, // 6
      0, 1, 1, // 7
    ]);
    const scalarValues = new Float32Array([0, 1, 1, 0, 0, 1, 1, 0]);
    const vectorValues = new Float32Array(positions);
    const topology = {
      cellNodes: new Uint32Array([0, 1, 2, 3, 4, 5, 6, 7]),
      cellOffsets: new Uint32Array([0, 8]),
      cellTypes: new Uint32Array([4]), // Hex8
      indices: new Uint32Array(),
      nodeCount: 8,
    };
    const bounds = {
      center: [0.5, 0.5, 0.5] as [number, number, number],
      radius: Math.sqrt(3) / 2,
      size: [1, 1, 1] as [number, number, number],
    };
    const halfX = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-x");

    const sliced = sliceFemVolumeByTrim({
      bounds,
      positions,
      scalarValues,
      topology,
      trim: halfX,
      vectorValues,
    });
    expect(sliced).not.toBeNull();
    expect(sliced!.triangleCount).toBeGreaterThanOrEqual(2);
    expect(sliced!.scalarValues).toBeDefined();
    expect(sliced!.vectorValues).toBeDefined();

    // Every sliced vertex lies on x = 0.5 with interpolated scalar = 0.5 and vector.x = 0.5
    const vertCount = sliced!.positions.length / 3;
    for (let i = 0; i < vertCount; i += 1) {
      expect(sliced!.positions[i * 3]).toBeCloseTo(0.5, 5);
      expect(sliced!.scalarValues![i]).toBeCloseTo(0.5, 5);
      expect(sliced!.vectorValues![i * 3]).toBeCloseTo(0.5, 5);
      expect(sliced!.normals[i * 3]).toBeCloseTo(1, 5);
    }
  });

  it("skips AABB caps for composite primitives and offsets cylinder-cylinder-difference inner hole by outerCenter", () => {
    const bounds = {
      center: [10e-9, 0, 0] as [number, number, number],
      radius: 100e-9,
      size: [200e-9, 200e-9, 40e-9] as [number, number, number],
    };
    const halfZ = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-z");

    const compositeCap = buildPrimitiveCutCapData(
      {
        bounds,
        kind: "composite",
        localSize: [200e-9, 200e-9, 40e-9],
        objectId: "torus-1",
      } as never,
      halfZ,
      bounds,
    );
    expect(compositeCap).toBeNull();

    const ringCap = buildPrimitiveCutCapData(
      {
        bounds,
        csgPreview: {
          cylinderAxis: [0, 0, 1],
          innerCenter: [10e-9, 0, 0],
          innerHeight: 60e-9,
          innerRadius: 45e-9,
          kind: "cylinder-cylinder-difference",
          outerCenter: [10e-9, 0, 0],
          outerHeight: 40e-9,
          outerRadius: 100e-9,
        },
        kind: "cylinder-cylinder-difference",
        localSize: [200e-9, 200e-9, 40e-9],
        objectId: "ring-1",
        transform: { translation: [10e-9, 0, 0] },
      } as never,
      halfZ,
      bounds,
    );
    expect(ringCap).not.toBeNull();
    // No triangle centroid may fall inside the inner hole centered at x = 10nm (local 0)
    const { indices, positionsWorld } = ringCap!;
    for (let i = 0; i < indices.length; i += 3) {
      const ia = indices[i]! * 3;
      const ib = indices[i + 1]! * 3;
      const ic = indices[i + 2]! * 3;
      const cx = (positionsWorld[ia]! + positionsWorld[ib]! + positionsWorld[ic]!) / 3 - 10e-9;
      const cy = (positionsWorld[ia + 1]! + positionsWorld[ib + 1]! + positionsWorld[ic + 1]!) / 3;
      expect(Math.hypot(cx, cy)).toBeGreaterThanOrEqual(44e-9);
    }
  });
});

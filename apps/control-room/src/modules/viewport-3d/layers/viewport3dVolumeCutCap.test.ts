import { describe, expect, it } from "vitest";

import type { Viewport3DPrimitiveObject } from "../viewport3dPrimitiveModel";
import {
  applyViewport3DTrimPreset,
  DEFAULT_VIEWPORT_3D_TRIM_STATE,
  normalizeViewport3DTrimState,
} from "../viewport3dTrimModel";
import {
  buildPrimitiveCutCapData,
  resolveActiveTrimCutPlanes,
  sliceFdmVolumeByTrim,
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

  it("cuts protruding geometry even when all parent corners miss the plane", () => {
    const positions = new Float32Array([
      -0.125, 0, 1, -0.125, 1, 0, -0.125, 0, 0, -1.125, 0, 0,
    ]);
    const topology = { indices: new Uint32Array([0, 1, 2, 3]), nodeCount: 4 };
    const trim = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-x");
    const bounds = {
      center: [0, 0, 0] as [number, number, number],
      radius: 2,
      size: [4, 4, 4] as [number, number, number],
    };
    const scalarValues = new Float32Array([0, 2, 4, 6]);
    const complexRealValues = new Float32Array([0, 0, 0, 2, 0, 0, 4, 0, 0, 6, 0, 0]);
    const input = {
      positions, trim, bounds, scalarValues, complexRealValues,
      complexImagValues: complexRealValues.map(x => -2 * x),
    };
    expect(sliceFemVolumeByTrim({ ...input, topology })).toBeNull();
    const curved = {
      ...topology,
      quadraticGeometry: {
        edges: new Uint32Array([0, 1, 0, 2, 0, 3, 1, 2, 1, 3, 2, 3]),
        pointsM: new Float64Array([
          0.125, 0.5, 0.5, -0.125, 0, 0.5, -0.625, 0, 0.5,
          -0.125, 0.5, 0, -0.625, 0.5, 0, -0.625, 0, 0,
        ]),
      },
    };
    const cap = sliceFemVolumeByTrim({ ...input, topology: curved });
    expect(cap!.triangleCount).toBeGreaterThan(0);
    // Plane x=0 intersects A--AB at t=1/2, i.e. (0, 1/4, 3/4).
    const point = cap!.positions.findIndex((x, i, data) =>
      i % 3 === 0 && x === 0 && data[i + 1] === 0.25 && data[i + 2] === 0.75);
    expect(point).toBeGreaterThanOrEqual(0);
    expect(cap!.scalarValues![point / 3]).toBe(0.5);
    expect(cap!.complexRealValues![point]).toBe(0.5);
    expect(cap!.complexImagValues![point]).toBe(-1);
    expect(sliceFemVolumeByTrim({
      ...input, topology: curved, allowedNodes: new Set([0, 1, 2]),
    })).toBeNull();
    expect(sliceFemVolumeByTrim({
      ...input, topology: curved, elementRange: { start: 1, count: 1 },
    })).toBeNull();
    expect(sliceFemVolumeByTrim({ ...input, topology: curved, maxTriangles: 1 })!.triangleCount).toBe(1);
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

  it("isolates FEM parts via allowedNodes fallback, interpolates complex modal fields, and balances multi-plane budgets", () => {
    // Two disjoint Tet4 elements: Element 0 (magnet, nodes 0..3) in x in [0,1], Element 1 (airbox, nodes 4..7) in x in [0,1] shifted to y in [10,11]
    const positions = new Float32Array([
      0, 0, 0,
      1, 0, 0,
      0.5, 1, 0,
      0.5, 0.5, 1,
      0, 10, 0,
      1, 10, 0,
      0.5, 11, 0,
      0.5, 10.5, 1,
    ]);
    const complexReal = new Float32Array(8 * 3);
    const complexImag = new Float32Array(8 * 3);
    for (let n = 0; n < 8; n += 1) {
      complexReal[n * 3] = positions[n * 3]!; // Re(mx) = x
      complexImag[n * 3 + 2] = 2 * positions[n * 3]!; // Im(mz) = 2x
    }
    const topology = {
      cellNodes: new Uint32Array([0, 1, 2, 3, 4, 5, 6, 7]),
      cellOffsets: new Uint32Array([0, 4, 8]),
      cellTypes: new Uint32Array([1, 1]), // Tet4
      indices: new Uint32Array(),
      nodeCount: 8,
    };
    const bounds = {
      center: [0.5, 0.5, 0.5] as [number, number, number],
      radius: 1,
      size: [1, 1, 1] as [number, number, number],
    };
    const halfX = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-x");
    const sliced = sliceFemVolumeByTrim({
      allowedNodes: new Set([0, 1, 2, 3]),
      bounds,
      complexImagValues: complexImag,
      complexRealValues: complexReal,
      positions,
      topology,
      trim: halfX,
    });
    expect(sliced).not.toBeNull();
    expect(sliced!.complexRealValues).toBeDefined();
    expect(sliced!.complexImagValues).toBeDefined();
    // Airbox element (y in [10, 11]) must be completely excluded
    for (let i = 0; i < sliced!.positions.length; i += 3) {
      expect(sliced!.positions[i]).toBeCloseTo(0.5, 5);
      expect(sliced!.positions[i + 1]).toBeLessThan(2);
      expect(sliced!.complexRealValues![i]).toBeCloseTo(0.5, 4);
      expect(sliced!.complexImagValues![i + 2]).toBeCloseTo(1.0, 4);
    }

    // Balanced multi-plane budget on octant cutaway (3 planes) with tight maxTriangles
    const hexPositions = new Float32Array([
      0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0,
      0, 0, 1, 1, 0, 1, 1, 1, 1, 0, 1, 1,
    ]);
    const hexTopo = {
      cellNodes: new Uint32Array([0, 1, 2, 3, 4, 5, 6, 7]),
      cellOffsets: new Uint32Array([0, 8]),
      cellTypes: new Uint32Array([4]),
      indices: new Uint32Array(),
      nodeCount: 8,
    };
    const octant = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "octant");
    const budgeted = sliceFemVolumeByTrim({
      bounds,
      maxTriangles: 9, // 3 per plane
      positions: hexPositions,
      topology: hexTopo,
      trim: octant,
    });
    expect(budgeted).not.toBeNull();
    const axesHit = new Set<string>();
    for (let i = 0; i < budgeted!.normals.length; i += 3) {
      if (Math.abs(budgeted!.normals[i]!) > 0.9) axesHit.add("x");
      if (Math.abs(budgeted!.normals[i + 1]!) > 0.9) axesHit.add("y");
      if (Math.abs(budgeted!.normals[i + 2]!) > 0.9) axesHit.add("z");
    }
    expect(axesHit.size).toBe(3);
  });

  it("slices 3D FDM spheres (Half X, Octant, oblique tilt), 2D FDM sheets (nz=1), and variable-dz multilayers with exact cell ordinals", () => {
    // 8x8x8 FDM sphere mask of radius 40nm
    const shape: [number, number, number] = [8, 8, 8];
    const spacing: [number, number, number] = [10e-9, 10e-9, 10e-9];
    const origin: [number, number, number] = [-40e-9, -40e-9, -40e-9];
    const bounds = {
      center: [0, 0, 0] as [number, number, number],
      radius: 40e-9 * Math.sqrt(3),
      size: [80e-9, 80e-9, 80e-9] as [number, number, number],
    };
    const activeSet = new Set<number>();
    for (let iz = 0; iz < 8; iz += 1) {
      for (let iy = 0; iy < 8; iy += 1) {
        for (let ix = 0; ix < 8; ix += 1) {
          const cx = origin[0] + (ix + 0.5) * spacing[0];
          const cy = origin[1] + (iy + 0.5) * spacing[1];
          const cz = origin[2] + (iz + 0.5) * spacing[2];
          if (Math.hypot(cx, cy, cz) <= 38e-9) {
            activeSet.add(ix + iy * 8 + iz * 64);
          }
        }
      }
    }

    // 1. Axis-aligned Half X on 3D FDM sphere
    const halfX = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-x");
    const halfCap = sliceFdmVolumeByTrim({
      bounds,
      isCellActive: (cell) => activeSet.has(cell),
      origin,
      shape,
      spacing,
      trim: halfX,
    });
    expect(halfCap).not.toBeNull();
    expect(halfCap!.triangleCount).toBeGreaterThan(20);
    expect(halfCap!.cellOrdinals.length).toBe(halfCap!.positions.length / 3);
    for (let v = 0; v < halfCap!.cellOrdinals.length; v += 1) {
      expect(activeSet.has(halfCap!.cellOrdinals[v]!)).toBe(true);
      expect(halfCap!.positions[v * 3]).toBeCloseTo(0, 12);
      expect(halfCap!.normals[v * 3]).toBeCloseTo(1, 5);
    }

    // 2. Octant cutaway on 3D FDM sphere emits caps on all 3 planes
    const octant = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "octant");
    const octCap = sliceFdmVolumeByTrim({
      bounds,
      isCellActive: (cell) => activeSet.has(cell),
      origin,
      shape,
      spacing,
      trim: octant,
    });
    expect(octCap).not.toBeNull();
    const octAxes = new Set<string>();
    for (let i = 0; i < octCap!.normals.length; i += 3) {
      if (Math.abs(octCap!.normals[i]!) > 0.9) octAxes.add("x");
      if (Math.abs(octCap!.normals[i + 1]!) > 0.9) octAxes.add("y");
      if (Math.abs(octCap!.normals[i + 2]!) > 0.9) octAxes.add("z");
    }
    expect(octAxes.size).toBe(3);

    // 3. Oblique tilted cut plane on 3D FDM sphere
    const oblique = normalizeViewport3DTrimState({
      mode: "plane",
      axis: "x",
      position: 0.5,
      azimuthDeg: 35,
      elevationDeg: 20,
      showCap: true,
    });
    const obliqueCap = sliceFdmVolumeByTrim({
      bounds,
      isCellActive: (cell) => activeSet.has(cell),
      origin,
      shape,
      spacing,
      trim: oblique,
    });
    expect(obliqueCap).not.toBeNull();
    expect(obliqueCap!.triangleCount).toBeGreaterThan(20);
    for (const ordinal of obliqueCap!.cellOrdinals) {
      expect(activeSet.has(ordinal)).toBe(true);
    }

    // 4. 2D FDM thin film (nz = 1) sliced by Half X AND Half Z
    const sheetBounds = {
      center: [0, 0, 1e-9] as [number, number, number],
      radius: 100e-9,
      size: [160e-9, 160e-9, 2e-9] as [number, number, number],
    };
    const sheetHalfX = sliceFdmVolumeByTrim({
      bounds: sheetBounds,
      origin: [-80e-9, -80e-9, 0],
      shape: [16, 16, 1],
      spacing: [10e-9, 10e-9, 2e-9],
      trim: halfX,
    });
    expect(sheetHalfX).not.toBeNull();
    expect(sheetHalfX!.triangleCount).toBe(16 * 2); // 16 quads across Y, 1 cell thick in Z

    const halfZ = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-z");
    const sheetHalfZ = sliceFdmVolumeByTrim({
      bounds: sheetBounds,
      origin: [-80e-9, -80e-9, 0],
      shape: [16, 16, 1],
      spacing: [10e-9, 10e-9, 2e-9],
      trim: halfZ,
    });
    expect(sheetHalfZ).not.toBeNull();
    expect(sheetHalfZ!.triangleCount).toBe(16 * 16 * 2);

    // 5. Variable-dz native multilayer (Layer 1 z in [0, 2nm], Layer 2 z in [2nm, 5nm])
    const multilayerBounds = {
      center: [0, 0, 2.5e-9] as [number, number, number],
      radius: 60e-9,
      size: [80e-9, 80e-9, 5e-9] as [number, number, number],
    };
    const layer1Cap = sliceFdmVolumeByTrim({
      bounds: multilayerBounds,
      origin: [-40e-9, -40e-9, 0],
      shape: [8, 8, 2],
      spacing: [10e-9, 10e-9, 1e-9],
      trim: halfX,
    });
    const layer2Cap = sliceFdmVolumeByTrim({
      bounds: multilayerBounds,
      origin: [-40e-9, -40e-9, 2e-9],
      shape: [8, 8, 2],
      spacing: [10e-9, 10e-9, 1.5e-9],
      trim: halfX,
    });
    expect(layer1Cap).not.toBeNull();
    expect(layer2Cap).not.toBeNull();
    let maxZ1 = -Infinity;
    let minZ2 = Infinity;
    for (let i = 2; i < layer1Cap!.positions.length; i += 3) {
      maxZ1 = Math.max(maxZ1, layer1Cap!.positions[i]!);
    }
    for (let i = 2; i < layer2Cap!.positions.length; i += 3) {
      minZ2 = Math.min(minZ2, layer2Cap!.positions[i]!);
    }
    // Touching flush at z = 2nm without overlap
    expect(maxZ1).toBeCloseTo(2e-9, 14);
    expect(minZ2).toBeCloseTo(2e-9, 14);
  });
});

import { Matrix4, Vector3 } from "three";

import type { DecodedFieldVector, DecodedTopology } from "@/kernel/api/codecs";
import type { MechanicalDisplacementCarrier } from "./MeshPartLayer.model";
import type { Viewport3DPrimitiveObject } from "../viewport3dPrimitiveModel";
import { quadraticDisplayPositions } from "../viewport3dQuadraticDisplay";
import { QUADRATIC_TET_CHILDREN, writeQuadraticTet } from "../viewport3dTopologyIndexModel";
import type { Viewport3DBounds } from "../viewport3dRenderModel";
import {
  cellEnd,
  cellStart,
  cellType,
  topologyCellCsr,
  type Viewport3DTopologyCells,
} from "../viewport3dTopologyCells";
import {
  buildOrthonormalBasisForNormal,
  resolveViewport3DTrimBoxWorld,
  resolveViewport3DTrimCornerWorld,
  resolveViewport3DTrimPlane,
  type Viewport3DTrimState,
} from "../viewport3dTrimModel";
import { composePrimitiveObjectWorldMatrix } from "./textureSurfacePreviewGeometry";

export interface TrimHalfSpace {
  /** Points with `dot(normal, p) + constant >= 0` are KEPT. */
  readonly normal: readonly [number, number, number];
  readonly constant: number;
}

export interface TrimCutCapPlaneSpec {
  /** Outward-facing normal of the rendered cut cap (points into the removed side). */
  readonly outwardNormal: readonly [number, number, number];
  /** Point lying on the cut plane. */
  readonly point: readonly [number, number, number];
  /** Signed plane constant for `dot(outwardNormal, p) + constant == 0`. */
  readonly constant: number;
  /** Additional half-spaces that bound this cut face (for `box` and `corner` modes). */
  readonly clipHalfSpaces: readonly TrimHalfSpace[];
}

export interface PrimitiveCutCapMeshData {
  readonly positionsWorld: Float32Array;
  readonly normalsWorld: Float32Array;
  readonly indices: Uint32Array;
}

export interface FemCutCapSliceResult {
  readonly positions: Float32Array;
  readonly normals: Float32Array;
  readonly scalarValues?: Float32Array;
  readonly vectorValues?: Float32Array;
  readonly complexRealValues?: Float32Array;
  readonly complexImagValues?: Float32Array;
  readonly triangleCount: number;
}

export interface FdmCutCapSliceResult {
  readonly positions: Float32Array;
  readonly normals: Float32Array;
  /** Global FDM grid cell ordinal for each emitted vertex (length === positions.length / 3). */
  readonly cellOrdinals: Uint32Array;
  readonly triangleCount: number;
}

interface Vec3 {
  x: number;
  y: number;
  z: number;
}

function dot3(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): number {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

function halfSpaceFromPointAndNormal(
  point: readonly [number, number, number],
  normal: readonly [number, number, number],
): TrimHalfSpace {
  return {
    normal,
    constant: -dot3(normal, point),
  };
}

/**
 * Resolves the active world-space interior cut cap planes and their bounding
 * half-spaces for `plane`, `box`, and `corner` (octant/quarter) trim modes.
 */
export function resolveActiveTrimCutPlanes(
  trim: Viewport3DTrimState,
  bounds: Viewport3DBounds | null,
): TrimCutCapPlaneSpec[] {
  if (!bounds || trim.mode === "off") return [];

  if (trim.mode === "plane") {
    const plane = resolveViewport3DTrimPlane(trim, bounds);
    // Outward normal of the cut cap points toward the removed side (-plane.normal).
    const outwardNormal: [number, number, number] = [
      -plane.normal[0],
      -plane.normal[1],
      -plane.normal[2],
    ];
    return [
      {
        outwardNormal,
        point: plane.point,
        constant: -dot3(outwardNormal, plane.point),
        clipHalfSpaces: [],
      },
    ];
  }

  if (trim.mode === "box") {
    const box = resolveViewport3DTrimBoxWorld(trim, bounds);
    const planes: TrimCutCapPlaneSpec[] = [];
    const axes: Array<{
      index: 0 | 1 | 2;
      minT: number;
      maxT: number;
      negNormal: [number, number, number];
      posNormal: [number, number, number];
    }> = [
      { index: 0, minT: trim.boxMin[0], maxT: trim.boxMax[0], negNormal: [-1, 0, 0], posNormal: [1, 0, 0] },
      { index: 1, minT: trim.boxMin[1], maxT: trim.boxMax[1], negNormal: [0, -1, 0], posNormal: [0, 1, 0] },
      { index: 2, minT: trim.boxMin[2], maxT: trim.boxMax[2], negNormal: [0, 0, -1], posNormal: [0, 0, 1] },
    ];
    const allBoxHalfSpaces: TrimHalfSpace[] = [
      halfSpaceFromPointAndNormal([box.min[0], 0, 0], [1, 0, 0]),
      halfSpaceFromPointAndNormal([box.max[0], 0, 0], [-1, 0, 0]),
      halfSpaceFromPointAndNormal([0, box.min[1], 0], [0, 1, 0]),
      halfSpaceFromPointAndNormal([0, box.max[1], 0], [0, -1, 0]),
      halfSpaceFromPointAndNormal([0, 0, box.min[2]], [0, 0, 1]),
      halfSpaceFromPointAndNormal([0, 0, box.max[2]], [0, 0, -1]),
    ];

    for (const axis of axes) {
      const otherHalfSpaces = allBoxHalfSpaces.filter(
        (_hs, idx) => Math.floor(idx / 2) !== axis.index,
      );
      if (axis.minT > 1e-4) {
        const point: [number, number, number] = [...bounds.center];
        point[axis.index] = box.min[axis.index];
        const outwardNormal = trim.invert ? axis.posNormal : axis.negNormal;
        planes.push({
          outwardNormal,
          point,
          constant: -dot3(outwardNormal, point),
          clipHalfSpaces: otherHalfSpaces,
        });
      }
      if (axis.maxT < 1 - 1e-4) {
        const point: [number, number, number] = [...bounds.center];
        point[axis.index] = box.max[axis.index];
        const outwardNormal = trim.invert ? axis.negNormal : axis.posNormal;
        planes.push({
          outwardNormal,
          point,
          constant: -dot3(outwardNormal, point),
          clipHalfSpaces: otherHalfSpaces,
        });
      }
    }
    return planes;
  }

  // Corner / Octant cutaway: 3 orthogonal faces bounding the removed octant.
  const corner = resolveViewport3DTrimCornerWorld(trim, bounds);
  const [sx, sy, sz] = corner.sign;
  const origin = corner.origin;
  const hsX = halfSpaceFromPointAndNormal(origin, [sx, 0, 0]);
  const hsY = halfSpaceFromPointAndNormal(origin, [0, sy, 0]);
  const hsZ = halfSpaceFromPointAndNormal(origin, [0, 0, sz]);

  const signFlip = trim.invert ? -1 : 1;
  const planes: TrimCutCapPlaneSpec[] = [];
  if (trim.cornerOrigin[0] > 1e-4 && trim.cornerOrigin[0] < 1 - 1e-4) {
    const n: [number, number, number] = [sx * signFlip, 0, 0];
    planes.push({
      outwardNormal: n,
      point: origin,
      constant: -dot3(n, origin),
      clipHalfSpaces: [hsY, hsZ],
    });
  }
  if (trim.cornerOrigin[1] > 1e-4 && trim.cornerOrigin[1] < 1 - 1e-4) {
    const n: [number, number, number] = [0, sy * signFlip, 0];
    planes.push({
      outwardNormal: n,
      point: origin,
      constant: -dot3(n, origin),
      clipHalfSpaces: [hsX, hsZ],
    });
  }
  if (trim.cornerOrigin[2] > 1e-4 && trim.cornerOrigin[2] < 1 - 1e-4) {
    const n: [number, number, number] = [0, 0, sz * signFlip];
    planes.push({
      outwardNormal: n,
      point: origin,
      constant: -dot3(n, origin),
      clipHalfSpaces: [hsX, hsY],
    });
  }
  return planes;
}

/**
 * Clips a convex polygon against a half-space `dot(n, p) + c >= 0`.
 */
function clipPolygonByHalfSpace(
  poly: readonly Vec3[],
  normal: readonly [number, number, number],
  constant: number,
  eps = 1e-12,
): Vec3[] {
  if (poly.length === 0) return [];
  const out: Vec3[] = [];
  const evalDist = (p: Vec3) =>
    normal[0] * p.x + normal[1] * p.y + normal[2] * p.z + constant;

  let prev = poly[poly.length - 1]!;
  let prevD = evalDist(prev);
  let prevIn = prevD >= -eps;

  for (let i = 0; i < poly.length; i += 1) {
    const curr = poly[i]!;
    const currD = evalDist(curr);
    const currIn = currD >= -eps;
    if (currIn) {
      if (!prevIn) {
        const denom = prevD - currD;
        const t = Math.abs(denom) > 1e-30 ? prevD / denom : 0.5;
        out.push({
          x: prev.x + (curr.x - prev.x) * t,
          y: prev.y + (curr.y - prev.y) * t,
          z: prev.z + (curr.z - prev.z) * t,
        });
      }
      out.push(curr);
    } else if (prevIn) {
      const denom = prevD - currD;
      const t = Math.abs(denom) > 1e-30 ? prevD / denom : 0.5;
      out.push({
        x: prev.x + (curr.x - prev.x) * t,
        y: prev.y + (curr.y - prev.y) * t,
        z: prev.z + (curr.z - prev.z) * t,
      });
    }
    prev = curr;
    prevD = currD;
    prevIn = currIn;
  }
  return out;
}

function clipTriangleByHalfSpaces(
  a: Vec3,
  b: Vec3,
  c: Vec3,
  halfSpaces: readonly TrimHalfSpace[],
  eps: number,
): Vec3[] {
  let poly: Vec3[] = [a, b, c];
  for (const hs of halfSpaces) {
    poly = clipPolygonByHalfSpace(poly, hs.normal, hs.constant, eps);
    if (poly.length < 3) return [];
  }
  return poly;
}

function transformPlaneToLocal(
  worldNormal: readonly [number, number, number],
  worldPoint: readonly [number, number, number],
  worldMatrix: Matrix4,
  invWorldMatrix: Matrix4,
): { normal: [number, number, number]; point: [number, number, number]; constant: number } {
  const localPt = new Vector3(worldPoint[0], worldPoint[1], worldPoint[2]).applyMatrix4(
    invWorldMatrix,
  );
  // Covariant normal transform: n_local = normalize(M^T * n_world)
  const e = worldMatrix.elements;
  const nx = e[0]! * worldNormal[0] + e[1]! * worldNormal[1] + e[2]! * worldNormal[2];
  const ny = e[4]! * worldNormal[0] + e[5]! * worldNormal[1] + e[6]! * worldNormal[2];
  const nz = e[8]! * worldNormal[0] + e[9]! * worldNormal[1] + e[10]! * worldNormal[2];
  const len = Math.hypot(nx, ny, nz);
  const normal: [number, number, number] =
    len > 1e-24 ? [nx / len, ny / len, nz / len] : [worldNormal[0], worldNormal[1], worldNormal[2]];
  const point: [number, number, number] = [localPt.x, localPt.y, localPt.z];
  return {
    normal,
    point,
    constant: -dot3(normal, point),
  };
}

function transformHalfSpacesToLocal(
  halfSpaces: readonly TrimHalfSpace[],
  worldMatrix: Matrix4,
  invWorldMatrix: Matrix4,
): TrimHalfSpace[] {
  return halfSpaces.map((hs) => {
    const ptOnPlane: [number, number, number] = [
      -hs.normal[0] * hs.constant,
      -hs.normal[1] * hs.constant,
      -hs.normal[2] * hs.constant,
    ];
    const local = transformPlaneToLocal(hs.normal, ptOnPlane, worldMatrix, invWorldMatrix);
    return { normal: local.normal, constant: local.constant };
  });
}

function appendClippedLocalTriangles(
  targetPositions: number[],
  targetNormals: number[],
  targetIndices: number[],
  localTriangles: readonly [Vec3, Vec3, Vec3][],
  localHalfSpaces: readonly TrimHalfSpace[],
  worldMatrix: Matrix4,
  worldNormal: readonly [number, number, number],
  eps: number,
  pointFilter?: (localPoint: Vec3) => boolean,
): void {
  const tmp = new Vector3();
  for (const [a, b, c] of localTriangles) {
    const poly =
      localHalfSpaces.length > 0
        ? clipTriangleByHalfSpaces(a, b, c, localHalfSpaces, eps)
        : [a, b, c];
    if (poly.length < 3) continue;
    for (let i = 1; i + 1 < poly.length; i += 1) {
      const p0 = poly[0]!;
      const p1 = poly[i]!;
      const p2 = poly[i + 1]!;
      if (pointFilter) {
        const centroid: Vec3 = {
          x: (p0.x + p1.x + p2.x) / 3,
          y: (p0.y + p1.y + p2.y) / 3,
          z: (p0.z + p1.z + p2.z) / 3,
        };
        if (!pointFilter(centroid)) continue;
      }
      const baseIndex = targetPositions.length / 3;
      for (const p of [p0, p1, p2]) {
        tmp.set(p.x, p.y, p.z).applyMatrix4(worldMatrix);
        targetPositions.push(tmp.x, tmp.y, tmp.z);
        targetNormals.push(worldNormal[0], worldNormal[1], worldNormal[2]);
      }
      targetIndices.push(baseIndex, baseIndex + 1, baseIndex + 2);
    }
  }
}

function buildSpherePlaneLocalTriangles(
  radius: number,
  localNormal: readonly [number, number, number],
  localConstant: number,
  rings: number,
  segments: number,
): [Vec3, Vec3, Vec3][] {
  // Distance from origin to plane along localNormal is -localConstant
  const signedHeight = -localConstant;
  if (Math.abs(signedHeight) >= radius * (1 - 1e-6)) return [];
  const diskRadius = Math.sqrt(Math.max(0, radius * radius - signedHeight * signedHeight));
  if (!(diskRadius > 1e-15)) return [];

  const center: Vec3 = {
    x: localNormal[0] * signedHeight,
    y: localNormal[1] * signedHeight,
    z: localNormal[2] * signedHeight,
  };
  const { basisU, basisV } = buildOrthonormalBasisForNormal(localNormal);
  const ringPoint = (r: number, seg: number): Vec3 => {
    const theta = (seg / segments) * Math.PI * 2;
    const cu = Math.cos(theta) * r;
    const cv = Math.sin(theta) * r;
    return {
      x: center.x + basisU[0] * cu + basisV[0] * cv,
      y: center.y + basisU[1] * cu + basisV[1] * cv,
      z: center.z + basisU[2] * cu + basisV[2] * cv,
    };
  };

  const triangles: [Vec3, Vec3, Vec3][] = [];
  const r1 = diskRadius / rings;
  for (let s = 0; s < segments; s += 1) {
    const next = (s + 1) % segments;
    triangles.push([center, ringPoint(r1, s), ringPoint(r1, next)]);
  }
  for (let ring = 1; ring < rings; ring += 1) {
    const rInner = (diskRadius * ring) / rings;
    const rOuter = (diskRadius * (ring + 1)) / rings;
    for (let s = 0; s < segments; s += 1) {
      const next = (s + 1) % segments;
      const p00 = ringPoint(rInner, s);
      const p01 = ringPoint(rInner, next);
      const p10 = ringPoint(rOuter, s);
      const p11 = ringPoint(rOuter, next);
      triangles.push([p00, p10, p11]);
      triangles.push([p00, p11, p01]);
    }
  }
  return triangles;
}

function buildBoxPlaneLocalTriangles(
  halfExtents: readonly [number, number, number],
  localNormal: readonly [number, number, number],
  localConstant: number,
  gridRes: number,
): [Vec3, Vec3, Vec3][] {
  const [hx, hy, hz] = halfExtents;
  const maxExt = Math.max(hx, hy, hz, 1e-12);
  const eps = maxExt * 1e-6;
  const corners: Vec3[] = [
    { x: -hx, y: -hy, z: -hz },
    { x: hx, y: -hy, z: -hz },
    { x: hx, y: hy, z: -hz },
    { x: -hx, y: hy, z: -hz },
    { x: -hx, y: -hy, z: hz },
    { x: hx, y: -hy, z: hz },
    { x: hx, y: hy, z: hz },
    { x: -hx, y: hy, z: hz },
  ];
  const edges: readonly [number, number][] = [
    [0, 1], [1, 2], [2, 3], [3, 0],
    [4, 5], [5, 6], [6, 7], [7, 4],
    [0, 4], [1, 5], [2, 6], [3, 7],
  ];
  const evalD = (p: Vec3) =>
    localNormal[0] * p.x + localNormal[1] * p.y + localNormal[2] * p.z + localConstant;

  const hits: Vec3[] = [];
  for (const [i0, i1] of edges) {
    const a = corners[i0]!;
    const b = corners[i1]!;
    const da = evalD(a);
    const db = evalD(b);
    if (Math.abs(da) <= eps && Math.abs(db) <= eps) {
      hits.push(a, b);
    } else if (Math.abs(da) <= eps) {
      hits.push(a);
    } else if (Math.abs(db) <= eps) {
      hits.push(b);
    } else if ((da > 0 && db < 0) || (da < 0 && db > 0)) {
      const t = da / (da - db);
      hits.push({
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
        z: a.z + (b.z - a.z) * t,
      });
    }
  }
  if (hits.length < 3) return [];

  // Deduplicate close vertices
  const unique: Vec3[] = [];
  for (const h of hits) {
    if (
      !unique.some(
        (u) => Math.hypot(u.x - h.x, u.y - h.y, u.z - h.z) <= eps * 10,
      )
    ) {
      unique.push(h);
    }
  }
  if (unique.length < 3) return [];

  const { basisU, basisV } = buildOrthonormalBasisForNormal(localNormal);
  let minU = Infinity;
  let maxU = -Infinity;
  let minV = Infinity;
  let maxV = -Infinity;
  const originOnPlane: Vec3 = {
    x: -localNormal[0] * localConstant,
    y: -localNormal[1] * localConstant,
    z: -localNormal[2] * localConstant,
  };
  for (const p of unique) {
    const rx = p.x - originOnPlane.x;
    const ry = p.y - originOnPlane.y;
    const rz = p.z - originOnPlane.z;
    const u = rx * basisU[0] + ry * basisU[1] + rz * basisU[2];
    const v = rx * basisV[0] + ry * basisV[1] + rz * basisV[2];
    minU = Math.min(minU, u);
    maxU = Math.max(maxU, u);
    minV = Math.min(minV, v);
    maxV = Math.max(maxV, v);
  }
  if (!(maxU - minU > eps) || !(maxV - minV > eps)) return [];

  const boxHalfSpaces: TrimHalfSpace[] = [
    { normal: [1, 0, 0], constant: hx },
    { normal: [-1, 0, 0], constant: hx },
    { normal: [0, 1, 0], constant: hy },
    { normal: [0, -1, 0], constant: hy },
    { normal: [0, 0, 1], constant: hz },
    { normal: [0, 0, -1], constant: hz },
  ];

  const pt = (u: number, v: number): Vec3 => ({
    x: originOnPlane.x + basisU[0] * u + basisV[0] * v,
    y: originOnPlane.y + basisU[1] * u + basisV[1] * v,
    z: originOnPlane.z + basisU[2] * u + basisV[2] * v,
  });

  const triangles: [Vec3, Vec3, Vec3][] = [];
  const du = (maxU - minU) / gridRes;
  const dv = (maxV - minV) / gridRes;
  for (let iu = 0; iu < gridRes; iu += 1) {
    const u0 = minU + iu * du;
    const u1 = u0 + du;
    for (let iv = 0; iv < gridRes; iv += 1) {
      const v0 = minV + iv * dv;
      const v1 = v0 + dv;
      const p00 = pt(u0, v0);
      const p10 = pt(u1, v0);
      const p11 = pt(u1, v1);
      const p01 = pt(u0, v1);
      for (const tri of [
        [p00, p10, p11],
        [p00, p11, p01],
      ] as const) {
        const poly = clipTriangleByHalfSpaces(tri[0], tri[1], tri[2], boxHalfSpaces, eps);
        for (let k = 1; k + 1 < poly.length; k += 1) {
          triangles.push([poly[0]!, poly[k]!, poly[k + 1]!]);
        }
      }
    }
  }
  return triangles;
}

function buildCylinderPlaneLocalTriangles(
  radius: number,
  height: number,
  rawAxis: readonly [number, number, number],
  localNormal: readonly [number, number, number],
  localConstant: number,
  rings: number,
  segments: number,
): [Vec3, Vec3, Vec3][] {
  const axisLen = Math.hypot(rawAxis[0], rawAxis[1], rawAxis[2]);
  const axis: [number, number, number] =
    axisLen > 1e-24
      ? [rawAxis[0] / axisLen, rawAxis[1] / axisLen, rawAxis[2] / axisLen]
      : [0, 0, 1];
  const halfH = height / 2;
  const maxDim = Math.max(radius, halfH, 1e-12);
  const eps = maxDim * 1e-6;

  // Plane perpendicular to cylinder axis -> exact circular disk
  const align = Math.abs(dot3(axis, localNormal));
  if (align > 0.9995) {
    const signedHeight = -localConstant;
    if (Math.abs(signedHeight) > halfH + eps) return [];
    const center: Vec3 = {
      x: localNormal[0] * signedHeight,
      y: localNormal[1] * signedHeight,
      z: localNormal[2] * signedHeight,
    };
    const { basisU, basisV } = buildOrthonormalBasisForNormal(localNormal);
    const ringPoint = (r: number, seg: number): Vec3 => {
      const theta = (seg / segments) * Math.PI * 2;
      const cu = Math.cos(theta) * r;
      const cv = Math.sin(theta) * r;
      return {
        x: center.x + basisU[0] * cu + basisV[0] * cv,
        y: center.y + basisU[1] * cu + basisV[1] * cv,
        z: center.z + basisU[2] * cu + basisV[2] * cv,
      };
    };
    const triangles: [Vec3, Vec3, Vec3][] = [];
    const r1 = radius / rings;
    for (let s = 0; s < segments; s += 1) {
      const next = (s + 1) % segments;
      triangles.push([center, ringPoint(r1, s), ringPoint(r1, next)]);
    }
    for (let ring = 1; ring < rings; ring += 1) {
      const rIn = (radius * ring) / rings;
      const rOut = (radius * (ring + 1)) / rings;
      for (let s = 0; s < segments; s += 1) {
        const next = (s + 1) % segments;
        const p00 = ringPoint(rIn, s);
        const p01 = ringPoint(rIn, next);
        const p10 = ringPoint(rOut, s);
        const p11 = ringPoint(rOut, next);
        triangles.push([p00, p10, p11]);
        triangles.push([p00, p11, p01]);
      }
    }
    return triangles;
  }

  // General oblique / axial cut of cylinder: approximate cylinder as 32-gon prism
  // so curved elliptic/rectangular cross-sections are clipped with exact watertight edges.
  const { basisU: cylU, basisV: cylV } = buildOrthonormalBasisForNormal(axis);
  const prismHalfSpaces: TrimHalfSpace[] = [
    { normal: axis, constant: halfH },
    { normal: [-axis[0], -axis[1], -axis[2]], constant: halfH },
  ];
  const sides = Math.min(32, Math.max(16, segments));
  for (let s = 0; s < sides; s += 1) {
    const theta = (s / sides) * Math.PI * 2;
    const c = Math.cos(theta);
    const sn = Math.sin(theta);
    const nx = -(cylU[0] * c + cylV[0] * sn);
    const ny = -(cylU[1] * c + cylV[1] * sn);
    const nz = -(cylU[2] * c + cylV[2] * sn);
    prismHalfSpaces.push({ normal: [nx, ny, nz], constant: radius });
  }

  // Start with a subdivided quad spanning the bounding box on the cut plane
  const boundExtent = Math.hypot(radius, halfH) * 1.1;
  const originOnPlane: Vec3 = {
    x: -localNormal[0] * localConstant,
    y: -localNormal[1] * localConstant,
    z: -localNormal[2] * localConstant,
  };
  const { basisU, basisV } = buildOrthonormalBasisForNormal(localNormal);
  const grid = Math.max(8, Math.min(14, rings));
  const step = (boundExtent * 2) / grid;
  const pt = (u: number, v: number): Vec3 => ({
    x: originOnPlane.x + basisU[0] * u + basisV[0] * v,
    y: originOnPlane.y + basisU[1] * u + basisV[1] * v,
    z: originOnPlane.z + basisU[2] * u + basisV[2] * v,
  });

  const triangles: [Vec3, Vec3, Vec3][] = [];
  for (let iu = 0; iu < grid; iu += 1) {
    const u0 = -boundExtent + iu * step;
    const u1 = u0 + step;
    for (let iv = 0; iv < grid; iv += 1) {
      const v0 = -boundExtent + iv * step;
      const v1 = v0 + step;
      const p00 = pt(u0, v0);
      const p10 = pt(u1, v0);
      const p11 = pt(u1, v1);
      const p01 = pt(u0, v1);
      for (const tri of [
        [p00, p10, p11],
        [p00, p11, p01],
      ] as const) {
        const poly = clipTriangleByHalfSpaces(tri[0], tri[1], tri[2], prismHalfSpaces, eps);
        for (let k = 1; k + 1 < poly.length; k += 1) {
          triangles.push([poly[0]!, poly[k]!, poly[k + 1]!]);
        }
      }
    }
  }
  return triangles;
}

/**
 * Builds world-space subdivided interior cross-section cap geometry for a 3D
 * primitive object under the active trim configuration.
 */
export function buildPrimitiveCutCapData(
  object: Viewport3DPrimitiveObject,
  trim: Viewport3DTrimState,
  bounds: Viewport3DBounds | null,
  options: { readonly rings?: number; readonly segments?: number; readonly gridRes?: number } = {},
): PrimitiveCutCapMeshData | null {
  if (!bounds || trim.mode === "off" || !trim.showCap) return null;
  if (object.kind === "imported-surface" || object.kind === "array3d") return null;

  const cutPlanes = resolveActiveTrimCutPlanes(trim, bounds);
  if (cutPlanes.length === 0) return null;

  const rings = options.rings ?? 18;
  const segments = options.segments ?? 56;
  const gridRes = options.gridRes ?? 24;

  const worldMatrix = composePrimitiveObjectWorldMatrix(object);
  const invWorldMatrix = worldMatrix.clone().invert();
  const [sx, sy, sz] = object.localSize ?? object.bounds.size;
  const eps = Math.max(sx, sy, sz, 1e-12) * 1e-6;

  const positions: number[] = [];
  const normals: number[] = [];
  const indices: number[] = [];

  for (const planeSpec of cutPlanes) {
    const localPlane = transformPlaneToLocal(
      planeSpec.outwardNormal,
      planeSpec.point,
      worldMatrix,
      invWorldMatrix,
    );
    const localHalfSpaces = transformHalfSpacesToLocal(
      planeSpec.clipHalfSpaces,
      worldMatrix,
      invWorldMatrix,
    );

    let localTriangles: [Vec3, Vec3, Vec3][] = [];
    let pointFilter: ((localPt: Vec3) => boolean) | undefined;

    if (object.kind === "sphere") {
      const radius = Math.max(sx, sy, sz) / 2;
      localTriangles = buildSpherePlaneLocalTriangles(
        radius,
        localPlane.normal,
        localPlane.constant,
        rings,
        segments,
      );
    } else if (object.kind === "cylinder") {
      const radius = object.cylinderParams?.radius ?? Math.min(sx, sy) / 2;
      const height = object.cylinderParams?.height ?? sz;
      const axis = object.cylinderParams?.axis ?? [0, 0, 1];
      localTriangles = buildCylinderPlaneLocalTriangles(
        radius,
        height,
        axis,
        localPlane.normal,
        localPlane.constant,
        rings,
        segments,
      );
    } else if (
      object.kind === "cylinder-cylinder-difference" &&
      object.csgPreview?.kind === "cylinder-cylinder-difference"
    ) {
      const csg = object.csgPreview;
      localTriangles = buildCylinderPlaneLocalTriangles(
        csg.outerRadius,
        csg.outerHeight,
        csg.cylinderAxis,
        localPlane.normal,
        localPlane.constant,
        rings,
        segments,
      );
      const innerR2 = csg.innerRadius * csg.innerRadius;
      const ox = csg.innerCenter[0] - csg.outerCenter[0];
      const oy = csg.innerCenter[1] - csg.outerCenter[1];
      const oz = csg.innerCenter[2] - csg.outerCenter[2];
      const axLen = Math.hypot(csg.cylinderAxis[0], csg.cylinderAxis[1], csg.cylinderAxis[2]) || 1;
      const ax = [csg.cylinderAxis[0] / axLen, csg.cylinderAxis[1] / axLen, csg.cylinderAxis[2] / axLen] as const;
      const halfInnerH = csg.innerHeight / 2;
      pointFilter = (p) => {
        const dx = p.x - ox;
        const dy = p.y - oy;
        const dz = p.z - oz;
        const proj = dx * ax[0] + dy * ax[1] + dz * ax[2];
        if (Math.abs(proj) > halfInnerH) return true;
        const px = dx - proj * ax[0];
        const py = dy - proj * ax[1];
        const pz = dz - proj * ax[2];
        return px * px + py * py + pz * pz >= innerR2;
      };
    } else if (
      object.kind === "box-cylinder-difference" &&
      object.csgPreview?.kind === "box-cylinder-difference"
    ) {
      const csg = object.csgPreview;
      localTriangles = buildBoxPlaneLocalTriangles(
        [csg.boxSize[0] / 2, csg.boxSize[1] / 2, csg.boxSize[2] / 2],
        localPlane.normal,
        localPlane.constant,
        gridRes,
      );
      const r2 = csg.cylinderRadius * csg.cylinderRadius;
      const [ox, oy, oz] = csg.cylinderCenter;
      const axLen = Math.hypot(csg.cylinderAxis[0], csg.cylinderAxis[1], csg.cylinderAxis[2]) || 1;
      const ax = [csg.cylinderAxis[0] / axLen, csg.cylinderAxis[1] / axLen, csg.cylinderAxis[2] / axLen] as const;
      const halfH = csg.cylinderHeight / 2;
      pointFilter = (p) => {
        const dx = p.x - ox;
        const dy = p.y - oy;
        const dz = p.z - oz;
        const proj = dx * ax[0] + dy * ax[1] + dz * ax[2];
        if (Math.abs(proj) > halfH) return true;
        const px = dx - proj * ax[0];
        const py = dy - proj * ax[1];
        const pz = dz - proj * ax[2];
        return px * px + py * py + pz * pz >= r2;
      };
    } else if (object.kind === "box") {
      localTriangles = buildBoxPlaneLocalTriangles(
        [sx / 2, sy / 2, sz / 2],
        localPlane.normal,
        localPlane.constant,
        gridRes,
      );
    } else {
      // Skip analytical AABB slabs for composite/microstrip/cpw/imported surfaces
      // whose silhouette is non-box; avoids protruding rectangular caps in empty space.
      continue;
    }

    appendClippedLocalTriangles(
      positions,
      normals,
      indices,
      localTriangles,
      localHalfSpaces,
      worldMatrix,
      planeSpec.outwardNormal,
      eps,
      pointFilter,
    );
  }

  if (positions.length === 0) return null;
  return {
    positionsWorld: Float32Array.from(positions),
    normalsWorld: Float32Array.from(normals),
    indices: Uint32Array.from(indices),
  };
}

// =============================================================================
// FEM Volume Element Slicer (Tet4, Prism6, Pyramid5, Hex8)
// =============================================================================

const PRISM6_TETS: readonly (readonly [number, number, number, number])[] = [
  [0, 1, 2, 3],
  [1, 2, 3, 4],
  [2, 3, 4, 5],
];

const PYRAMID5_TETS: readonly (readonly [number, number, number, number])[] = [
  [0, 1, 2, 4],
  [0, 2, 3, 4],
];

const HEX8_TETS: readonly (readonly [number, number, number, number])[] = [
  [0, 1, 3, 4],
  [1, 2, 3, 6],
  [1, 4, 5, 6],
  [3, 4, 6, 7],
  [1, 3, 4, 6],
];

interface SlicedVertex {
  x: number;
  y: number;
  z: number;
  s?: number;
  vx?: number;
  vy?: number;
  vz?: number;
  crx?: number;
  cry?: number;
  crz?: number;
  cix?: number;
  ciy?: number;
  ciz?: number;
}

function lerpSlicedVertex(a: SlicedVertex, b: SlicedVertex, t: number): SlicedVertex {
  const out: SlicedVertex = {
    x: a.x + (b.x - a.x) * t,
    y: a.y + (b.y - a.y) * t,
    z: a.z + (b.z - a.z) * t,
  };
  if (a.s !== undefined && b.s !== undefined) {
    out.s = a.s + (b.s - a.s) * t;
  }
  if (a.vx !== undefined && b.vx !== undefined) {
    out.vx = a.vx + (b.vx - a.vx) * t;
    out.vy = (a.vy ?? 0) + ((b.vy ?? 0) - (a.vy ?? 0)) * t;
    out.vz = (a.vz ?? 0) + ((b.vz ?? 0) - (a.vz ?? 0)) * t;
  }
  if (a.crx !== undefined && b.crx !== undefined) {
    out.crx = a.crx + (b.crx - a.crx) * t;
    out.cry = (a.cry ?? 0) + ((b.cry ?? 0) - (a.cry ?? 0)) * t;
    out.crz = (a.crz ?? 0) + ((b.crz ?? 0) - (a.crz ?? 0)) * t;
    out.cix = (a.cix ?? 0) + ((b.cix ?? 0) - (a.cix ?? 0)) * t;
    out.ciy = (a.ciy ?? 0) + ((b.ciy ?? 0) - (a.ciy ?? 0)) * t;
    out.ciz = (a.ciz ?? 0) + ((b.ciz ?? 0) - (a.ciz ?? 0)) * t;
  }
  return out;
}

function clipSlicedPolyByHalfSpace(
  poly: readonly SlicedVertex[],
  hs: TrimHalfSpace,
  eps: number,
): SlicedVertex[] {
  if (poly.length === 0) return [];
  const out: SlicedVertex[] = [];
  const evalD = (p: SlicedVertex) =>
    hs.normal[0] * p.x + hs.normal[1] * p.y + hs.normal[2] * p.z + hs.constant;

  let prev = poly[poly.length - 1]!;
  let prevD = evalD(prev);
  let prevIn = prevD >= -eps;
  for (let i = 0; i < poly.length; i += 1) {
    const curr = poly[i]!;
    const currD = evalD(curr);
    const currIn = currD >= -eps;
    if (currIn) {
      if (!prevIn) {
        const denom = prevD - currD;
        const t = Math.abs(denom) > 1e-30 ? prevD / denom : 0.5;
        out.push(lerpSlicedVertex(prev, curr, t));
      }
      out.push(curr);
    } else if (prevIn) {
      const denom = prevD - currD;
      const t = Math.abs(denom) > 1e-30 ? prevD / denom : 0.5;
      out.push(lerpSlicedVertex(prev, curr, t));
    }
    prev = curr;
    prevD = currD;
    prevIn = currIn;
  }
  return out;
}

const edgeOffsets = new WeakMap<Float32Array | Float64Array, number>();

// If all corners are on the same side, a curved edge can still reach the cut.
// Cache a conservative plane-independent bound per immutable display/warp buffer.
// This avoids six edge searches and eight slice tests for distant cells.
function maximumEdgeOffset(
  positions: Float32Array | Float64Array, edges: Uint32Array, nodeCount: number,
): number {
  const cached = edgeOffsets.get(positions);
  if (cached !== undefined) return cached;
  let max = 0;
  for (let e = 0; e < edges.length; e += 2) {
    const a = 3 * edges[e], b = 3 * edges[e + 1], point = 3 * (nodeCount + e / 2);
    let offset = 0;
    for (let k = 0; k < 3; k++) {
      offset += Math.abs(positions[point + k] - (positions[a + k] + positions[b + k]) / 2);
    }
    max = Math.max(max, offset);
  }
  edgeOffsets.set(positions, max);
  return max;
}

/**
 * Slices volume FEM elements (`tet4`, `prism6`, `pyramid5`, `hex8`) against
 * the active 3D trim cut planes, linearly interpolating active nodal scalar,
 * vector, or complex fields onto the interior cross-section cap.
 */
export function sliceFemVolumeByTrim({
  allowedNodes,
  bounds,
  complexImagValues,
  complexRealValues,
  elementRange,
  maxTriangles = 48_000,
  positions: inputPositions,
  scalarValues,
  topology,
  trim,
  vectorValues,
}: {
  /** Optional fallback node-membership set when a part has no contiguous element_start/element_count. */
  readonly allowedNodes?: ReadonlySet<number> | null;
  readonly bounds: Viewport3DBounds | null;
  readonly complexImagValues?: Float32Array | null;
  readonly complexRealValues?: Float32Array | null;
  readonly elementRange?: { readonly start: number; readonly count: number } | null;
  readonly maxTriangles?: number;
  readonly positions: Float32Array | Float64Array;
  readonly scalarValues?: Float32Array | null;
  readonly topology: Viewport3DTopologyCells & Pick<DecodedTopology, "quadraticGeometry" | "formatVersion">;
  readonly trim: Viewport3DTrimState;
  readonly vectorValues?: Float32Array | null;
}): FemCutCapSliceResult | null {
  if (!bounds || trim.mode === "off" || !trim.showCap) return null;
  const cutPlanes = resolveActiveTrimCutPlanes(trim, bounds);
  if (cutPlanes.length === 0) return null;

  const cells = topologyCellCsr(topology);
  if (cells.count === 0) return null;

  const startElement = elementRange
    ? Math.max(0, Math.floor(elementRange.start))
    : 0;
  const endElement = elementRange
    ? Math.min(cells.count, startElement + Math.max(0, Math.floor(elementRange.count)))
    : cells.count;
  if (endElement <= startElement) return null;

  const { quadraticGeometry: geometry, nodeCount } = topology;
  if (topology.formatVersion === 3 && !geometry) throw new Error("Missing FMMT v3 Trim geometry");
  let positions = inputPositions;
  if (geometry && positions.length === nodeCount * 3) {
    positions = quadraticDisplayPositions(
      positions instanceof Float32Array ? positions : Float32Array.from(positions), geometry,
    );
  }
  if (geometry && positions.length !== nodeCount * 3 + geometry.pointsM.length) {
    throw new Error("Trim requires the complete FMMT v3 point array");
  }
  const tet = geometry ? new Uint32Array(10) : null;
  const maxOffset = geometry ? maximumEdgeOffset(positions, geometry.edges, nodeCount) : 0;
  const hasScalar = Boolean(scalarValues && scalarValues.length >= topology.nodeCount);
  const hasVector = Boolean(vectorValues && vectorValues.length >= topology.nodeCount * 3);
  const hasComplex = Boolean(
    complexRealValues &&
      complexImagValues &&
      complexRealValues.length >= topology.nodeCount * 3 &&
      complexImagValues.length >= topology.nodeCount * 3,
  );

  const outPositions: number[] = [];
  const outNormals: number[] = [];
  const outScalars: number[] | null = hasScalar ? [] : null;
  const outVectors: number[] | null = hasVector ? [] : null;
  const outComplexReal: number[] | null = hasComplex ? [] : null;
  const outComplexImag: number[] | null = hasComplex ? [] : null;
  let triangleCount = 0;
  const planeTriangleCap = Math.max(1, Math.floor(maxTriangles / cutPlanes.length));

  const eps = Math.max(bounds.radius * 1e-7, 1e-15);

  const makeNodeVertex = (nodeIdx: number): SlicedVertex => {
    const p3 = nodeIdx * 3;
    if (geometry && nodeIdx >= nodeCount) {
      const pair = 2 * (nodeIdx - nodeCount);
      const edge = lerpSlicedVertex(
        makeNodeVertex(geometry.edges[pair]), makeNodeVertex(geometry.edges[pair + 1]), 0.5,
      );
      edge.x = positions[p3];
      edge.y = positions[p3 + 1];
      edge.z = positions[p3 + 2];
      return edge;
    }
    const v: SlicedVertex = {
      x: positions[p3] ?? 0,
      y: positions[p3 + 1] ?? 0,
      z: positions[p3 + 2] ?? 0,
    };
    if (hasScalar && scalarValues) {
      v.s = scalarValues[nodeIdx] ?? 0;
    }
    if (hasVector && vectorValues) {
      v.vx = vectorValues[p3] ?? 0;
      v.vy = vectorValues[p3 + 1] ?? 0;
      v.vz = vectorValues[p3 + 2] ?? 0;
    }
    if (hasComplex && complexRealValues && complexImagValues) {
      v.crx = complexRealValues[p3] ?? 0;
      v.cry = complexRealValues[p3 + 1] ?? 0;
      v.crz = complexRealValues[p3 + 2] ?? 0;
      v.cix = complexImagValues[p3] ?? 0;
      v.ciy = complexImagValues[p3 + 1] ?? 0;
      v.ciz = complexImagValues[p3 + 2] ?? 0;
    }
    return v;
  };

  let planeTriangles = 0;

  const emitTriangle = (
    a: SlicedVertex,
    b: SlicedVertex,
    c: SlicedVertex,
    normal: readonly [number, number, number],
  ) => {
    if (planeTriangles >= planeTriangleCap || triangleCount >= maxTriangles) return;
    // Ensure consistent winding matching `normal`
    const e1x = b.x - a.x;
    const e1y = b.y - a.y;
    const e1z = b.z - a.z;
    const e2x = c.x - a.x;
    const e2y = c.y - a.y;
    const e2z = c.z - a.z;
    const cx = e1y * e2z - e1z * e2y;
    const cy = e1z * e2x - e1x * e2z;
    const cz = e1x * e2y - e1y * e2x;
    const dotN = cx * normal[0] + cy * normal[1] + cz * normal[2];
    if (geometry && dotN === 0) return;
    const verts = dotN >= 0 ? [a, b, c] : [a, c, b];
    for (const v of verts) {
      outPositions.push(v.x, v.y, v.z);
      outNormals.push(normal[0], normal[1], normal[2]);
      if (outScalars) outScalars.push(v.s ?? 0);
      if (outVectors) outVectors.push(v.vx ?? 0, v.vy ?? 0, v.vz ?? 0);
      if (outComplexReal && outComplexImag) {
        outComplexReal.push(v.crx ?? 0, v.cry ?? 0, v.crz ?? 0);
        outComplexImag.push(v.cix ?? 0, v.ciy ?? 0, v.ciz ?? 0);
      }
    }
    planeTriangles += 1;
    triangleCount += 1;
  };

  const sliceTetAgainstPlane = (
    n0: number,
    n1: number,
    n2: number,
    n3: number,
    plane: TrimCutCapPlaneSpec,
    parentStart?: number,
  ): void => {
    if (planeTriangles >= planeTriangleCap || triangleCount >= maxTriangles) return;
    const [nx, ny, nz] = plane.outwardNormal;
    const c = plane.constant;
    const d0 = nx * (positions[n0 * 3] ?? 0) + ny * (positions[n0 * 3 + 1] ?? 0) + nz * (positions[n0 * 3 + 2] ?? 0) + c;
    const d1 = nx * (positions[n1 * 3] ?? 0) + ny * (positions[n1 * 3 + 1] ?? 0) + nz * (positions[n1 * 3 + 2] ?? 0) + c;
    const d2 = nx * (positions[n2 * 3] ?? 0) + ny * (positions[n2 * 3 + 1] ?? 0) + nz * (positions[n2 * 3 + 2] ?? 0) + c;
    const d3 = nx * (positions[n3 * 3] ?? 0) + ny * (positions[n3 * 3 + 1] ?? 0) + nz * (positions[n3 * 3 + 2] ?? 0) + c;

    if (parentStart !== undefined && geometry && tet) {
      if (Math.min(d0, d1, d2, d3) > maxOffset + eps ||
          Math.max(d0, d1, d2, d3) < -maxOffset - eps) return;
      writeQuadraticTet(cells.nodes, parentStart, nodeCount, geometry.edges, tet);
      const children = QUADRATIC_TET_CHILDREN;
      for (let i = 0; i < children.length; i += 4) {
        sliceTetAgainstPlane(
          tet[children[i]], tet[children[i + 1]], tet[children[i + 2]], tet[children[i + 3]], plane,
        );
      }
      return;
    }

    // Zero-allocation fast reject for ~98% of tetrahedra not straddling the plane.
    if (
      (d0 > 0 && d1 > 0 && d2 > 0 && d3 > 0) ||
      (d0 < 0 && d1 < 0 && d2 < 0 && d3 < 0)
    ) {
      return;
    }

    const nodes = [n0, n1, n2, n3];
    const dists = [d0, d1, d2, d3];
    const posIdx: number[] = [];
    const negIdx: number[] = [];
    for (let i = 0; i < 4; i += 1) {
      if ((dists[i] ?? 0) >= 0) posIdx.push(i);
      else negIdx.push(i);
    }
    if (posIdx.length === 0 || negIdx.length === 0) return;

    const verts = nodes.map(makeNodeVertex);
    const edgePoint = (ia: number, ib: number): SlicedVertex => {
      const da = dists[ia] ?? 0;
      const db = dists[ib] ?? 0;
      const denom = da - db;
      const t = Math.abs(denom) > 1e-30 ? da / denom : 0.5;
      return lerpSlicedVertex(verts[ia]!, verts[ib]!, t);
    };

    let poly: SlicedVertex[];
    if (posIdx.length === 1) {
      const p = posIdx[0]!;
      poly = [
        edgePoint(p, negIdx[0]!),
        edgePoint(p, negIdx[1]!),
        edgePoint(p, negIdx[2]!),
      ];
    } else if (negIdx.length === 1) {
      const n = negIdx[0]!;
      poly = [
        edgePoint(n, posIdx[0]!),
        edgePoint(n, posIdx[1]!),
        edgePoint(n, posIdx[2]!),
      ];
    } else {
      // 2-vs-2 split produces a convex quad ordered around the perimeter
      const p0 = posIdx[0]!;
      const p1 = posIdx[1]!;
      const q0 = negIdx[0]!;
      const q1 = negIdx[1]!;
      poly = [
        edgePoint(p0, q0),
        edgePoint(p0, q1),
        edgePoint(p1, q1),
        edgePoint(p1, q0),
      ];
    }

    for (const hs of plane.clipHalfSpaces) {
      poly = clipSlicedPolyByHalfSpace(poly, hs, eps);
      if (poly.length < 3) return;
    }

    for (let k = 1; k + 1 < poly.length; k += 1) {
      emitTriangle(poly[0]!, poly[k]!, poly[k + 1]!, plane.outwardNormal);
    }
  };

  for (const plane of cutPlanes) {
    if (triangleCount >= maxTriangles) break;
    planeTriangles = 0;
    for (let element = startElement; element < endElement; element += 1) {
      if (planeTriangles >= planeTriangleCap || triangleCount >= maxTriangles) break;
      const start = cellStart(cells, element);
      const end = cellEnd(cells, element);
      const type = cellType(cells, element);
      if (allowedNodes) {
        let allAllowed = true;
        for (let idx = start; idx < end; idx += 1) {
          if (!allowedNodes.has(cells.nodes[idx] ?? -1)) {
            allAllowed = false;
            break;
          }
        }
        if (!allAllowed) continue;
      }
      if (geometry && (type !== 1 || end - start !== 4)) {
        throw new Error("Quadratic Trim only supports Tet10 geometry");
      }
      if (type === 1 && end - start >= 4) {
        sliceTetAgainstPlane(
          cells.nodes[start] ?? 0,
          cells.nodes[start + 1] ?? 0,
          cells.nodes[start + 2] ?? 0,
          cells.nodes[start + 3] ?? 0,
          plane,
          geometry ? start : undefined,
        );
      } else if (type === 2 && end - start >= 6) {
        for (const [a, b, c, d] of PRISM6_TETS) {
          sliceTetAgainstPlane(
            cells.nodes[start + a] ?? 0,
            cells.nodes[start + b] ?? 0,
            cells.nodes[start + c] ?? 0,
            cells.nodes[start + d] ?? 0,
            plane,
          );
        }
      } else if (type === 3 && end - start >= 5) {
        for (const [a, b, c, d] of PYRAMID5_TETS) {
          sliceTetAgainstPlane(
            cells.nodes[start + a] ?? 0,
            cells.nodes[start + b] ?? 0,
            cells.nodes[start + c] ?? 0,
            cells.nodes[start + d] ?? 0,
            plane,
          );
        }
      } else if (type === 4 && end - start >= 8) {
        for (const [a, b, c, d] of HEX8_TETS) {
          sliceTetAgainstPlane(
            cells.nodes[start + a] ?? 0,
            cells.nodes[start + b] ?? 0,
            cells.nodes[start + c] ?? 0,
            cells.nodes[start + d] ?? 0,
            plane,
          );
        }
      }
    }
  }

  if (triangleCount === 0) return null;
  return {
    positions: Float32Array.from(outPositions),
    normals: Float32Array.from(outNormals),
    ...(outScalars ? { scalarValues: Float32Array.from(outScalars) } : {}),
    ...(outVectors ? { vectorValues: Float32Array.from(outVectors) } : {}),
    ...(outComplexReal ? { complexRealValues: Float32Array.from(outComplexReal) } : {}),
    ...(outComplexImag ? { complexImagValues: Float32Array.from(outComplexImag) } : {}),
    triangleCount,
  };
}

// =============================================================================
// FDM Structured Volume Slicer (Single-Grid, Sub-Regions, Native Multilayer, 2D)
// =============================================================================

function resolveFdmDisplacementOffset(
  cellOrdinal: number,
  displacementField: MechanicalDisplacementCarrier | DecodedFieldVector | null | undefined,
  cellToLocal: Map<number, number> | null,
  warpScale: number,
): [number, number, number] {
  if (!displacementField || !(warpScale > 0) || displacementField.nComp !== 3) {
    return [0, 0, 0];
  }
  const localIdx = cellToLocal ? cellToLocal.get(cellOrdinal) : cellOrdinal;
  if (localIdx === undefined || localIdx < 0 || localIdx >= displacementField.pointCount) {
    return [0, 0, 0];
  }
  const off = localIdx * 3;
  const ux = displacementField.values[off] ?? 0;
  const uy = displacementField.values[off + 1] ?? 0;
  const uz = displacementField.values[off + 2] ?? 0;
  if (!Number.isFinite(ux) || !Number.isFinite(uy) || !Number.isFinite(uz)) {
    return [0, 0, 0];
  }
  return [warpScale * ux, warpScale * uy, warpScale * uz];
}

/**
 * Slices a structured 3D or 2D (`nz === 1`) FDM domain against the active 3D
 * trim cut planes (`plane`, `box`, `corner` / octant, tilted oblique planes),
 * emitting filled, outward-wound cross-section quads tagged with the exact
 * global FDM cell ordinal per vertex for live field or authored texture coloring.
 *
 * Uses O(N_slice) direct grid slicing for axis-aligned planes and O(gridRes^2)
 * voxel-lookup slicing for arbitrary tilted planes so interactive dragging stays
 * sub-millisecond even on dense 3D FDM grids.
 */
export function sliceFdmVolumeByTrim({
  bounds,
  displacementField = null,
  isCellActive,
  maxQuadsPerPlane = 16_384,
  origin,
  shape,
  spacing,
  trim,
  warpScale = 0,
}: {
  readonly bounds: Viewport3DBounds | null;
  readonly displacementField?: MechanicalDisplacementCarrier | DecodedFieldVector | null;
  readonly isCellActive?: (cellOrdinal: number) => boolean;
  readonly maxQuadsPerPlane?: number;
  readonly origin: readonly [number, number, number];
  readonly shape: readonly [number, number, number];
  readonly spacing: readonly [number, number, number];
  readonly trim: Viewport3DTrimState;
  readonly warpScale?: number;
}): FdmCutCapSliceResult | null {
  if (!bounds || trim.mode === "off" || !trim.showCap) return null;
  const [nx, ny, nz] = shape;
  const [dx, dy, dz] = spacing;
  const [ox, oy, oz] = origin;
  if (
    nx <= 0 ||
    ny <= 0 ||
    nz <= 0 ||
    !(dx > 0) ||
    !(dy > 0) ||
    !(dz > 0)
  ) {
    return null;
  }

  const cutPlanes = resolveActiveTrimCutPlanes(trim, bounds);
  if (cutPlanes.length === 0) return null;

  const domainMin: [number, number, number] = [ox, oy, oz];
  const domainMax: [number, number, number] = [
    ox + nx * dx,
    oy + ny * dy,
    oz + nz * dz,
  ];
  const maxDim = Math.max(nx * dx, ny * dy, nz * dz, 1e-12);
  const eps = maxDim * 1e-6;
  const planeStride = nx * ny;

  let warpCellToLocal: Map<number, number> | null = null;
  if (
    displacementField &&
    warpScale > 0 &&
    displacementField.nComp === 3 &&
    displacementField.nodeIndices &&
    displacementField.nodeIndices.length === displacementField.pointCount
  ) {
    warpCellToLocal = new Map<number, number>();
    for (let local = 0; local < displacementField.pointCount; local += 1) {
      const globalCell = displacementField.nodeIndices[local];
      if (globalCell !== undefined) warpCellToLocal.set(globalCell, local);
    }
  }

  const outPositions: number[] = [];
  const outNormals: number[] = [];
  const outCellOrdinals: number[] = [];
  let triangleCount = 0;

  const emitClippedQuad = (
    p0: Vec3,
    p1: Vec3,
    p2: Vec3,
    p3: Vec3,
    normal: readonly [number, number, number],
    clipHalfSpaces: readonly TrimHalfSpace[],
    cellOrdinal: number,
  ) => {
    let poly: Vec3[] = [p0, p1, p2, p3];
    for (const hs of clipHalfSpaces) {
      poly = clipPolygonByHalfSpace(poly, hs.normal, hs.constant, eps);
      if (poly.length < 3) return;
    }
    const [wx, wy, wz] =
      warpScale > 0 && displacementField
        ? resolveFdmDisplacementOffset(
            cellOrdinal,
            displacementField,
            warpCellToLocal,
            warpScale,
          )
        : [0, 0, 0];
    for (let k = 1; k + 1 < poly.length; k += 1) {
      const a = poly[0]!;
      const b = poly[k]!;
      const c = poly[k + 1]!;
      const e1x = b.x - a.x;
      const e1y = b.y - a.y;
      const e1z = b.z - a.z;
      const e2x = c.x - a.x;
      const e2y = c.y - a.y;
      const e2z = c.z - a.z;
      const cx = e1y * e2z - e1z * e2y;
      const cy = e1z * e2x - e1x * e2z;
      const cz = e1x * e2y - e1y * e2x;
      const dotN = cx * normal[0] + cy * normal[1] + cz * normal[2];
      const verts = dotN >= 0 ? [a, b, c] : [a, c, b];
      for (const v of verts) {
        outPositions.push(v.x + wx, v.y + wy, v.z + wz);
        outNormals.push(normal[0], normal[1], normal[2]);
        outCellOrdinals.push(cellOrdinal);
      }
      triangleCount += 1;
    }
  };

  const domainHalfSpaces: TrimHalfSpace[] = [
    { normal: [1, 0, 0], constant: -domainMin[0] },
    { normal: [-1, 0, 0], constant: domainMax[0] },
    { normal: [0, 1, 0], constant: -domainMin[1] },
    { normal: [0, -1, 0], constant: domainMax[1] },
    { normal: [0, 0, 1], constant: -domainMin[2] },
    { normal: [0, 0, -1], constant: domainMax[2] },
  ];

  for (const plane of cutPlanes) {
    const [pnx, pny, pnz] = plane.outwardNormal;
    const axisIndex: 0 | 1 | 2 | -1 =
      Math.abs(pnx) > 0.9995
        ? 0
        : Math.abs(pny) > 0.9995
          ? 1
          : Math.abs(pnz) > 0.9995
            ? 2
            : -1;

    if (axisIndex !== -1) {
      const axisCoord = plane.point[axisIndex]!;
      const axisMin = domainMin[axisIndex]!;
      const axisMax = domainMax[axisIndex]!;
      const axisSpacing = spacing[axisIndex]!;
      const axisCount = shape[axisIndex]!;
      if (
        axisCoord < axisMin - axisSpacing * 1e-4 ||
        axisCoord > axisMax + axisSpacing * 1e-4
      ) {
        continue;
      }
      // Pick the cell immediately on the kept side of the plane (-outwardNormal)
      // when the cut falls right on a voxel boundary so two touching FDM layers
      // each sample their own boundary cell cleanly.
      const normalSign = plane.outwardNormal[axisIndex]!;
      const shifted = axisCoord - normalSign * axisSpacing * 1e-4;
      const iCut = Math.max(
        0,
        Math.min(axisCount - 1, Math.floor((shifted - axisMin) / axisSpacing)),
      );

      const uAxis: 0 | 1 | 2 = axisIndex === 0 ? 1 : 0;
      const vAxis: 0 | 1 | 2 = axisIndex === 2 ? 1 : 2;
      const nu = shape[uAxis]!;
      const nv = shape[vAxis]!;
      const du = spacing[uAxis]!;
      const dv = spacing[vAxis]!;
      const ou = domainMin[uAxis]!;
      const ov = domainMin[vAxis]!;

      const totalSliceCells = nu * nv;
      const stride =
        totalSliceCells > maxQuadsPerPlane
          ? Math.max(1, Math.ceil(Math.sqrt(totalSliceCells / maxQuadsPerPlane)))
          : 1;

      const makeVec = (u: number, v: number): Vec3 => {
        const coords: [number, number, number] = [0, 0, 0];
        coords[axisIndex] = axisCoord;
        coords[uAxis] = u;
        coords[vAxis] = v;
        return { x: coords[0], y: coords[1], z: coords[2] };
      };

      const idxTuple: [number, number, number] = [0, 0, 0];
      idxTuple[axisIndex] = iCut;

      for (let iv = 0; iv < nv; iv += stride) {
        const ivEnd = Math.min(nv, iv + stride);
        const ivSample = Math.min(nv - 1, iv + Math.floor((ivEnd - iv) / 2));
        idxTuple[vAxis] = ivSample;
        const v0 = ov + iv * dv;
        const v1 = ov + ivEnd * dv;

        for (let iu = 0; iu < nu; iu += stride) {
          const iuEnd = Math.min(nu, iu + stride);
          const iuSample = Math.min(nu - 1, iu + Math.floor((iuEnd - iu) / 2));
          idxTuple[uAxis] = iuSample;
          const cellOrdinal =
            idxTuple[0] + idxTuple[1] * nx + idxTuple[2] * planeStride;
          if (isCellActive && !isCellActive(cellOrdinal)) continue;

          const u0 = ou + iu * du;
          const u1 = ou + iuEnd * du;
          emitClippedQuad(
            makeVec(u0, v0),
            makeVec(u1, v0),
            makeVec(u1, v1),
            makeVec(u0, v1),
            plane.outwardNormal,
            plane.clipHalfSpaces,
            cellOrdinal,
          );
        }
      }
      continue;
    }

    // Oblique / tilted plane: intersect domain box corners to find exact tight
    // UV footprint on the cut plane, then sample cells via O(1) voxel lookup.
    const boxCorners: Vec3[] = [
      { x: domainMin[0], y: domainMin[1], z: domainMin[2] },
      { x: domainMax[0], y: domainMin[1], z: domainMin[2] },
      { x: domainMax[0], y: domainMax[1], z: domainMin[2] },
      { x: domainMin[0], y: domainMax[1], z: domainMin[2] },
      { x: domainMin[0], y: domainMin[1], z: domainMax[2] },
      { x: domainMax[0], y: domainMin[1], z: domainMax[2] },
      { x: domainMax[0], y: domainMax[1], z: domainMax[2] },
      { x: domainMin[0], y: domainMax[1], z: domainMax[2] },
    ];
    const boxEdges: readonly [number, number][] = [
      [0, 1], [1, 2], [2, 3], [3, 0],
      [4, 5], [5, 6], [6, 7], [7, 4],
      [0, 4], [1, 5], [2, 6], [3, 7],
    ];
    const evalD = (p: Vec3) =>
      pnx * p.x + pny * p.y + pnz * p.z + plane.constant;
    const hits: Vec3[] = [];
    for (const [i0, i1] of boxEdges) {
      const a = boxCorners[i0]!;
      const b = boxCorners[i1]!;
      const da = evalD(a);
      const db = evalD(b);
      if (Math.abs(da) <= eps) hits.push(a);
      if (Math.abs(db) <= eps) hits.push(b);
      if ((da > 0 && db < 0) || (da < 0 && db > 0)) {
        const t = da / (da - db);
        hits.push({
          x: a.x + (b.x - a.x) * t,
          y: a.y + (b.y - a.y) * t,
          z: a.z + (b.z - a.z) * t,
        });
      }
    }
    if (hits.length < 3) continue;

    const { basisU, basisV } = buildOrthonormalBasisForNormal(plane.outwardNormal);
    const originOnPlane: Vec3 = {
      x: -pnx * plane.constant,
      y: -pny * plane.constant,
      z: -pnz * plane.constant,
    };
    let minU = Infinity;
    let maxU = -Infinity;
    let minV = Infinity;
    let maxV = -Infinity;
    for (const h of hits) {
      const rx = h.x - originOnPlane.x;
      const ry = h.y - originOnPlane.y;
      const rz = h.z - originOnPlane.z;
      const u = rx * basisU[0] + ry * basisU[1] + rz * basisU[2];
      const v = rx * basisV[0] + ry * basisV[1] + rz * basisV[2];
      if (u < minU) minU = u;
      if (u > maxU) maxU = u;
      if (v < minV) minV = v;
      if (v > maxV) maxV = v;
    }
    const spanU = maxU - minU;
    const spanV = maxV - minV;
    if (!(spanU > eps) || !(spanV > eps)) continue;

    const minSpacingU = Math.max(
      Math.abs(basisU[0]) * dx + Math.abs(basisU[1]) * dy + Math.abs(basisU[2]) * dz,
      1e-18,
    );
    const minSpacingV = Math.max(
      Math.abs(basisV[0]) * dx + Math.abs(basisV[1]) * dy + Math.abs(basisV[2]) * dz,
      1e-18,
    );
    const maxSide = Math.max(16, Math.min(128, Math.floor(Math.sqrt(maxQuadsPerPlane))));
    const gridU = Math.max(1, Math.min(maxSide, Math.ceil(spanU / minSpacingU)));
    const gridV = Math.max(1, Math.min(maxSide, Math.ceil(spanV / minSpacingV)));
    const stepU = spanU / gridU;
    const stepV = spanV / gridV;
    const allHalfSpaces = [...domainHalfSpaces, ...plane.clipHalfSpaces];

    const ptOnPlane = (u: number, v: number): Vec3 => ({
      x: originOnPlane.x + basisU[0] * u + basisV[0] * v,
      y: originOnPlane.y + basisU[1] * u + basisV[1] * v,
      z: originOnPlane.z + basisU[2] * u + basisV[2] * v,
    });

    for (let iv = 0; iv < gridV; iv += 1) {
      const v0 = minV + iv * stepV;
      const v1 = v0 + stepV;
      const vm = 0.5 * (v0 + v1);
      for (let iu = 0; iu < gridU; iu += 1) {
        const u0 = minU + iu * stepU;
        const u1 = u0 + stepU;
        const um = 0.5 * (u0 + u1);
        const mid = ptOnPlane(um, vm);
        const ix = Math.floor((mid.x - ox) / dx);
        const iy = Math.floor((mid.y - oy) / dy);
        const iz = Math.floor((mid.z - oz) / dz);
        if (ix < 0 || ix >= nx || iy < 0 || iy >= ny || iz < 0 || iz >= nz) {
          continue;
        }
        const cellOrdinal = ix + iy * nx + iz * planeStride;
        if (isCellActive && !isCellActive(cellOrdinal)) continue;
        emitClippedQuad(
          ptOnPlane(u0, v0),
          ptOnPlane(u1, v0),
          ptOnPlane(u1, v1),
          ptOnPlane(u0, v1),
          plane.outwardNormal,
          allHalfSpaces,
          cellOrdinal,
        );
      }
    }
  }

  if (triangleCount === 0) return null;
  return {
    positions: Float32Array.from(outPositions),
    normals: Float32Array.from(outNormals),
    cellOrdinals: Uint32Array.from(outCellOrdinals),
    triangleCount,
  };
}

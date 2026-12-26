import type { QuadraticGeometry } from "./types";

/** Binary search in the canonical lexicographic edge table, independent of orientation. */
export function geometryEdgeIndex(edges: Uint32Array, a: number, b: number): number {
  const x = Math.min(a, b);
  const y = Math.max(a, b);
  let left = 0;
  let right = edges.length / 2;
  while (left < right) {
    const mid = Math.floor((left + right) / 2);
    const u = edges[2 * mid];
    const v = edges[2 * mid + 1];
    if (u === x && v === y) return mid;
    if (u < x || (u === x && v < y)) left = mid + 1;
    else right = mid;
  }
  throw new Error(`FMMT v3 missing geometry edge (${x}, ${y})`);
}

/** Validate the two sections in both full-body and bounded Range decoders. */
export function validateQuadraticGeometry(
  geometry: QuadraticGeometry,
  nodeCount: number,
  edgeCount: number,
  sections: {
    cellNodes: Uint32Array;
    cellTypes: Uint32Array;
    facetNodes: Uint32Array;
    facetRoles: Uint32Array;
    facetTypes: Uint32Array;
  },
): void {
  const { edges, pointsM } = geometry;
  if (edgeCount < 1 || edges.length !== 2 * edgeCount || pointsM.length !== 3 * edgeCount) {
    throw new Error("FMMT v3 requires one point per geometry edge");
  }
  if (sections.cellTypes.length === 0 || sections.cellTypes.some(code => code !== 1) ||
      sections.facetTypes.some(code => code !== 1) || sections.facetRoles.includes(3)) {
    throw new Error("FMMT v3 supports only non-periodic Tet4/Tri3 geometry");
  }
  for (let i = 0; i < edges.length; i += 2) {
    const a = edges[i];
    const b = edges[i + 1];
    if (a >= b || b >= nodeCount || (i > 0 &&
        (a < edges[i - 2] || (a === edges[i - 2] && b <= edges[i - 1])))) {
      throw new Error(`FMMT v3 invalid or unsorted geometry edge at row ${i / 2}`);
    }
  }
  if (pointsM.some(value => !Number.isFinite(value))) {
    throw new Error("FMMT v3 non-finite geometry point");
  }

  // A single byte per edge bounds auxiliary storage. Avoid string keys/sets
  // for millions of edges and check internal edges as well as exposed ones.
  const used = new Uint8Array(edgeCount);
  for (const [nodes, stride] of [[sections.cellNodes, 4], [sections.facetNodes, 3]] as const) {
    for (let i = 0; i < nodes.length; i += stride) {
      for (let a = i; a < i + stride - 1; a++) {
        for (let b = a + 1; b < i + stride; b++) {
          const index = geometryEdgeIndex(edges, nodes[a], nodes[b]);
          if (stride === 4) used[index] = 1;
        }
      }
    }
  }
  if (used.includes(0)) throw new Error("FMMT v3 geometry edge outside the Tet4 mesh");
}

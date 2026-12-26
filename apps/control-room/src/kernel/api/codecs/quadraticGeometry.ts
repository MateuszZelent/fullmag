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

  // Match QuadraticGeometryIR::validate_for_topology. Three existing
  // edges may form a triangle that is not a face of any cell. Canonicalize
  // by the edge joining min and max vertex IDs, then the remaining ID.
  // Scratch storage is one byte per edge and nine bytes per marked facet.
  const { cellNodes, facetNodes } = sections;
  const used = new Uint8Array(edgeCount);
  const keys = new Float64Array(facetNodes.length / 3);
  const matched = new Uint8Array(keys.length);
  if (!Number.isSafeInteger(edgeCount * nodeCount)) {
    throw new Error("FMMT v3 facet identity exceeds the exact integer range");
  }
  for (let f = 0; f < keys.length; f++) {
    const a = facetNodes[3 * f], b = facetNodes[3 * f + 1], c = facetNodes[3 * f + 2];
    const lo = Math.min(a, b, c), hi = Math.max(a, b, c);
    const mid = a + b + c - lo - hi;
    if (lo === mid || mid === hi) throw new Error("FMMT v3 invalid Tri3 facet");
    const edge = geometryEdgeIndex(edges, lo, hi);
    keys[f] = edge * nodeCount + mid;
    used[edge] = 2; // Only search marked edges during the volume pass.
  }
  keys.sort();
  for (let f = 1; f < keys.length; f++) {
    if (keys[f - 1] === keys[f]) throw new Error("FMMT v3 repeated Tri3 facet");
  }
  for (let i = 0; i < cellNodes.length; i += 4) {
    for (let a = i; a < i + 3; a++) {
      for (let b = a + 1; b < i + 4; b++) {
        const edge = geometryEdgeIndex(edges, cellNodes[a], cellNodes[b]);
        if (used[edge] !== 2) {
          used[edge] = 1;
          continue;
        }
        for (let k = i; k < i + 4; k++) {
          const mid = cellNodes[k];
          if (mid <= edges[2 * edge] || mid >= edges[2 * edge + 1]) continue;
          const key = edge * nodeCount + mid;
          let left = 0, right = keys.length;
          while (left < right) {
            const row = Math.floor((left + right) / 2);
            if (keys[row] < key) left = row + 1;
            else right = row;
          }
          if (keys[left] === key) matched[left] = 1;
        }
      }
    }
  }
  if (used.includes(0)) throw new Error("FMMT v3 geometry edge outside the Tet4 mesh");
  if (matched.includes(0)) throw new Error("FMMT v3 marked Tri3 facet is not a Tet4 face");
}

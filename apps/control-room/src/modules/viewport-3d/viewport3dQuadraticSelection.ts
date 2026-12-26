import type { DecodedTopology } from "@/kernel/api/codecs";
import type { Export3DVtkVolumeCells } from "@/shared/export-3d";

import {
  quadraticSliceTetrahedra,
  quadraticSurfaceIndices,
  writeQuadraticTet,
} from "./viewport3dTopologyIndexModel";

export interface QuadraticGeometryExport {
  readonly geometryEdgeVertices: Uint32Array;
  readonly volumeCells?: Export3DVtkVolumeCells;
}

/** One compact numbering for Analyze, playback and export. All original
 * vertices precede the geometry points. Only a volume export asks for VTK
 * connectivity and only a section asks for the 8x display subdivision. */
export function prepareQuadraticSelection(
  topology: DecodedTopology,
  indices: Uint32Array,
  faces: Uint32Array,
  markers: Uint32Array | undefined,
  compact: boolean,
) {
  const { nodeCount, quadraticGeometry: geometry } = topology;
  const cellCount = indices.length / 4;
  if (!geometry || !Number.isInteger(cellCount) || (markers?.length && markers.length !== cellCount)) {
    throw new Error("Missing geometry or mismatched Tet10 cell data");
  }
  const { edges, pointsM } = geometry;
  const surfaceIndices = quadraticSurfaceIndices(faces, nodeCount, edges);
  // One-based maps reserve zero for unused entries. Keep a single Tet10
  // scratch buffer while filtering a part, regardless of the domain size.
  const vertices = new Uint32Array(nodeCount);
  const edgeMap = compact ? new Uint32Array(edges.length / 2) : null;
  let corners = 0, edgeCount = 0;
  if (edgeMap) {
    const tet = new Uint32Array(10);
    for (let c = 0; c < cellCount; c++) {
      writeQuadraticTet(indices, c * 4, nodeCount, edges, tet);
      for (let k = 0; k < 4; k++) vertices[tet[k]] = 1;
      for (let k = 4; k < 10; k++) edgeMap[tet[k] - nodeCount] = 1;
    }
    if (!cellCount) {
      for (const point of surfaceIndices) {
        if (point < nodeCount) vertices[point] = 1;
        else edgeMap[point - nodeCount] = 1;
      }
    }
    for (let v = 0; v < nodeCount; v++) if (vertices[v]) vertices[v] = ++corners;
    for (let e = 0; e < edgeMap.length; e++) if (edgeMap[e]) edgeMap[e] = ++edgeCount;
    for (let i = 0; i < surfaceIndices.length; i++) {
      const g = surfaceIndices[i];
      const mapped = g < nodeCount ? vertices[g] : edgeMap[g - nodeCount];
      if (!mapped) throw new Error("FMMT v3 surface lies outside the active volume");
      surfaceIndices[i] = (g < nodeCount ? 0 : corners) + mapped - 1;
    }
  } else {
    for (let i = 0; i < nodeCount; i++) vertices[i] = ++corners;
    edgeCount = edges.length / 2;
  }

  const positionsM = new Float64Array(3 * (corners + edgeCount));
  const nodeIndices = corners === nodeCount ? undefined : new Uint32Array(corners);
  const geometryEdgeVertices = edgeMap ? new Uint32Array(2 * edgeCount) : edges;
  if (nodeIndices) {
    for (let v = 0; v < nodeCount; v++) {
      if (!vertices[v]) continue;
      const local = vertices[v] - 1;
      nodeIndices[local] = v;
      for (let k = 0; k < 3; k++) positionsM[3 * local + k] = topology.positions[3 * v + k];
    }
  } else {
    positionsM.set(topology.positions);
  }
  if (edgeMap) {
    for (let e = 0; e < edgeMap.length; e++) {
      if (!edgeMap[e]) continue;
      const local = edgeMap[e] - 1;
      geometryEdgeVertices[2 * local] = vertices[edges[2 * e]] - 1;
      geometryEdgeVertices[2 * local + 1] = vertices[edges[2 * e + 1]] - 1;
      for (let k = 0; k < 3; k++) positionsM[3 * (corners + local) + k] = pointsM[3 * e + k];
    }
  } else {
    positionsM.set(pointsM, 3 * corners);
  }
  // Compacting preserves canonical edge order, so the shared binary lookup
  // works on local ordinals without retaining either large remapping table.
  const localCells = nodeIndices ? indices.map(i => vertices[i] - 1) : indices;
  let cellNodes: Uint32Array | undefined;
  let cellOffsets: Uint32Array | undefined;
  let cellTypes: Uint32Array | undefined;
  let sliceTets: Uint32Array | undefined;
  const quadraticExport: QuadraticGeometryExport = {
    geometryEdgeVertices,
    volumeCells: cellCount ? {
      cellCount,
      cellMarkers: markers?.length ? markers : undefined,
      get cellNodes() {
        if (cellNodes) return cellNodes;
        const result = new Uint32Array(10 * cellCount);
        for (let c = 0; c < cellCount; c++) {
          writeQuadraticTet(localCells, c * 4, corners, geometryEdgeVertices, result, c * 10);
        }
        cellNodes = result;
        return result;
      },
      get cellOffsets() {
        if (!cellOffsets) {
          cellOffsets = new Uint32Array(cellCount + 1);
          for (let c = 1; c <= cellCount; c++) cellOffsets[c] = c * 10;
        }
        return cellOffsets;
      },
      get cellTypes() {
        return cellTypes ??= new Uint32Array(cellCount).fill(24); // VTK_QUADRATIC_TETRA
      },
    } : undefined,
  };
  return {
    positionsM, nodeIndices, surfaceIndices, vertices, corners, quadraticExport,
    get tetIndices() {
      return sliceTets ??= quadraticSliceTetrahedra(localCells, corners, geometryEdgeVertices);
    },
  };
}

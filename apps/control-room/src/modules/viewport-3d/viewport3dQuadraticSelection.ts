import type { DecodedTopology } from "@/kernel/api/codecs";
import type { DecodedComplexFieldVector, DecodedFieldVector } from "@/kernel/api/codecs/types";
import { savedSupportNodeIsActive, type DecodedSavedSupport } from "@/kernel/api/codecs/savedSupportCodec";
import type { Export3DVtkVolumeCells } from "@/shared/export-3d";

import {
  buildTopologySurfaceIndicesForElements,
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

/** The API has already evaluated the Bernstein coefficients. Verify that
 * those samples exactly cover complete Tet10 cells. Both compact layouts
 * retain ascending global vertices followed by ascending FMMT edge rows. */
export function prepareBernsteinDisplay(
  topology: DecodedTopology | null | undefined,
  field: DecodedFieldVector | DecodedComplexFieldVector,
  support?: DecodedSavedSupport | null,
) {
  const ids = field.nodeIndices;
  const geometry = topology?.quadraticGeometry;
  const fingerprint = topology?.topologyFingerprint?.replace(/^sha256:/, "");
  const stride = field.dtype === "complex128" ? 2 * field.componentCount : field.nComp;
  if (!topology || topology.formatVersion !== 3 || !geometry ||
      field.scopeKind !== "bernstein_p2_midpoints_v1" ||
      !/^sha256:[0-9a-f]{64}$/.test(field.scopeId ?? "") ||
      !fingerprint || fingerprint !== field.meshTopologyHash?.replace(/^sha256:/, "") ||
      !field.domainGenerationId ||
      topology.domainGenerationId !== field.domainGenerationId ||
      field.indexing !== "explicit_node_indices" ||
      !ids?.length || ids.length !== field.pointCount || field.grid[0] !== ids.length ||
      field.grid[1] !== 1 || field.grid[2] !== 1 || field.dtype === "float32" ||
      !Number.isInteger(stride) || stride <= 0 || field.values.length !== stride * ids.length ||
      field.values.some(value => !Number.isFinite(value))) {
    throw new Error("P2 display requires finite samples and a matching FMMT v3 domain.");
  }
  if (field.formatVersion === 3) {
    if (field.quantityId !== "m" || stride !== 3 || !support || support.nodeCount !== topology.nodeCount) {
      throw new Error("P2 Study display requires the original vertex support.");
    }
  } else if (field.formatVersion !== 5 || !field.quantityId.startsWith("analysis:frequency-response:frequency-")) {
    throw new Error("Unsupported P2 display source.");
  }
  const { nodeCount, cellOffsets, cellNodes, cellMarkers } = topology;
  if (!cellNodes || !cellOffsets || cellNodes.length !== 4 * (cellOffsets.length - 1) ||
      (cellMarkers?.length && cellMarkers.length !== cellOffsets.length - 1)) {
    throw new Error("P2 display requires the original Tet4 connectivity.");
  }
  const active = new Uint8Array(nodeCount + geometry.edges.length / 2);
  let previous = -1;
  for (const id of ids) {
    if (!Number.isSafeInteger(id) || id <= previous || id >= active.length) {
      throw new Error("P2 display has a duplicate, unordered or out-of-range sample.");
    }
    active[id] = 1;
    previous = id;
  }
  if (support) {
    for (let i = 0; i < nodeCount; i++) {
      if (Boolean(active[i]) !== savedSupportNodeIsActive(support, i)) {
        throw new Error("P2 display differs from the saved Study vertex support.");
      }
    }
  }
  const cells = new Set<number>();
  const tet = new Uint32Array(10);
  for (let c = 0; c < cellOffsets.length - 1; c++) {
    if (cellOffsets[c] !== 4 * c || cellOffsets[c + 1] !== 4 * (c + 1)) {
      throw new Error("P2 display requires Tet4 cells.");
    }
    if (cellMarkers?.[c] === 0) continue;
    writeQuadraticTet(cellNodes, 4 * c, nodeCount, geometry.edges, tet);
    if (tet.every(i => active[i] === 1)) cells.add(c);
  }
  if (!cells.size) throw new Error("P2 samples cover no complete magnetic element.");
  const indices = new Uint32Array(cells.size * 4);
  let row = 0;
  for (const c of cells) {
    for (let k = 0; k < 4; k++) indices[row++] = cellNodes[4 * c + k];
  }
  const faces = buildTopologySurfaceIndicesForElements(topology, cells);
  const markers = cellMarkers?.length ? Uint32Array.from(cells, c => cellMarkers[c]) : undefined;
  const selection = prepareQuadraticSelection(topology, indices, faces, markers, true);
  if (!selection.surfaceIndices.length || selection.positionsM.length !== 3 * ids.length) {
    throw new Error("P2 samples do not exactly cover the selected FMMT v3 cells.");
  }
  return selection;
}

import type { DecodedTopology } from "@/kernel/api/codecs";
import type {
  Export3DFemMeshTargetInput,
  Export3DFieldInput,
  Export3DNumericArray,
  Export3DTargetAppearance,
} from "@/shared/export-3d";

import { cellEnd, cellStart, cellType, topologyCellCsr } from "../viewport3dTopologyCells";
import { buildTopologySurfaceIndices } from "../viewport3dTopologyIndexModel";
import { prepareQuadraticSelection } from "../viewport3dQuadraticSelection";

export const QUADRATIC_EXPORT_NOTE =
  "Quadratic geometry uses four display triangles per face and Tet10 volume cells in VTU. " +
  "Edge field values interpolate vertex samples. Separate P2 field coefficients are unavailable.";

/** Playback frames have canonical FMVP rows only. Append local edge samples
 * after selecting the original vertices, never by indexing a frame past its end. */
export function appendEdgeSamples(
  values: Float64Array, edges: Uint32Array, components: 1 | 3,
): Float64Array {
  const count = values.length / components;
  if (!Number.isInteger(count) || edges.length % 2 !== 0) {
    throw new Error("Invalid quadratic export field or edge layout");
  }
  const output = new Float64Array(values.length + components * edges.length / 2);
  output.set(values);
  for (let e = 0; e < edges.length; e += 2) {
    const a = edges[e], b = edges[e + 1];
    if (a >= count || b >= count || a === b) throw new Error("Missing quadratic export endpoint");
    for (let k = 0; k < components; k++) {
      output[(count + e / 2) * components + k] =
        (values[a * components + k] + values[b * components + k]) / 2;
    }
  }
  return output;
}

function exportField(
  field: Export3DFieldInput | null, vertexMap: Uint32Array, corners: number, edges: Uint32Array,
): Export3DFieldInput | null {
  if (!field) return null;
  if (field.location === "cell") throw new Error("Tet10 export requires a vertex field");
  const { componentCount, nodeIndices } = field;
  const count = nodeIndices?.length ?? vertexMap.length;
  const source = new Int32Array(corners).fill(-1);
  for (let i = 0; i < count; i++) {
    const vertex = nodeIndices ? nodeIndices[i] : i;
    if (!Number.isInteger(vertex) || vertex < 0 || vertex >= vertexMap.length) {
      throw new Error("Quadratic export field has an invalid vertex index");
    }
    const row = vertexMap[vertex] - 1;
    if (row < 0) continue;
    if (source[row] !== -1) throw new Error("Duplicate quadratic export field sample");
    source[row] = i;
  }
  if (source.includes(-1)) throw new Error("Missing vertex field samples for the selected Tet10 cells");
  const interpolate = (data: Export3DNumericArray) => {
    if (data.length !== count * componentCount) throw new Error("Unexpected Tet10 vertex field length");
    const values = new Float64Array(corners * componentCount);
    for (let v = 0; v < corners; v++) {
      for (let k = 0; k < componentCount; k++) {
        values[v * componentCount + k] = data[source[v] * componentCount + k];
      }
    }
    return appendEdgeSamples(values, edges, componentCount);
  };
  if (field.kind === "real") return { ...field, nodeIndices: null, values: interpolate(field.values) };
  if (field.kind === "complex") {
    // Interpolate components before applying the phase or computing a magnitude.
    return {
      ...field, nodeIndices: null,
      realValues: interpolate(field.realValues),
      imagValues: interpolate(field.imagValues),
    };
  }
  return {
    ...field, nodeIndices: null,
    frames: field.frames.map(frame => ({ ...frame, values: interpolate(frame.values) })),
  };
}

/** Select the original Tet4 parents first. An empty part must never widen to
 * the complete domain. Keep a single contiguous view for an unfiltered range. */
function selectCells(
  topology: DecodedTopology, allowed: Uint8Array, start = 0, count?: number,
): { indices: Uint32Array; markers?: Uint32Array } {
  const cells = topologyCellCsr(topology);
  const end = count === undefined ? cells.count : start + count;
  if (!Number.isInteger(start) || !Number.isInteger(end) || start < 0 || end < start || end > cells.count) {
    throw new Error("Invalid Tet10 export element range");
  }
  const markers = topology.cellMarkers ?? topology.elementMarkers;
  if (markers.length && markers.length !== cells.count) throw new Error("Invalid Tet10 marker count");
  let selected = 0;
  let compact: Uint32Array | undefined;
  let compactMarkers: Uint32Array | undefined;
  for (let c = start; c < end; c++) {
    const offset = cellStart(cells, c);
    if (cellType(cells, c) !== 1 || offset !== 4 * c || cellEnd(cells, c) !== offset + 4) {
      throw new Error("Quadratic export requires Tet4 corner connectivity");
    }
    const nodes = cells.nodes;
    if (!allowed[nodes[offset]] || !allowed[nodes[offset + 1]] ||
        !allowed[nodes[offset + 2]] || !allowed[nodes[offset + 3]]) {
      if (!compact) {
        compact = new Uint32Array(4 * (end - start));
        compact.set(nodes.subarray(4 * start, offset));
        if (markers.length) {
          compactMarkers = new Uint32Array(end - start);
          compactMarkers.set(markers.subarray(start, c));
        }
      }
      continue;
    }
    if (compact) {
      for (let k = 0; k < 4; k++) compact[4 * selected + k] = nodes[offset + k];
      if (compactMarkers) compactMarkers[selected] = markers[c];
    }
    selected++;
  }
  return {
    indices: compact ? compact.subarray(0, 4 * selected) : cells.nodes.subarray(4 * start, 4 * end),
    markers: compactMarkers?.subarray(0, selected) ??
      (markers.length ? markers.subarray(start, end) : undefined),
  };
}

export function buildQuadraticFemTarget(input: {
  id: string;
  name: string;
  topology: DecodedTopology;
  allowedNodes: Uint8Array;
  surfaceIndices: Uint32Array | null;
  elementStart?: number;
  elementCount?: number;
  field: Export3DFieldInput | null;
  appearance: Export3DTargetAppearance;
}): Export3DFemMeshTargetInput | null {
  const { topology, id, name, appearance, allowedNodes, elementStart, elementCount } = input;
  const { nodeCount, quadraticGeometry: geometry } = topology;
  if (!geometry || topology.positions.length !== nodeCount * 3 || allowedNodes.length !== nodeCount) {
    throw new Error("Missing or incompatible FMMT v3 export geometry");
  }
  const { indices, markers } = selectCells(topology, allowedNodes, elementStart, elementCount);
  const cellCount = indices.length / 4;
  const faces = input.surfaceIndices?.length
    ? input.surfaceIndices
    : buildTopologySurfaceIndices({ indices, nodeCount, positions: topology.positions });
  if (!faces.length && !cellCount) return null;
  if (faces.some(node => !allowedNodes[node])) {
    throw new Error("A quadratic export face extends outside the selected vertex set");
  }
  const selected = prepareQuadraticSelection(
    topology, indices, faces, markers, !cellCount || cellCount !== topologyCellCsr(topology).count,
  );
  const { positionsM, nodeIndices, surfaceIndices, vertices, corners, quadraticExport } = selected;
  return {
    kind: "fem_mesh", id, name, appearance, positionsM, nodeIndices, surfaceIndices,
    field: exportField(input.field, vertices, corners, quadraticExport.geometryEdgeVertices),
    ...quadraticExport,
  };
}

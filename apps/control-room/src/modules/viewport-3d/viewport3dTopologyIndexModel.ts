import type { DecodedTopology } from "@/kernel/api/codecs";
import { geometryEdgeIndex } from "@/kernel/api/codecs/quadraticGeometry";

import {
  CELL_EDGES,
  CELL_FACES,
  cellEnd,
  cellStart,
  cellType,
  countCellFaces,
  forEachCellFace,
  topologyCellCsr,
  type Viewport3DTopologyCells,
} from "./viewport3dTopologyCells";
import { EdgeKeySet, FaceKeyTable, indexBound } from "./viewport3dTopologyKeys";


type Viewport3DTopologyFacets = Pick<
  DecodedTopology,
  | "boundaryFaces"
  | "facetNodes"
  | "facetOffsets"
  | "facetTypes"
>;

type Viewport3DTopologyInput = Viewport3DTopologyCells & Viewport3DTopologyFacets;

interface CanonicalFaceOwner {
  cellNodes: readonly number[];
  globalCellOrdinal: bigint | null;
  localCellIndex: number;
  type: number;
}

interface CanonicalFaceIncidence {
  faces: FaceKeyTable;
  /** First and last owner entry per face id (-1 when none). */
  heads: Int32Array;
  tails: Int32Array;
  /** Owner entries: cell index and next entry of the same face. */
  ownerCells: Int32Array;
  ownerNext: Int32Array;
  topology: Viewport3DTopologyCells;
}

export interface Viewport3DTopologySurfacePartInput {
  boundary_face_count: number;
  boundary_face_indices?: readonly number[];
  boundary_face_start: number;
  element_count?: number;
  element_start?: number;
  node_count?: number;
  node_indices?: readonly number[];
  node_start?: number;
  nodeCount?: number;
  surface_node_indices?: readonly number[] | null;
  surface_faces?: readonly (readonly number[])[];
}

export interface Viewport3DTopologyIndexPartInput
  extends Viewport3DTopologySurfacePartInput {
  id: string;
}

export interface Viewport3DPreparedPartTopologyIndices {
  edgeIndices: Uint32Array | null;
  surfaceIndices: Uint32Array | null;
  surfaceTriangleFacetIndices: Uint32Array | null;
  surfaceTriangleCellTypes: Uint32Array | null;
  surfaceTriangleGlobalCellOrdinals: BigUint64Array | null;
  surfaceNodeIndices: Uint32Array | null;
  surfaceNodeSelection: { nodeIndices: number[] } | null;
  volumeEdgeIndices: Uint32Array | null;
}

export interface Viewport3DTopologyIndexBundle {
  airboxPartsById: Map<string, Viewport3DPreparedPartTopologyIndices>;
  fallbackSurfaceEdgeIndices: Uint32Array | null;
  fallbackSurfaceIndices: Uint32Array;
  fallbackSurfaceNodeIndices: Uint32Array;
  fallbackVolumeEdgeIndices: Uint32Array;
  magneticPartsById: Map<string, Viewport3DPreparedPartTopologyIndices>;
}

export function buildViewport3DTopologyIndexBundle({
  airboxParts,
  magneticParts,
  magneticSurfacePartsByPartId,
  topology,
}: {
  airboxParts: readonly Viewport3DTopologyIndexPartInput[];
  magneticParts: readonly Viewport3DTopologyIndexPartInput[];
  magneticSurfacePartsByPartId?: ReadonlyMap<
    string,
    readonly Viewport3DTopologyIndexPartInput[]
  >;
  topology: Viewport3DTopologyInput;
}): Viewport3DTopologyIndexBundle {
  // Boundary faces of the whole mesh feed both the surface and its edges.
  const boundaryFaces = collectTopologyBoundaryFaces(topology, null);
  const fallbackSurfaceIndices = triangulateFaces(boundaryFaces);
  const fallbackSurfaceEdgeIndices = buildSemanticFaceEdgeIndices(boundaryFaces);
  const fallbackSurfaceNodeIndices = uniqueSortedIndices(fallbackSurfaceIndices);
  const fallbackVolumeEdgeIndices = buildTopologyVolumeEdgeIndices(topology);
  const canonicalFaceIncidence = buildCanonicalFaceIncidence(topology);
  const airboxVolumeEdgeFallback =
    airboxParts.length > 0
      ? buildUnclaimedVolumeEdgeIndices(topology, magneticParts) ??
        fallbackVolumeEdgeIndices
      : null;
  const magneticPartsById = new Map<
    string,
    Viewport3DPreparedPartTopologyIndices
  >();
  const airboxPartsById = new Map<
    string,
    Viewport3DPreparedPartTopologyIndices
  >();

  for (const part of magneticParts) {
    magneticPartsById.set(
      part.id,
      buildPreparedPartTopologyIndices({
        part,
        supplementalSurfaceParts:
          magneticSurfacePartsByPartId?.get(part.id) ?? [],
        canonicalFaceIncidence,
        topology,
      }),
    );
  }

  for (const part of airboxParts) {
    airboxPartsById.set(
      part.id,
      buildPreparedPartTopologyIndices({
        fallbackVolumeEdgeIndices: airboxVolumeEdgeFallback,
        canonicalFaceIncidence,
        part,
        topology,
      }),
    );
  }

  return {
    airboxPartsById,
    fallbackSurfaceEdgeIndices,
    fallbackSurfaceIndices,
    fallbackSurfaceNodeIndices,
    fallbackVolumeEdgeIndices,
    magneticPartsById,
  };
}

function buildPreparedPartTopologyIndices({
  canonicalFaceIncidence,
  fallbackVolumeEdgeIndices = null,
  part,
  supplementalSurfaceParts = [],
  topology,
}: {
  canonicalFaceIncidence: CanonicalFaceIncidence;
  fallbackVolumeEdgeIndices?: Uint32Array | null;
  part: Viewport3DTopologyIndexPartInput;
  supplementalSurfaceParts?: readonly Viewport3DTopologyIndexPartInput[];
  topology: Viewport3DTopologyInput;
}): Viewport3DPreparedPartTopologyIndices {
  const surfaceTriangles = buildPartSurfaceTrianglesWithSupplemental(
    part,
    topology,
    supplementalSurfaceParts,
    canonicalFaceIncidence,
  );
  const surfaceIndices = surfaceTriangles.indices;
  const surfaceNodeIndices = part.surface_node_indices != null
    ? uniqueSortedIndices(Uint32Array.from(part.surface_node_indices))
    : surfaceIndices
      ? uniqueSortedIndices(surfaceIndices)
      : null;
  return {
    edgeIndices: buildPartSurfaceEdgeIndicesWithSupplemental(
      part,
      topology,
      supplementalSurfaceParts,
    ),
    surfaceIndices,
    surfaceTriangleCellTypes: surfaceTriangles.cellTypes,
    surfaceTriangleFacetIndices: surfaceTriangles.facetIndices,
    surfaceTriangleGlobalCellOrdinals: surfaceTriangles.globalCellOrdinals,
    surfaceNodeIndices,
    surfaceNodeSelection: surfaceNodeIndices
      ? { nodeIndices: Array.from(surfaceNodeIndices) }
      : null,
    volumeEdgeIndices:
      buildPartVolumeEdgeIndices(part, topology) ?? fallbackVolumeEdgeIndices,
  };
}

export function buildPartSurfaceTriangleFacetIndices(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyFacets & Pick<DecodedTopology, "nodeCount">,
): Uint32Array | null {
  return buildPartSurfaceTrianglesWithSupplemental(part, topology, []).facetIndices;
}

export function buildPartSurfaceTriangleFacetIndicesWithSupplemental(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyFacets & Pick<DecodedTopology, "nodeCount">,
  supplemental: readonly Viewport3DTopologySurfacePartInput[],
  surfaceIndices: Uint32Array | null,
): Uint32Array | null {
  void surfaceIndices;
  return buildPartSurfaceTrianglesWithSupplemental(part, topology, supplemental)
    .facetIndices;
}

function buildPartSurfaceTrianglesWithSupplemental(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyFacets & Pick<DecodedTopology, "nodeCount">,
  supplemental: readonly Viewport3DTopologySurfacePartInput[],
  canonicalFaceIncidence: CanonicalFaceIncidence | null = null,
): {
  cellTypes: Uint32Array | null;
  facetIndices: Uint32Array | null;
  globalCellOrdinals: BigUint64Array | null;
  indices: Uint32Array | null;
} {
  const cellTypes: number[] = [];
  const facets: number[] = [];
  const globalCellOrdinals: bigint[] = [];
  let hasFacetMapping = true;
  const indices: number[] = [];
  const seenFaces = new Set<string>();
  const primaryClaim = canonicalFaceIncidence
    ? buildPartElementClaim(
        part,
        topology as Viewport3DTopologyInput,
      )
    : null;
  for (const sourcePart of [part, ...supplemental]) {
    for (const { facet, nodes } of semanticPartFaces(sourcePart, topology)) {
      const faceKey = canonicalFaceKey(nodes);
      if (seenFaces.has(faceKey)) continue;
      seenFaces.add(faceKey);
      const owner = canonicalFaceIncidence && primaryClaim
        ? resolveCanonicalFaceOwnerForPart(
            nodes,
            canonicalFaceIncidence,
            primaryClaim,
          )
        : null;
      const triangles: number[] = [];
      appendTriangulatedFace(triangles, nodes);
      for (let offset = 0; offset + 2 < triangles.length; offset += 3) {
        const a = triangles[offset] ?? 0;
        const b = triangles[offset + 1] ?? 0;
        const c = triangles[offset + 2] ?? 0;
        if (a >= topology.nodeCount || b >= topology.nodeCount || c >= topology.nodeCount) {
          continue;
        }
        indices.push(a, b, c);
        facets.push(facet ?? 0);
        hasFacetMapping = hasFacetMapping && facet !== null;
        if (canonicalFaceIncidence) {
          const globalCellOrdinal = owner?.globalCellOrdinal ?? null;
          globalCellOrdinals.push(globalCellOrdinal ?? BigInt(0));
          cellTypes.push(globalCellOrdinal === null ? 0 : owner?.type ?? 0);
        }
      }
    }
  }
  return {
    cellTypes: canonicalFaceIncidence && indices.length
      ? Uint32Array.from(cellTypes)
      : null,
    facetIndices: facets.length && hasFacetMapping ? Uint32Array.from(facets) : null,
    globalCellOrdinals: canonicalFaceIncidence && indices.length
      ? BigUint64Array.from(globalCellOrdinals)
      : null,
    indices: indices.length ? Uint32Array.from(indices) : null,
  };
}

function buildCanonicalFaceIncidence(
  topology: Viewport3DTopologyCells,
): CanonicalFaceIncidence {
  const cells = topologyCellCsr(topology);
  const faceSlots = countCellFaces(cells);
  const faces = new FaceKeyTable(faceSlots);
  const heads = new Int32Array(faceSlots).fill(-1);
  const tails = new Int32Array(faceSlots).fill(-1);
  const ownerCells = new Int32Array(faceSlots);
  const ownerNext = new Int32Array(faceSlots).fill(-1);
  let owners = 0;
  forEachCellFace(cells, topology.nodeCount, (cell, _localFace, n0, n1, n2, n3) => {
    const id = faces.intern(n0, n1, n2, n3);
    ownerCells[owners] = cell;
    if ((tails[id] ?? -1) < 0) heads[id] = owners;
    else ownerNext[tails[id] ?? 0] = owners;
    tails[id] = owners;
    owners += 1;
  });
  return { faces, heads, ownerCells, ownerNext, tails, topology };
}

function canonicalFaceOwners(
  incidence: CanonicalFaceIncidence,
  nodes: readonly number[],
): CanonicalFaceOwner[] {
  const id = incidence.faces.find(nodes);
  if (id < 0) return [];
  const { topology } = incidence;
  const globalOrdinals = topology.cellGlobalOrdinals;
  const hasGlobalOrdinals =
    globalOrdinals?.length === topologyCellCount(topology);
  const owners: CanonicalFaceOwner[] = [];
  for (let entry = incidence.heads[id] ?? -1; entry >= 0; entry = incidence.ownerNext[entry] ?? -1) {
    const localCellIndex = incidence.ownerCells[entry] ?? 0;
    const cell = topologyCellAt(topology, localCellIndex);
    if (!cell) continue;
    owners.push({
      cellNodes: cell.nodes,
      globalCellOrdinal: hasGlobalOrdinals
        ? globalOrdinals?.[localCellIndex] ?? null
        : null,
      localCellIndex,
      type: cell.type,
    });
  }
  return owners;
}

function resolveCanonicalFaceOwnerForPart(
  nodes: readonly number[],
  incidence: CanonicalFaceIncidence,
  primaryClaim: PartElementClaim,
): CanonicalFaceOwner | null {
  const owners = canonicalFaceOwners(incidence, nodes);
  const primaryOwners = owners.filter((owner) =>
    isElementClaimed(
      owner.localCellIndex,
      owner.cellNodes,
      [primaryClaim],
    ),
  );
  return primaryOwners.length === 1 ? primaryOwners[0] ?? null : null;
}

function canonicalFaceKey(nodes: readonly number[]): string {
  return `${nodes.length}:${[...nodes]
    .sort((left, right) => left - right)
    .join(":")}`;
}

export function buildPartSurfaceEdgeIndicesWithSupplemental(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyFacets,
  supplemental: readonly Viewport3DTopologySurfacePartInput[],
): Uint32Array | null {
  return buildSemanticFaceEdgeIndices(
    [part, ...supplemental].flatMap((sourcePart) =>
      semanticPartFaces(sourcePart, topology).map(({ nodes }) => nodes),
    ),
  );
}

function semanticPartFaces(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyFacets,
): Array<{ facet: number | null; nodes: readonly number[] }> {
  if (part.surface_faces?.length) {
    const exactFacetIndices = part.boundary_face_indices;
    return part.surface_faces.flatMap((nodes, index) => {
      const facet = exactFacetIndices?.[index] ??
        (index < Math.max(0, Math.floor(part.boundary_face_count))
          ? Math.max(0, Math.floor(part.boundary_face_start)) + index
          : null);
      return nodes.length >= 3 ? [{ facet, nodes }] : [];
    });
  }
  const facets = part.boundary_face_indices?.length
    ? part.boundary_face_indices
    : Array.from(
        { length: Math.max(0, Math.floor(part.boundary_face_count)) },
        (_unused, index) =>
          Math.max(0, Math.floor(part.boundary_face_start)) + index,
      );
  const metadataFaces = facets.flatMap((facet) => {
    const nodes = topologyFacetNodes(topology, facet);
    return nodes && nodes.length >= 3 ? [{ facet, nodes }] : [];
  });
  if (metadataFaces.length > 0 || facets.length > 0) {
    return metadataFaces;
  }

  return derivedPartBoundaryFaces(
    part,
    topology as Viewport3DTopologyInput,
  ).map((nodes) => ({ facet: null, nodes }));
}

function derivedPartBoundaryFaces(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyInput,
): readonly (readonly number[])[] {
  const claim = buildPartElementClaim(part, topology);
  if (!claim) return [];

  const selectedElements = new Set<number>();
  if (claim.type === "range") {
    for (let element = claim.start; element < claim.end; element += 1) {
      selectedElements.add(element);
    }
  } else {
    forEachTopologyCell(topology, (element, _type, nodes) => {
      if (isElementClaimed(element, nodes, [claim])) {
        selectedElements.add(element);
      }
    });
  }
  if (selectedElements.size === 0) return [];

  return collectTopologyBoundaryFaces(topology, selectedElements);
}

export function buildTetraSurfaceIndices(indices: Uint32Array): Uint32Array {
  const tetraCount = Math.floor(indices.length / 4);
  const faces = new Uint32Array(tetraCount * 12);

  for (let tetra = 0; tetra < tetraCount; tetra += 1) {
    const source = tetra * 4;
    const target = tetra * 12;
    const a = indices[source] ?? 0;
    const b = indices[source + 1] ?? 0;
    const c = indices[source + 2] ?? 0;
    const d = indices[source + 3] ?? 0;

    faces.set([a, b, c, a, b, d, a, c, d, b, c, d], target);
  }

  return faces;
}

export function buildTetraVolumeEdgeIndices(indices: Uint32Array): Uint32Array {
  const tetraCount = Math.floor(indices.length / 4);
  const edges: number[] = [];
  const numericKeyBase = resolveNumericEdgeKeyBase(indices);

  if (numericKeyBase !== null) {
    const seen = new Set<number>();
    for (let tetra = 0; tetra < tetraCount; tetra += 1) {
      const source = tetra * 4;
      const a = indices[source] ?? 0;
      const b = indices[source + 1] ?? 0;
      const c = indices[source + 2] ?? 0;
      const d = indices[source + 3] ?? 0;

      appendTetraEdgeByNumericKey(edges, seen, numericKeyBase, a, b);
      appendTetraEdgeByNumericKey(edges, seen, numericKeyBase, a, c);
      appendTetraEdgeByNumericKey(edges, seen, numericKeyBase, a, d);
      appendTetraEdgeByNumericKey(edges, seen, numericKeyBase, b, c);
      appendTetraEdgeByNumericKey(edges, seen, numericKeyBase, b, d);
      appendTetraEdgeByNumericKey(edges, seen, numericKeyBase, c, d);
    }

    return new Uint32Array(edges);
  }

  const seen = new Set<string>();

  for (let tetra = 0; tetra < tetraCount; tetra += 1) {
    const source = tetra * 4;
    const a = indices[source] ?? 0;
    const b = indices[source + 1] ?? 0;
    const c = indices[source + 2] ?? 0;
    const d = indices[source + 3] ?? 0;

    appendTetraEdgeByStringKey(edges, seen, a, b);
    appendTetraEdgeByStringKey(edges, seen, a, c);
    appendTetraEdgeByStringKey(edges, seen, a, d);
    appendTetraEdgeByStringKey(edges, seen, b, c);
    appendTetraEdgeByStringKey(edges, seen, b, d);
    appendTetraEdgeByStringKey(edges, seen, c, d);
  }

  return new Uint32Array(edges);
}

/** Subdivide each Tri6 into four consistently wound display triangles.
 * Keep canonical node numbers and use one shared display point per edge.
 * Markers and 64-bit owner ordinals stay on the original facet. */
export function quadraticSurfaceIndices(
  corners: Uint32Array,
  nodeCount: number,
  edges: Uint32Array,
): Uint32Array {
  if (corners.length % 3 !== 0) throw new Error("FMMT v3 requires triangular faces");
  const result = new Uint32Array(corners.length * 4);
  for (let i = 0; i < corners.length; i += 3) {
    const a = corners[i], b = corners[i + 1], c = corners[i + 2];
    const ab = nodeCount + geometryEdgeIndex(edges, a, b);
    const bc = nodeCount + geometryEdgeIndex(edges, b, c);
    const ca = nodeCount + geometryEdgeIndex(edges, c, a);
    result.set([a, ab, ca, ab, b, bc, ca, bc, c, ab, bc, ca], 4 * i);
  }
  return result;
}

/** Write four corners followed by AB, BC, CA, AD, BD, CD (VTK Tet10).
 * Indices keep the canonical vertex prefix and one shared point per edge. */
export function writeQuadraticTet(
  corners: ArrayLike<number>, start: number, nodeCount: number, edges: Uint32Array,
  result: Uint32Array, offset = 0,
): void {
  const a = corners[start], b = corners[start + 1], c = corners[start + 2], d = corners[start + 3];
  result[offset] = a;
  result[offset + 1] = b;
  result[offset + 2] = c;
  result[offset + 3] = d;
  result[offset + 4] = nodeCount + geometryEdgeIndex(edges, a, b);
  result[offset + 5] = nodeCount + geometryEdgeIndex(edges, b, c);
  result[offset + 6] = nodeCount + geometryEdgeIndex(edges, c, a);
  result[offset + 7] = nodeCount + geometryEdgeIndex(edges, a, d);
  result[offset + 8] = nodeCount + geometryEdgeIndex(edges, b, d);
  result[offset + 9] = nodeCount + geometryEdgeIndex(edges, c, d);
}

/** Split the central octahedron along AB-CD for both Analyze and Trim.
 * The four exterior faces agree with the surface Tri6 subdivision. */
export const QUADRATIC_TET_CHILDREN = [
  0, 4, 6, 7, 4, 1, 5, 8, 6, 5, 2, 9, 7, 8, 9, 3,
  4, 9, 6, 7, 4, 9, 7, 8, 4, 9, 8, 5, 4, 9, 5, 6,
] as const;

export function quadraticSliceTetrahedra(
  corners: Uint32Array,
  nodeCount: number,
  edges: Uint32Array,
): Uint32Array {
  if (corners.length % 4 !== 0) throw new Error("FMMT v3 requires Tet4 cells");
  const result = new Uint32Array(corners.length * 8);
  const tet = new Uint32Array(10);
  for (let i = 0; i < corners.length; i += 4) {
    writeQuadraticTet(corners, i, nodeCount, edges, tet);
    for (let j = 0; j < QUADRATIC_TET_CHILDREN.length; j++) {
      result[8 * i + j] = tet[QUADRATIC_TET_CHILDREN[j]];
    }
  }
  return result;
}

/** The wire shows the actual element edges, never tessellation diagonals. */
export function quadraticWireIndices(
  corners: Uint32Array,
  nodeCount: number,
  edges: Uint32Array,
): Uint32Array {
  if (corners.length % 2 !== 0) throw new Error("FMMT v3 requires wire endpoint pairs");
  const result = new Uint32Array(corners.length * 2);
  for (let i = 0; i < corners.length; i += 2) {
    const a = corners[i], b = corners[i + 1];
    const middle = nodeCount + geometryEdgeIndex(edges, a, b);
    result[2 * i] = a;
    result[2 * i + 1] = middle;
    result[2 * i + 2] = middle;
    result[2 * i + 3] = b;
  }
  return result;
}

export function buildTopologySurfaceIndices(
  topology: Viewport3DTopologyCells,
): Uint32Array {
  return buildTopologySurfaceIndicesForElements(topology, null);
}

export function buildTopologySurfaceIndicesForElements(
  topology: Viewport3DTopologyCells,
  selectedElements: ReadonlySet<number> | null,
): Uint32Array {
  return triangulateFaces(collectTopologyBoundaryFaces(topology, selectedElements));
}

function triangulateFaces(faces: readonly (readonly number[])[]): Uint32Array {
  const triangles: number[] = [];
  for (const face of faces) {
    appendTriangulatedFace(triangles, face);
  }
  return Uint32Array.from(triangles);
}

function collectTopologyBoundaryFaces(
  topology: Viewport3DTopologyCells,
  selectedElements: ReadonlySet<number> | null,
): readonly (readonly number[])[] {
  const cells = topologyCellCsr(topology);
  const faceSlots = countCellFaces(cells);
  const faces = new FaceKeyTable(faceSlots);
  const counts = new Int32Array(faceSlots);
  // The first occurrence keeps its own node order for triangulation.
  const firstCells = new Int32Array(faceSlots);
  const firstLocalFaces = new Uint8Array(faceSlots);
  forEachCellFace(
    cells,
    topology.nodeCount,
    (cell, localFace, n0, n1, n2, n3) => {
      const id = faces.intern(n0, n1, n2, n3);
      if (faces.created) {
        firstCells[id] = cell;
        firstLocalFaces[id] = localFace;
      }
      counts[id] = (counts[id] ?? 0) + 1;
    },
    selectedElements,
  );

  const boundary: number[][] = [];
  const positions = topology.positions;
  for (let id = 0; id < faces.size; id += 1) {
    if (counts[id] !== 1) continue;
    const cell = firstCells[id] ?? 0;
    const start = cellStart(cells, cell);
    const localFace = CELL_FACES[cellType(cells, cell)]?.[firstLocalFaces[id] ?? 0] ?? [];
    const face = localFace.map((corner) => cells.nodes[start + corner] ?? 0);
    boundary.push(orientBoundaryFaceOutward(face, cells, cell, positions));
  }
  return boundary;
}

/**
 * Ensures every extracted boundary face has consistent outward right-handed
 * winding relative to its owning interior cell centroid, regardless of whether
 * individual mesh cells have positive or negative Jacobian orientation.
 */
function orientBoundaryFaceOutward(
  face: number[],
  cells: ReturnType<typeof topologyCellCsr>,
  cell: number,
  positions: ArrayLike<number> | undefined,
): number[] {
  if (!positions || face.length < 3) return face;
  const start = cellStart(cells, cell);
  const end = cellEnd(cells, cell);
  const cellVertCount = end - start;
  if (cellVertCount < 4) return face;

  let cx = 0;
  let cy = 0;
  let cz = 0;
  for (let i = start; i < end; i += 1) {
    const idx = (cells.nodes[i] ?? 0) * 3;
    cx += positions[idx] ?? 0;
    cy += positions[idx + 1] ?? 0;
    cz += positions[idx + 2] ?? 0;
  }
  cx /= cellVertCount;
  cy /= cellVertCount;
  cz /= cellVertCount;

  const i0 = (face[0] ?? 0) * 3;
  const i1 = (face[1] ?? 0) * 3;
  const i2 = (face[2] ?? 0) * 3;
  const x0 = positions[i0] ?? 0;
  const y0 = positions[i0 + 1] ?? 0;
  const z0 = positions[i0 + 2] ?? 0;
  const e1x = (positions[i1] ?? 0) - x0;
  const e1y = (positions[i1 + 1] ?? 0) - y0;
  const e1z = (positions[i1 + 2] ?? 0) - z0;
  const e2x = (positions[i2] ?? 0) - x0;
  const e2y = (positions[i2 + 1] ?? 0) - y0;
  const e2z = (positions[i2 + 2] ?? 0) - z0;
  const nx = e1y * e2z - e1z * e2y;
  const ny = e1z * e2x - e1x * e2z;
  const nz = e1x * e2y - e1y * e2x;

  let fx = 0;
  let fy = 0;
  let fz = 0;
  for (let i = 0; i < face.length; i += 1) {
    const idx = (face[i] ?? 0) * 3;
    fx += positions[idx] ?? 0;
    fy += positions[idx + 1] ?? 0;
    fz += positions[idx + 2] ?? 0;
  }
  fx /= face.length;
  fy /= face.length;
  fz /= face.length;

  if (nx * (fx - cx) + ny * (fy - cy) + nz * (fz - cz) < 0) {
    face.reverse();
  }
  return face;
}

export function buildTopologySurfaceEdgeIndices(
  topology: Viewport3DTopologyCells,
): Uint32Array | null {
  return buildSemanticFaceEdgeIndices(
    collectTopologyBoundaryFaces(topology, null),
  );
}

export function buildTopologySurfaceEdgeIndicesForElements(
  topology: Viewport3DTopologyCells,
  selectedElements: ReadonlySet<number>,
): Uint32Array | null {
  return buildSemanticFaceEdgeIndices(
    collectTopologyBoundaryFaces(topology, selectedElements),
  );
}

function buildSemanticFaceEdgeIndices(
  faces: readonly (readonly number[])[],
): Uint32Array | null {
  const edges: number[] = [];
  let bound = 0;
  for (const face of faces) bound = Math.max(bound, indexBound(face));
  const seen = new EdgeKeySet(bound);
  for (const face of faces) {
    for (let index = 0; index < face.length; index += 1) {
      const left = face[index];
      const right = face[(index + 1) % face.length];
      if (left === undefined || right === undefined) continue;
      appendEdge(edges, seen, left, right);
    }
  }
  return edges.length ? Uint32Array.from(edges) : null;
}

export function buildTopologyVolumeEdgeIndices(
  topology: Viewport3DTopologyCells,
): Uint32Array {
  return buildTopologyVolumeEdgeIndicesWhere(topology, null);
}

export function buildTopologyVolumeEdgeIndicesForElements(
  topology: Viewport3DTopologyCells,
  selectedElements: ReadonlySet<number>,
): Uint32Array {
  return buildTopologyVolumeEdgeIndicesWhere(
    topology,
    (element) => selectedElements.has(element),
  );
}

export function topologyCellAt(
  topology: Viewport3DTopologyCells,
  element: number,
): { nodes: readonly number[]; type: number } | null {
  if (!Number.isInteger(element) || element < 0) return null;
  if (
    topology.cellTypes &&
    topology.cellOffsets &&
    topology.cellNodes &&
    topology.cellOffsets.length === topology.cellTypes.length + 1 &&
    element < topology.cellTypes.length
  ) {
    const start = topology.cellOffsets[element] ?? 0;
    const end = topology.cellOffsets[element + 1] ?? start;
    return {
      nodes: Array.from(topology.cellNodes.subarray(start, end)),
      type: topology.cellTypes[element] ?? 0,
    };
  }
  const start = element * 4;
  if (start + 3 >= topology.indices.length) return null;
  return {
    nodes: Array.from(topology.indices.subarray(start, start + 4)),
    type: 1,
  };
}

export function topologyCellEdges(
  topology: Viewport3DTopologyCells,
  element: number,
): readonly (readonly [number, number])[] {
  const cell = topologyCellAt(topology, element);
  if (!cell) return [];
  return (CELL_EDGES[cell.type] ?? []).flatMap(([leftCorner, rightCorner]) => {
    const left = cell.nodes[leftCorner];
    const right = cell.nodes[rightCorner];
    return left === undefined || right === undefined ? [] : [[left, right] as const];
  });
}

export function buildPartSurfaceIndices(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyFacets & Pick<DecodedTopology, "nodeCount">,
): Uint32Array | null {
  if (part.surface_faces?.length) {
    return flattenSurfaceFaces(part.surface_faces);
  }

  if (part.boundary_face_indices?.length) {
    return surfaceIndicesFromBoundaryFaces(
      topology,
      part.boundary_face_indices,
    );
  }

  if (part.boundary_face_count > 0) {
    return surfaceIndicesFromBoundaryFaceRange(
      topology,
      part.boundary_face_start,
      part.boundary_face_count,
    );
  }

  return buildPartSurfaceTrianglesWithSupplemental(part, topology, []).indices;
}

export function buildPartSurfaceIndicesWithSupplemental(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyFacets & Pick<DecodedTopology, "nodeCount">,
  supplementalSurfaceParts: readonly Viewport3DTopologySurfacePartInput[],
): Uint32Array | null {
  return buildPartSurfaceTrianglesWithSupplemental(
    part,
    topology,
    supplementalSurfaceParts,
  ).indices;
}

export function buildPartVolumeEdgeIndices(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyCells,
): Uint32Array | null {
  const elementStart = Math.max(0, Math.floor(part.element_start ?? 0));
  const elementCount = Math.max(0, Math.floor(part.element_count ?? 0));
  if (elementCount > 0) {
    const end = Math.min(topologyCellCount(topology), elementStart + elementCount);
    if (end > elementStart) {
      return buildTopologyVolumeEdgeIndicesWhere(
        topology,
        (element) => element >= elementStart && element < end,
      );
    }
  }

  return buildPartVolumeEdgeIndicesFromNodes(part, topology);
}

export function buildSurfaceEdgeIndices(
  surfaceIndices: ArrayLike<number> | null | undefined,
): Uint32Array | null {
  if (!surfaceIndices || surfaceIndices.length < 3 || surfaceIndices.length % 3 !== 0) {
    return null;
  }

  const seen = new EdgeKeySet(indexBound(surfaceIndices));
  const maxEdges = surfaceIndices.length;
  const edges = new Uint32Array(maxEdges * 2);
  let edgeCount = 0;

  for (let index = 0; index < surfaceIndices.length; index += 3) {
    const a = surfaceIndices[index];
    const b = surfaceIndices[index + 1];
    const c = surfaceIndices[index + 2];
    if (!isValidIndex(a) || !isValidIndex(b) || !isValidIndex(c)) {
      return null;
    }

    edgeCount = appendSurfaceEdge(edges, seen, edgeCount, a, b);
    edgeCount = appendSurfaceEdge(edges, seen, edgeCount, b, c);
    edgeCount = appendSurfaceEdge(edges, seen, edgeCount, c, a);
  }

  return edgeCount > 0 ? edges.slice(0, edgeCount) : null;
}

export function buildUnclaimedVolumeEdgeIndices(
  topology: Viewport3DTopologyCells,
  claimedParts: readonly Viewport3DTopologySurfacePartInput[],
): Uint32Array | null {
  if (topologyCellCount(topology) === 0) return null;
  if (claimedParts.length === 0) {
    return buildTopologyVolumeEdgeIndices(topology);
  }

  const claims: PartElementClaim[] = [];
  for (const part of claimedParts) {
    const claim = buildPartElementClaim(part, topology);
    if (claim) {
      claims.push(claim);
    }
  }
  if (claims.length === 0) return null;

  let claimedElementCount = 0;
  const rangeClaimsOnly = claims.every((claim) => claim.type === "range");
  const edges = buildTopologyVolumeEdgeIndicesWhere(topology, (element, nodes) => {
    const claimed = isElementClaimed(element, rangeClaimsOnly ? [] : nodes(), claims);
    if (claimed) claimedElementCount += 1;
    return !claimed;
  });

  if (claimedElementCount === 0) return null;

  return edges.length ? edges : null;
}

export function uniqueSortedIndices(indices: Uint32Array): Uint32Array {
  const sorted = Uint32Array.from(indices).sort();
  let unique = 0;
  for (let index = 0; index < sorted.length; index += 1) {
    const value = sorted[index] ?? 0;
    if (unique === 0 || sorted[unique - 1] !== value) {
      sorted[unique] = value;
      unique += 1;
    }
  }
  return sorted.slice(0, unique);
}

export function transferablesForTopologyIndexBundle(
  bundle: Viewport3DTopologyIndexBundle,
): Transferable[] {
  const transferables: Transferable[] = [];
  addArrayBufferTransferable(transferables, bundle.fallbackSurfaceEdgeIndices?.buffer);
  addArrayBufferTransferable(transferables, bundle.fallbackSurfaceIndices.buffer);
  addArrayBufferTransferable(transferables, bundle.fallbackSurfaceNodeIndices.buffer);
  addArrayBufferTransferable(
    transferables,
    bundle.fallbackVolumeEdgeIndices.buffer,
  );
  for (const prepared of bundle.magneticPartsById.values()) {
    addPreparedPartTransferables(transferables, prepared);
  }
  for (const prepared of bundle.airboxPartsById.values()) {
    addPreparedPartTransferables(transferables, prepared);
  }
  return [...new Set(transferables)];
}

export function topologyIndexBundleByteLength(
  bundle: Viewport3DTopologyIndexBundle,
): number {
  let total =
    (bundle.fallbackSurfaceEdgeIndices?.byteLength ?? 0) +
    bundle.fallbackSurfaceIndices.byteLength +
    bundle.fallbackSurfaceNodeIndices.byteLength +
    bundle.fallbackVolumeEdgeIndices.byteLength;
  for (const prepared of bundle.magneticPartsById.values()) {
    total += preparedTopologyIndexByteLength(prepared);
  }
  for (const prepared of bundle.airboxPartsById.values()) {
    total += preparedTopologyIndexByteLength(prepared);
  }
  return total;
}

function preparedTopologyIndexByteLength(
  prepared: Viewport3DPreparedPartTopologyIndices,
): number {
  return (
    (prepared.edgeIndices?.byteLength ?? 0) +
    (prepared.surfaceIndices?.byteLength ?? 0) +
    (prepared.surfaceTriangleCellTypes?.byteLength ?? 0) +
    (prepared.surfaceTriangleFacetIndices?.byteLength ?? 0) +
    (prepared.surfaceTriangleGlobalCellOrdinals?.byteLength ?? 0) +
    (prepared.surfaceNodeIndices?.byteLength ?? 0) +
    (prepared.volumeEdgeIndices?.byteLength ?? 0)
  );
}

function addPreparedPartTransferables(
  transferables: Transferable[],
  prepared: Viewport3DPreparedPartTopologyIndices,
): void {
  addArrayBufferTransferable(transferables, prepared.edgeIndices?.buffer);
  addArrayBufferTransferable(transferables, prepared.surfaceIndices?.buffer);
  addArrayBufferTransferable(
    transferables,
    prepared.surfaceTriangleFacetIndices?.buffer,
  );
  addArrayBufferTransferable(
    transferables,
    prepared.surfaceTriangleCellTypes?.buffer,
  );
  addArrayBufferTransferable(
    transferables,
    prepared.surfaceTriangleGlobalCellOrdinals?.buffer,
  );
  addArrayBufferTransferable(transferables, prepared.surfaceNodeIndices?.buffer);
  addArrayBufferTransferable(transferables, prepared.volumeEdgeIndices?.buffer);
}

function addArrayBufferTransferable(
  transferables: Transferable[],
  buffer: ArrayBufferLike | undefined,
): void {
  if (buffer instanceof ArrayBuffer) {
    transferables.push(buffer);
  }
}

function buildPartVolumeEdgeIndicesFromNodes(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyCells,
): Uint32Array | null {
  const nodeSet = buildPartNodeSet(part, topology.nodeCount);
  if (!nodeSet) return null;

  const edges = buildTopologyVolumeEdgeIndicesWhere(
    topology,
    (_element, nodes) => nodes().every((node) => nodeSet.has(node)),
  );
  return edges.length ? edges : null;
}

type PartElementClaim =
  | { end: number; start: number; type: "range" }
  | { nodeSet: Set<number>; type: "nodes" };

function buildPartElementClaim(
  part: Viewport3DTopologySurfacePartInput,
  topology: Viewport3DTopologyCells,
): PartElementClaim | null {
  const elementStart = Math.max(0, Math.floor(part.element_start ?? 0));
  const elementCount = Math.max(0, Math.floor(part.element_count ?? 0));
  const topologyElementCount = topologyCellCount(topology);
  if (elementCount > 0 && elementStart < topologyElementCount) {
    const end = Math.min(topologyElementCount, elementStart + elementCount);
    return { end, start: elementStart, type: "range" };
  }

  const nodeSet = buildPartNodeSet(part, topology.nodeCount);
  return nodeSet ? { nodeSet, type: "nodes" } : null;
}

function isElementClaimed(
  elementIndex: number,
  nodes: readonly number[],
  claims: readonly PartElementClaim[],
): boolean {
  for (const claim of claims) {
    if (claim.type === "range") {
      if (elementIndex >= claim.start && elementIndex < claim.end) {
        return true;
      }
      continue;
    }
    const nodeSet = claim.nodeSet;
    if (nodes.every((node) => nodeSet.has(node))) {
      return true;
    }
  }
  return false;
}

function buildPartNodeSet(
  part: Viewport3DTopologySurfacePartInput,
  nodeCount: number,
): Set<number> | null {
  if (part.node_indices?.length) {
    return new Set(
      part.node_indices.filter(
        (nodeIndex) =>
          Number.isInteger(nodeIndex) && nodeIndex >= 0 && nodeIndex < nodeCount,
      ),
    );
  }

  const start = Math.max(0, Math.floor(part.node_start ?? 0));
  const rawCount = part.node_count ?? part.nodeCount;
  const count =
    rawCount === undefined || (rawCount <= 0 && start > 0)
      ? nodeCount - start
      : Math.max(0, Math.floor(rawCount));
  if (count <= 0 || start >= nodeCount) return null;

  const end = Math.min(nodeCount, start + count);
  const nodes = new Set<number>();
  for (let nodeIndex = start; nodeIndex < end; nodeIndex += 1) {
    nodes.add(nodeIndex);
  }
  return nodes;
}

function flattenSurfaceFaces(
  surfaceFaces: readonly (readonly number[])[],
): Uint32Array {
  const indices: number[] = [];

  for (const face of surfaceFaces) {
    appendTriangulatedFace(indices, face);
  }

  return new Uint32Array(indices);
}

function surfaceIndicesFromBoundaryFaces(
  topology: Viewport3DTopologyFacets,
  faceIndices: readonly number[],
): Uint32Array | null {
  if (!faceIndices.length) return null;
  const indices: number[] = [];
  for (const faceIndex of faceIndices) {
    const nodes = topologyFacetNodes(topology, faceIndex);
    if (nodes) appendTriangulatedFace(indices, nodes);
  }
  return indices.length ? Uint32Array.from(indices) : null;
}

function surfaceIndicesFromBoundaryFaceRange(
  topology: Viewport3DTopologyFacets,
  start: number,
  count: number,
): Uint32Array | null {
  const safeStart = Math.max(0, Math.floor(start));
  const safeCount = Math.max(0, Math.floor(count));
  if (safeCount === 0) return null;

  const faceIndices = Array.from(
    { length: safeCount },
    (_unused, index) => safeStart + index,
  );
  return surfaceIndicesFromBoundaryFaces(topology, faceIndices);
}

function appendTriangulatedFace(target: number[], face: readonly number[]): void {
  if (face.length < 3) return;
  const anchor = face[0] ?? 0;
  for (let index = 1; index + 1 < face.length; index += 1) {
    target.push(anchor, face[index] ?? 0, face[index + 1] ?? 0);
  }
}

function topologyCellCount(topology: Viewport3DTopologyCells): number {
  if (
    topology.cellTypes &&
    topology.cellOffsets &&
    topology.cellNodes &&
    topology.cellOffsets.length === topology.cellTypes.length + 1
  ) {
    return topology.cellTypes.length;
  }
  return Math.floor(topology.indices.length / 4);
}

function forEachTopologyCell(
  topology: Viewport3DTopologyCells,
  visit: (element: number, type: number, nodes: readonly number[]) => void,
): void {
  if (
    topology.cellTypes &&
    topology.cellOffsets &&
    topology.cellNodes &&
    topology.cellOffsets.length === topology.cellTypes.length + 1
  ) {
    for (let element = 0; element < topology.cellTypes.length; element += 1) {
      const start = topology.cellOffsets[element] ?? 0;
      const end = topology.cellOffsets[element + 1] ?? start;
      visit(element, topology.cellTypes[element] ?? 0, Array.from(topology.cellNodes.subarray(start, end)));
    }
    return;
  }

  for (let source = 0, element = 0; source + 3 < topology.indices.length; source += 4, element += 1) {
    visit(element, 1, Array.from(topology.indices.subarray(source, source + 4)));
  }
}

function buildTopologyVolumeEdgeIndicesWhere(
  topology: Viewport3DTopologyCells,
  // Nodes are materialized only for predicates that read them.
  include: ((element: number, nodes: () => readonly number[]) => boolean) | null,
): Uint32Array {
  const cells = topologyCellCsr(topology);
  const edges: number[] = [];
  const seen = new EdgeKeySet(Math.max(topology.nodeCount, indexBound(cells.nodes)));
  for (let element = 0; element < cells.count; element += 1) {
    const start = cellStart(cells, element);
    const end = cellEnd(cells, element);
    if (include && !include(element, () => Array.from(cells.nodes.subarray(start, end)))) continue;
    for (const [leftCorner, rightCorner] of CELL_EDGES[cellType(cells, element)] ?? []) {
      if (start + leftCorner >= end || start + rightCorner >= end) continue;
      appendEdge(edges, seen, cells.nodes[start + leftCorner] ?? 0, cells.nodes[start + rightCorner] ?? 0);
    }
  }
  return Uint32Array.from(edges);
}

function appendEdge(
  edges: number[],
  seen: EdgeKeySet,
  first: number,
  second: number,
): void {
  if (first === second) return;
  const low = Math.min(first, second);
  const high = Math.max(first, second);
  if (seen.add(low, high)) edges.push(low, high);
}

function topologyFacetNodes(
  topology: Viewport3DTopologyFacets,
  facet: number,
): readonly number[] | null {
  if (
    topology.facetNodes &&
    topology.facetOffsets &&
    topology.facetTypes &&
    topology.facetOffsets.length === topology.facetTypes.length + 1 &&
    facet >= 0 &&
    facet < topology.facetTypes.length
  ) {
    const start = topology.facetOffsets[facet] ?? 0;
    const end = topology.facetOffsets[facet + 1] ?? start;
    return Array.from(topology.facetNodes.subarray(start, end));
  }
  const start = facet * 3;
  if (start + 2 >= topology.boundaryFaces.length) return null;
  return Array.from(topology.boundaryFaces.subarray(start, start + 3));
}

function resolveNumericEdgeKeyBase(indices: Uint32Array): number | null {
  let maxIndex = 0;
  for (let index = 0; index < indices.length; index += 1) {
    const nodeIndex = indices[index] ?? 0;
    if (nodeIndex > maxIndex) {
      maxIndex = nodeIndex;
    }
  }

  const keyBase = maxIndex + 1;
  return keyBase * keyBase <= Number.MAX_SAFE_INTEGER ? keyBase : null;
}

function appendTetraEdgeByNumericKey(
  edges: number[],
  seen: Set<number>,
  keyBase: number,
  first: number,
  second: number,
): void {
  if (first === second) return;
  const a = Math.min(first, second);
  const b = Math.max(first, second);
  const key = a * keyBase + b;
  if (seen.has(key)) return;
  seen.add(key);
  edges.push(a, b);
}

function appendTetraEdgeByStringKey(
  edges: number[],
  seen: Set<string>,
  first: number,
  second: number,
): void {
  if (first === second) return;
  const a = Math.min(first, second);
  const b = Math.max(first, second);
  const key = `${a}:${b}`;
  if (seen.has(key)) return;
  seen.add(key);
  edges.push(a, b);
}

function appendSurfaceEdge(
  edges: Uint32Array,
  seen: EdgeKeySet,
  edgeCount: number,
  first: number,
  second: number,
): number {
  if (first === second) return edgeCount;
  const minVal = first < second ? first : second;
  const maxVal = first > second ? first : second;
  if (!seen.add(minVal, maxVal)) return edgeCount;
  edges[edgeCount] = minVal;
  edges[edgeCount + 1] = maxVal;
  return edgeCount + 2;
}

function isValidIndex(value: number | undefined): value is number {
  return value !== undefined && Number.isInteger(value) && value >= 0;
}

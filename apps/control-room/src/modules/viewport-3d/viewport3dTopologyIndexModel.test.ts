import { describe, expect, it } from "vitest";

import type { DecodedTopology } from "@/kernel/api/codecs";

import {
  buildPartSurfaceIndices,
  buildViewport3DTopologyIndexBundle,
  quadraticSurfaceIndices,
  quadraticWireIndices,
  transferablesForTopologyIndexBundle,
  type Viewport3DTopologyIndexPartInput,
} from "./viewport3dTopologyIndexModel";
import {
  cornerTriangle,
  quadraticDisplayColors,
  quadraticDisplayTopology,
  quadraticFallbackFacet,
  warpQuadraticEdges,
} from "./viewport3dQuadraticDisplay";

function topologyFixture(): DecodedTopology {
  return {
    boundaryFaceCount: 2,
    boundaryFaces: new Uint32Array([0, 1, 2, 1, 2, 3]),
    boundaryMarkers: new Uint32Array(),
    elementCount: 1,
    elementMarkers: new Uint32Array([1]),
    indices: new Uint32Array([0, 1, 2, 3]),
    nodeCount: 4,
    positions: new Float64Array([
      0, 0, 0,
      1, 0, 0,
      0, 1, 0,
      0, 0, 1,
    ]),
  };
}

describe("quadratic geometry at the rendering boundary", () => {
  const edges = Uint32Array.of(0, 1, 0, 2, 0, 3, 1, 2, 1, 3, 2, 3);
  const geometry = {
    edges,
    pointsM: Float64Array.of(
      0.5, 0, -0.125, 0, 0.5, 0, 0, 0, 0.5, 0.5, 0.5, 0, 0.5, 0, 0.5, 0, 0.5, 0.5,
    ),
  };

  it("uses the same curved edge for opposite face orientations and hides the display diagonals", () => {
    const source = Uint32Array.of(0, 1, 2, 1, 0, 3);
    const triangles = quadraticSurfaceIndices(source, 4, edges);
    expect([...triangles.slice(0, 12)]).toEqual([0, 4, 5, 4, 1, 7, 5, 7, 2, 4, 7, 5]);
    expect([...triangles.slice(12, 15)]).toEqual([1, 4, 8]);
    expect([...quadraticWireIndices(Uint32Array.of(1, 0), 4, edges)]).toEqual([1, 4, 4, 0]);
    expect([...source]).toEqual([0, 1, 2, 1, 0, 3]);
    expect(() => quadraticSurfaceIndices(Uint32Array.of(0, 1, 4), 4, edges)).toThrow(/missing geometry edge/i);
  });

  it("keeps solver node membership and maps each displayed hit to the original owner", () => {
    const topology = topologyFixture();
    const part = {
      id: "ni", boundary_face_count: 2, boundary_face_start: 0,
      node_start: 0, node_count: 4, element_start: 0, element_count: 1,
    };
    const source = {
      quadraticGeometry: geometry, nodeCount: 4, positions: Float32Array.from(topology.positions),
      meshGenerationId: "test", meshRevision: 1, meshTopologyHash: "quadratic",
      airboxParts: [], fallbackSurfaceIndices: topology.boundaryFaces,
      sectionCells: {
        indices: topology.indices, elementMarkers: topology.elementMarkers,
        facetNodes: Uint32Array.of(3, 1, 2, 1, 0, 2),
      },
      fallbackSurfaceEdgeIndices: null, fallbackVolumeEdgeIndices: Uint32Array.of(0, 1),
      fallbackSurfaceNodeIndices: Uint32Array.of(0, 1, 2, 3),
      magneticParts: [{
        part, fullNodeSelection: {}, surfaceIndices: topology.boundaryFaces,
        surfaceTriangleFacetIndices: Uint32Array.of(8, 17),
        surfaceTriangleGlobalCellOrdinals: BigUint64Array.of(BigInt(1), BigInt("9007199254740995")),
        edgeIndices: Uint32Array.of(1, 0), volumeEdgeIndices: null,
        surfaceNodeIndices: Uint32Array.of(0, 1, 2, 3), surfaceNodeSelection: null,
      }],
    };
    const view = quadraticDisplayTopology(source)!;
    expect(quadraticDisplayTopology(source)).toBe(view);
    expect(quadraticDisplayTopology({ ...source })).not.toBe(view);
    expect(view.nodeCount).toBe(4);
    expect(view.positions).toHaveLength(30);
    expect(view.positions[14]).toBe(-0.125);
    expect(view.fallbackSurfaceIndices).toHaveLength(24);
    expect(quadraticFallbackFacet(source, 1)).toBe(1);
    expect(quadraticFallbackFacet(source, 6)).toBe(0);
    expect(quadraticFallbackFacet(source, 8)).toBeNull();
    expect(view.magneticParts[0].surfaceIndices).toBe(view.fallbackSurfaceIndices);
    expect(view.magneticParts[0].surfaceNodeIndices).toHaveLength(4);
    expect(view.magneticParts[0].edgeIndices).toHaveLength(4);
    for (let hit = 4; hit < 8; hit++) {
      const row = cornerTriangle(view, hit)!;
      expect(view.magneticParts[0].surfaceTriangleFacetIndices![row]).toBe(17);
      expect(view.magneticParts[0].surfaceTriangleGlobalCellOrdinals![row]).toBe(BigInt("9007199254740995"));
    }
    const warped = view.positions.slice();
    warped[2] += 1;
    expect(warpQuadraticEdges(view, warped)[14]).toBe(0.375);
    expect(view.positions[14]).toBe(-0.125);
    const linear = { ...source, quadraticGeometry: undefined };
    expect(quadraticDisplayTopology(linear)).toBe(linear);
    expect(cornerTriangle(linear, 7)).toBe(7);
  });

  it("interpolates field components before phase and does not mix face-local values", () => {
    const topology = { nodeCount: 4, quadraticGeometry: geometry };
    const source = {
      colors: new Float32Array(0), range: { min: -1, max: 1 },
      complexRealValues: Float32Array.of(-1, 0, 0, -1, 0, 0, 0, 0, 0, 0, 0, 0),
      complexImagValues: Float32Array.of(0.1, 0, 0, -0.1, 0, 0, 0, 0, 0, 0, 0, 0),
      scalarValues: Float32Array.of(2, 4, 8, 16),
    };
    const display = quadraticDisplayColors(topology, source)!;
    expect(display.complexRealValues![12]).toBe(-1);
    expect(display.complexImagValues![12]).toBe(0);
    expect(display.scalarValues![4]).toBe(3);
    expect(source.scalarValues).toHaveLength(4);
    expect(quadraticDisplayColors(topology, source)!.scalarValues).toBe(display.scalarValues);
    const faceLocal = quadraticDisplayColors(topology, {
      colors: new Float32Array(0), range: source.range,
      scalarValues: Float32Array.of(9, 9, 9, -1, -1, -1),
    }, 6)!;
    expect([...faceLocal.scalarValues!]).toEqual([...Array(12).fill(9), ...Array(12).fill(-1)]);
    expect(() => quadraticDisplayColors(topology, source, 6)).toThrow(/face-local/);
  });
});

describe("viewport3dTopologyIndexModel", () => {
  it("builds one derived topology index bundle for full topology and parts", () => {
    const magneticPart: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 1,
      boundary_face_start: 0,
      id: "magnet",
      node_count: 4,
      node_start: 0,
    };
    const supplementalPart: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 1,
      boundary_face_indices: [1],
      boundary_face_start: 1,
      id: "magnet-interface",
      surface_faces: [[3, 2, 1]],
    };
    const airboxPart: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 1,
      boundary_face_start: 1,
      id: "airbox",
      surface_node_indices: [0, 3],
    };

    const bundle = buildViewport3DTopologyIndexBundle({
      airboxParts: [airboxPart],
      magneticParts: [magneticPart],
      magneticSurfacePartsByPartId: new Map([["magnet", [supplementalPart]]]),
      topology: topologyFixture(),
    });

    expect(Array.from(bundle.fallbackSurfaceIndices)).toEqual([
      0, 2, 1,
      0, 1, 3,
      0, 3, 2,
      1, 2, 3,
    ]);
    expect(Array.from(bundle.fallbackVolumeEdgeIndices)).toEqual([
      0, 1,
      0, 2,
      0, 3,
      1, 2,
      1, 3,
      2, 3,
    ]);
    expect(Array.from(bundle.fallbackSurfaceEdgeIndices ?? [])).toEqual([
      0, 2,
      1, 2,
      0, 1,
      1, 3,
      0, 3,
      2, 3,
    ]);
    expect(Array.from(bundle.fallbackSurfaceNodeIndices)).toEqual([0, 1, 2, 3]);
    expect(Array.from(bundle.magneticPartsById.get("magnet")?.surfaceIndices ?? []))
      .toEqual([
        0, 1, 2,
        3, 2, 1,
      ]);
    expect(Array.from(bundle.magneticPartsById.get("magnet")?.edgeIndices ?? []))
      .toEqual([
        0, 1,
        1, 2,
        0, 2,
        2, 3,
        1, 3,
      ]);
    expect(
      Array.from(bundle.magneticPartsById.get("magnet")?.surfaceNodeIndices ?? []),
    ).toEqual([0, 1, 2, 3]);
    expect(Array.from(bundle.airboxPartsById.get("airbox")?.surfaceIndices ?? []))
      .toEqual([1, 2, 3]);
    expect(
      Array.from(bundle.airboxPartsById.get("airbox")?.surfaceNodeIndices ?? []),
    ).toEqual([0, 3]);
    expect(bundle.airboxPartsById.get("airbox")?.surfaceNodeSelection).toEqual({
      nodeIndices: [0, 3],
    });
  });

  it("builds mixed tet, prism, and pyramid surfaces and edges from canonical CSR", () => {
    const topology: DecodedTopology = {
      boundaryFaceCount: 2,
      boundaryFaces: new Uint32Array([7, 8, 11, 7, 8, 9, 10, 11]),
      boundaryMarkers: new Uint32Array([1, 2]),
      cellCount: 3,
      cellMarkers: new Uint32Array([1, 1, 2]),
      cellNodes: new Uint32Array([
        0, 1, 2, 3,
        0, 1, 2, 4, 5, 6,
        7, 8, 9, 10, 11,
      ]),
      cellOffsets: new Uint32Array([0, 4, 10, 15]),
      cellTypes: new Uint32Array([1, 2, 3]),
      elementCount: 3,
      elementMarkers: new Uint32Array([1, 1, 2]),
      facetCount: 2,
      facetMarkers: new Uint32Array([1, 2]),
      facetNodes: new Uint32Array([7, 8, 11, 7, 8, 9, 10]),
      facetOffsets: new Uint32Array([0, 3, 7]),
      facetRoles: new Uint32Array([1, 1]),
      facetTypes: new Uint32Array([1, 2]),
      formatVersion: 2,
      indices: new Uint32Array([
        0, 1, 2, 3,
        0, 1, 2, 4, 5, 6,
        7, 8, 9, 10, 11,
      ]),
      nodeCount: 12,
      positions: new Float64Array(36),
    };
    const prismPart: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 0,
      boundary_face_start: 0,
      element_count: 1,
      element_start: 1,
      id: "prism",
    };
    const pyramidSurface: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 2,
      boundary_face_start: 0,
      id: "pyramid-surface",
    };

    const bundle = buildViewport3DTopologyIndexBundle({
      airboxParts: [],
      magneticParts: [prismPart, pyramidSurface],
      topology,
    });

    expect(bundle.fallbackSurfaceIndices).toHaveLength(48);
    expect(bundle.fallbackVolumeEdgeIndices).toHaveLength(40);
    expect(bundle.magneticPartsById.get("prism")?.volumeEdgeIndices).toHaveLength(18);
    expect(Array.from(bundle.magneticPartsById.get("pyramid-surface")?.surfaceIndices ?? []))
      .toEqual([7, 8, 11, 7, 8, 9, 7, 9, 10]);
    expect(Array.from(
      bundle.magneticPartsById.get("pyramid-surface")
        ?.surfaceTriangleFacetIndices ?? [],
    )).toEqual([0, 1, 1]);
    const fallbackEdges = Array.from(bundle.fallbackSurfaceEdgeIndices ?? []);
    const fallbackEdgeKeys = new Set(
      Array.from({ length: fallbackEdges.length / 2 }, (_unused, index) =>
        [fallbackEdges[index * 2], fallbackEdges[index * 2 + 1]]
          .toSorted((left, right) => (left ?? 0) - (right ?? 0))
          .join(":"),
      ),
    );
    expect(fallbackEdgeKeys.has("7:9")).toBe(false);
  });

  it("keeps prism surface faces when facet identity metadata is unavailable", () => {
    const topology: DecodedTopology = {
      boundaryFaceCount: 0,
      boundaryFaces: new Uint32Array(),
      boundaryMarkers: new Uint32Array(),
      cellCount: 1,
      cellMarkers: new Uint32Array([1]),
      cellNodes: new Uint32Array([0, 1, 2, 3, 4, 5]),
      cellOffsets: new Uint32Array([0, 6]),
      cellTypes: new Uint32Array([2]),
      elementCount: 1,
      elementMarkers: new Uint32Array([1]),
      facetCount: 0,
      facetMarkers: new Uint32Array(),
      facetNodes: new Uint32Array(),
      facetOffsets: new Uint32Array([0]),
      facetRoles: new Uint32Array(),
      facetTypes: new Uint32Array(),
      formatVersion: 2,
      indices: new Uint32Array([0, 1, 2, 3, 4, 5]),
      nodeCount: 6,
      positions: new Float64Array(18),
    };
    const prismPart: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 0,
      boundary_face_start: 0,
      element_count: 1,
      element_start: 0,
      id: "prism",
      surface_faces: [
        [0, 1, 2],
        [3, 5, 4],
        [0, 3, 4, 1],
        [1, 4, 5, 2],
        [2, 5, 3, 0],
      ],
    };

    const prepared = buildViewport3DTopologyIndexBundle({
      airboxParts: [],
      magneticParts: [prismPart],
      topology,
    }).magneticPartsById.get("prism");

    expect(prepared?.surfaceIndices).toHaveLength(24);
    expect(prepared?.surfaceNodeIndices).toEqual(
      Uint32Array.from([0, 1, 2, 3, 4, 5]),
    );
    expect(prepared?.surfaceTriangleFacetIndices).toBeNull();
  });

  it("derives exposed prism surface faces when the manifest omits surface metadata", () => {
    const topology: DecodedTopology = {
      boundaryFaceCount: 0,
      boundaryFaces: new Uint32Array(),
      boundaryMarkers: new Uint32Array(),
      cellCount: 1,
      cellMarkers: new Uint32Array([1]),
      cellNodes: new Uint32Array([0, 1, 2, 3, 4, 5]),
      cellOffsets: new Uint32Array([0, 6]),
      cellTypes: new Uint32Array([2]),
      elementCount: 1,
      elementMarkers: new Uint32Array([1]),
      facetCount: 0,
      facetMarkers: new Uint32Array(),
      facetNodes: new Uint32Array(),
      facetOffsets: new Uint32Array([0]),
      facetRoles: new Uint32Array(),
      facetTypes: new Uint32Array(),
      formatVersion: 2,
      indices: new Uint32Array([0, 1, 2, 3, 4, 5]),
      nodeCount: 6,
      positions: new Float64Array(18),
    };

    const prepared = buildViewport3DTopologyIndexBundle({
      airboxParts: [],
      magneticParts: [{
        boundary_face_count: 0,
        boundary_face_start: 0,
        element_count: 1,
        element_start: 0,
        id: "prism",
        node_count: 6,
        node_start: 0,
      }],
      topology,
    }).magneticPartsById.get("prism");

    expect(prepared?.surfaceIndices).toHaveLength(24);
    expect(prepared?.surfaceNodeIndices).toEqual(
      Uint32Array.from([0, 1, 2, 3, 4, 5]),
    );
    expect(buildPartSurfaceIndices({
      boundary_face_count: 0,
      boundary_face_start: 0,
      element_count: 1,
      element_start: 0,
      node_count: 6,
      node_start: 0,
    }, topology)).toHaveLength(24);
  });

  it("keeps surface_faces and supplemental quad picking mapped to global facets", () => {
    const topology = topologyFixture();
    const bundle = buildViewport3DTopologyIndexBundle({
      airboxParts: [],
      magneticParts: [{
        boundary_face_count: 1,
        boundary_face_indices: [10],
        boundary_face_start: 10,
        id: "production-surface",
        surface_faces: [[0, 1, 2]],
      }],
      magneticSurfacePartsByPartId: new Map([["production-surface", [{
        boundary_face_count: 1,
        boundary_face_indices: [20],
        boundary_face_start: 20,
        id: "supplemental-quad",
        surface_faces: [[0, 1, 3, 2]],
      }]]]),
      topology,
    });
    const prepared = bundle.magneticPartsById.get("production-surface");

    expect(Array.from(prepared?.surfaceTriangleFacetIndices ?? []))
      .toEqual([10, 20, 20]);
    const edges = Array.from(prepared?.edgeIndices ?? []);
    const edgeKeys = new Set(
      Array.from({ length: edges.length / 2 }, (_unused, index) =>
        [edges[index * 2], edges[index * 2 + 1]]
          .toSorted((left, right) => (left ?? 0) - (right ?? 0))
          .join(":"),
      ),
    );
    expect(edgeKeys.has("0:3")).toBe(false);
    expect(edgeKeys.has("1:3")).toBe(true);
    expect(edgeKeys.has("0:2")).toBe(true);
  });

  it("keeps colliding Tri3 and Quad4 render triangles mapped positionally", () => {
    const topology = topologyFixture();
    const bundle = buildViewport3DTopologyIndexBundle({
      airboxParts: [],
      magneticParts: [{
        boundary_face_count: 1,
        boundary_face_indices: [4],
        boundary_face_start: 4,
        id: "tri",
        surface_faces: [[0, 1, 2]],
      }],
      magneticSurfacePartsByPartId: new Map([["tri", [{
        boundary_face_count: 1,
        boundary_face_indices: [9],
        boundary_face_start: 9,
        id: "quad",
        surface_faces: [[0, 1, 2, 3]],
      }]]]),
      topology,
    });
    const prepared = bundle.magneticPartsById.get("tri");

    expect(Array.from(prepared?.surfaceIndices ?? []))
      .toEqual([0, 1, 2, 0, 1, 2, 0, 2, 3]);
    expect(Array.from(prepared?.surfaceTriangleFacetIndices ?? []))
      .toEqual([4, 9, 9]);
  });

  it("maps prism, pyramid, and tet surface triangles to exact canonical cells", () => {
    const topology: DecodedTopology = {
      boundaryFaceCount: 0,
      boundaryFaces: new Uint32Array(),
      boundaryMarkers: new Uint32Array(),
      cellCount: 5,
      cellMarkers: new Uint32Array(5),
      cellGlobalOrdinals: new BigUint64Array([
        BigInt(100),
        BigInt(101),
        BigInt("9007199254740993"),
        BigInt("9007199254740995"),
        BigInt("18446744073709551615"),
      ]),
      cellNodes: new Uint32Array([
        20, 21, 22, 23,
        24, 25, 26, 27,
        0, 1, 2, 3, 4, 5,
        0, 1, 4, 3, 6,
        7, 8, 9, 10,
      ]),
      cellOffsets: new Uint32Array([0, 4, 8, 14, 19, 23]),
      cellTypes: new Uint32Array([1, 1, 2, 3, 1]),
      elementCount: 5,
      elementMarkers: new Uint32Array(5),
      indices: new Uint32Array(),
      nodeCount: 28,
      positions: new Float64Array(84),
    };
    const prismPart: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 1,
      boundary_face_indices: [40],
      boundary_face_start: 40,
      element_count: 1,
      element_start: 2,
      id: "prism",
      surface_faces: [[0, 1, 2]],
    };
    const prismInterface: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 1,
      boundary_face_indices: [41],
      boundary_face_start: 41,
      id: "prism-interface",
      surface_faces: [[0, 3, 4, 1]],
    };
    const pyramidPart: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 1,
      boundary_face_indices: [42],
      boundary_face_start: 42,
      element_count: 1,
      element_start: 3,
      id: "pyramid",
      surface_faces: [[0, 1, 6]],
    };
    const tetPart: Viewport3DTopologyIndexPartInput = {
      boundary_face_count: 1,
      boundary_face_indices: [43],
      boundary_face_start: 43,
      element_count: 1,
      element_start: 4,
      id: "tet",
      surface_faces: [[7, 8, 9]],
    };
    const originalCellNodes = Array.from(topology.cellNodes ?? []);
    const originalCellOffsets = Array.from(topology.cellOffsets ?? []);
    const originalCellTypes = Array.from(topology.cellTypes ?? []);

    const bundle = buildViewport3DTopologyIndexBundle({
      airboxParts: [pyramidPart, tetPart],
      magneticParts: [prismPart],
      magneticSurfacePartsByPartId: new Map([
        ["prism", [prismInterface]],
      ]),
      topology,
    });

    const prism = bundle.magneticPartsById.get("prism");
    expect(Array.from(prism?.surfaceTriangleGlobalCellOrdinals ?? [])).toEqual([
      BigInt("9007199254740993"),
      BigInt("9007199254740993"),
      BigInt("9007199254740993"),
    ]);
    expect(Array.from(prism?.surfaceTriangleCellTypes ?? [])).toEqual([2, 2, 2]);
    expect(Array.from(
      bundle.airboxPartsById.get("pyramid")
        ?.surfaceTriangleGlobalCellOrdinals ?? [],
    )).toEqual([BigInt("9007199254740995")]);
    expect(Array.from(
      bundle.airboxPartsById.get("pyramid")?.surfaceTriangleCellTypes ?? [],
    )).toEqual([3]);
    expect(Array.from(
      bundle.airboxPartsById.get("tet")
        ?.surfaceTriangleGlobalCellOrdinals ?? [],
    )).toEqual([BigInt("18446744073709551615")]);
    expect(Array.from(
      bundle.airboxPartsById.get("tet")?.surfaceTriangleCellTypes ?? [],
    )).toEqual([1]);
    expect(Array.from(topology.cellNodes ?? [])).toEqual(originalCellNodes);
    expect(Array.from(topology.cellOffsets ?? [])).toEqual(originalCellOffsets);
    expect(Array.from(topology.cellTypes ?? [])).toEqual(originalCellTypes);

    const transferables = transferablesForTopologyIndexBundle(bundle);
    expect(transferables).toContain(
      prism?.surfaceTriangleGlobalCellOrdinals?.buffer,
    );
    expect(transferables).toContain(prism?.surfaceTriangleCellTypes?.buffer);
  });

  it("fails closed when a rendered face has ambiguous canonical owners", () => {
    const topology: DecodedTopology = {
      boundaryFaceCount: 0,
      boundaryFaces: new Uint32Array(),
      boundaryMarkers: new Uint32Array(),
      cellCount: 2,
      cellMarkers: new Uint32Array(2),
      cellNodes: new Uint32Array([0, 1, 2, 3, 0, 1, 2, 4]),
      cellOffsets: new Uint32Array([0, 4, 8]),
      cellTypes: new Uint32Array([1, 1]),
      elementCount: 2,
      elementMarkers: new Uint32Array(2),
      indices: new Uint32Array(),
      nodeCount: 5,
      positions: new Float64Array(15),
    };
    const bundle = buildViewport3DTopologyIndexBundle({
      airboxParts: [],
      magneticParts: [{
        boundary_face_count: 1,
        boundary_face_indices: [8],
        boundary_face_start: 8,
        element_count: 2,
        element_start: 0,
        id: "ambiguous",
        surface_faces: [[0, 1, 2]],
      }],
      topology,
    });
    const prepared = bundle.magneticPartsById.get("ambiguous");

    expect(Array.from(
      prepared?.surfaceTriangleGlobalCellOrdinals ?? [],
    )).toEqual([BigInt(0)]);
    expect(Array.from(prepared?.surfaceTriangleCellTypes ?? [])).toEqual([0]);
  });

  it("deduplicates rotated and reversed semantic quads before triangulation", () => {
    const topology: DecodedTopology = {
      boundaryFaceCount: 0,
      boundaryFaces: new Uint32Array(),
      boundaryMarkers: new Uint32Array(),
      cellCount: 1,
      cellGlobalOrdinals: new BigUint64Array([BigInt("9007199254740993")]),
      cellMarkers: new Uint32Array([1]),
      cellNodes: new Uint32Array([0, 1, 2, 3, 4]),
      cellOffsets: new Uint32Array([0, 5]),
      cellTypes: new Uint32Array([3]),
      elementCount: 1,
      elementMarkers: new Uint32Array([1]),
      indices: new Uint32Array(),
      nodeCount: 5,
      positions: new Float64Array(15),
    };
    const bundle = buildViewport3DTopologyIndexBundle({
      airboxParts: [],
      magneticParts: [{
        boundary_face_count: 1,
        boundary_face_indices: [40],
        boundary_face_start: 40,
        element_count: 1,
        element_start: 0,
        id: "pyramid",
        surface_faces: [[0, 3, 2, 1]],
      }],
      magneticSurfacePartsByPartId: new Map([["pyramid", [{
        boundary_face_count: 2,
        boundary_face_indices: [41, 42],
        boundary_face_start: 41,
        id: "duplicates",
        surface_faces: [[2, 1, 0, 3], [1, 2, 3, 0]],
      }]]]),
      topology,
    });
    const prepared = bundle.magneticPartsById.get("pyramid");

    expect(Array.from(prepared?.surfaceIndices ?? [])).toEqual([
      0, 3, 2,
      0, 2, 1,
    ]);
    expect(Array.from(prepared?.surfaceTriangleFacetIndices ?? [])).toEqual([40, 40]);
    expect(Array.from(prepared?.surfaceTriangleGlobalCellOrdinals ?? [])).toEqual([
      BigInt("9007199254740993"),
      BigInt("9007199254740993"),
    ]);
  });

  it("orients extracted boundary faces consistently outward even for negatively oriented tetrahedra", () => {
    const positions = new Float64Array([
      0, 0, 0, // 0
      1, 0, 0, // 1
      0, 1, 0, // 2
      0, 0, 1, // 3 (tet 0: positive Jacobian)
      1, 1, 0, // 4
      1, 0, 1, // 5
      0, 1, 1, // 6
    ]);
    // Tet 0 has positive orientation (0,1,2,3); Tet 1 has inverted orientation (4,1,2,5)
    const topology: DecodedTopology = {
      boundaryFaceCount: 0,
      boundaryFaces: new Uint32Array(),
      boundaryMarkers: new Uint32Array(),
      cellCount: 2,
      cellMarkers: new Uint32Array([1, 1]),
      cellNodes: new Uint32Array([
        0, 1, 2, 3,
        4, 1, 2, 5,
      ]),
      cellOffsets: new Uint32Array([0, 4, 8]),
      cellTypes: new Uint32Array([1, 1]),
      elementCount: 2,
      elementMarkers: new Uint32Array([1, 1]),
      indices: new Uint32Array([0, 1, 2, 3, 4, 1, 2, 5]),
      nodeCount: 7,
      positions,
    };

    const bundle = buildViewport3DTopologyIndexBundle({
      airboxParts: [],
      magneticParts: [],
      topology,
    });
    const indices = bundle.fallbackSurfaceIndices;
    expect(indices.length).toBe(24); // 8 boundary faces of 2 disjoint-face tets -> 8 triangles

    // Every triangle on z = 0 plane (faces [0,1,2] and [4,1,2]) must point strictly -Z (outward)
    let bottomFaceCount = 0;
    for (let t = 0; t < indices.length; t += 3) {
      const a = indices[t]!;
      const b = indices[t + 1]!;
      const c = indices[t + 2]!;
      const za = positions[a * 3 + 2]!;
      const zb = positions[b * 3 + 2]!;
      const zc = positions[c * 3 + 2]!;
      if (za === 0 && zb === 0 && zc === 0) {
        bottomFaceCount += 1;
        const e1x = positions[b * 3]! - positions[a * 3]!;
        const e1y = positions[b * 3 + 1]! - positions[a * 3 + 1]!;
        const e2x = positions[c * 3]! - positions[a * 3]!;
        const e2y = positions[c * 3 + 1]! - positions[a * 3 + 1]!;
        const nz = e1x * e2y - e1y * e2x;
        expect(nz).toBeLessThan(0);
      }
    }
    expect(bottomFaceCount).toBe(2);
  });
});

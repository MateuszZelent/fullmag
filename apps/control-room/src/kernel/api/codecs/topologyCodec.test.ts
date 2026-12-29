import { describe, expect, it } from "vitest";

import {
  decodeTopology,
  decodeTopologyHeader,
  decodeTopologySections,
  type TopologySections,
  expectedTopologyByteLength,
  topologyByteLayout,
} from "./topologyCodec";
import { makeQuadraticBuffer } from "./topologyCodec.testFixtures";

const FMMT_V2_HEADER_LEN = 64;

function alignToEight(value: number): number {
  return Math.ceil(value / 8) * 8;
}

function makeTopologyBuffer(): ArrayBuffer {
  const nodeCount = 4;
  const elementCount = 1;
  const boundaryFaceCount = 1;
  const markerCount = 1;
  const byteLength =
    32 +
    nodeCount * 3 * Float64Array.BYTES_PER_ELEMENT +
    elementCount * 4 * Uint32Array.BYTES_PER_ELEMENT +
    boundaryFaceCount * 3 * Uint32Array.BYTES_PER_ELEMENT +
    markerCount * Uint32Array.BYTES_PER_ELEMENT +
    markerCount * Uint32Array.BYTES_PER_ELEMENT;
  const buffer = new ArrayBuffer(byteLength);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMMT"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 1);
  view.setUint8(5, 1);
  view.setUint32(8, nodeCount, true);
  view.setUint32(12, elementCount, true);
  view.setUint32(16, boundaryFaceCount, true);
  view.setUint32(20, markerCount, true);
  view.setUint32(24, markerCount, true);

  let offset = 32;
  new Float64Array(buffer, offset, nodeCount * 3).set([
    0, 0, 0,
    1, 0, 0,
    0, 1, 0,
    0, 0, 1,
  ]);
  offset += nodeCount * 3 * Float64Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 4).set([0, 1, 2, 3]);
  offset += 4 * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 3).set([0, 1, 2]);
  offset += 3 * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 1).set([10]);
  offset += Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 1).set([20]);
  return buffer;
}

function makeMixedTopologyBuffer({
  cellGlobalOrdinals = [],
  facetGlobalOrdinals = [],
}: {
  cellGlobalOrdinals?: readonly bigint[];
  facetGlobalOrdinals?: readonly bigint[];
} = {}): ArrayBuffer {
  const positions = [
    0, 0, 0,
    1, 0, 0,
    0, 1, 0,
    0, 0, 1,
    1, 0, 1,
    0, 1, 1,
    1, 1, 1,
    1, 1, 0,
  ];
  const cellTypes = [1, 2, 3, 4];
  const cellOffsets = [0, 4, 10, 15, 23];
  const cellNodes = [
    0, 1, 2, 3,
    0, 1, 2, 4, 5, 6,
    0, 1, 7, 2, 6,
    0, 1, 7, 2, 3, 4, 6, 5,
  ];
  const facetTypes = [1, 2];
  const facetRoles = [1, 2];
  const facetOffsets = [0, 3, 7];
  const facetNodes = [0, 1, 2, 0, 1, 4, 3];
  const cellMarkers = [10, 11, 12, 13];
  const facetMarkers = [20, 21];

  let offset = FMMT_V2_HEADER_LEN;
  const positionsOffset = offset;
  offset = alignToEight(offset + positions.length * 8);
  const cellTypesOffset = offset;
  offset = alignToEight(offset + cellTypes.length * 4);
  const cellOffsetsOffset = offset;
  offset = alignToEight(offset + cellOffsets.length * 4);
  const cellNodesOffset = offset;
  offset = alignToEight(offset + cellNodes.length * 4);
  const facetTypesOffset = offset;
  offset = alignToEight(offset + facetTypes.length * 4);
  const facetRolesOffset = offset;
  offset = alignToEight(offset + facetRoles.length * 4);
  const facetOffsetsOffset = offset;
  offset = alignToEight(offset + facetOffsets.length * 4);
  const facetNodesOffset = offset;
  offset = alignToEight(offset + facetNodes.length * 4);
  const cellMarkersOffset = offset;
  offset = alignToEight(offset + cellMarkers.length * 4);
  const facetMarkersOffset = offset;
  offset = alignToEight(offset + facetMarkers.length * 4);
  const cellGlobalOrdinalsOffset = offset;
  offset = alignToEight(offset + cellGlobalOrdinals.length * 8);
  const facetGlobalOrdinalsOffset = offset;
  const byteLength = facetGlobalOrdinalsOffset + facetGlobalOrdinals.length * 8;

  const buffer = new ArrayBuffer(byteLength);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMMT"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 2);
  view.setUint8(5, 1);
  view.setUint32(8, positions.length / 3, true);
  view.setUint32(12, cellTypes.length, true);
  view.setUint32(16, facetTypes.length, true);
  view.setUint32(20, cellNodes.length, true);
  view.setUint32(24, facetNodes.length, true);
  view.setUint32(28, cellMarkers.length, true);
  view.setUint32(32, facetMarkers.length, true);
  view.setUint32(36, FMMT_V2_HEADER_LEN, true);
  view.setUint32(40, cellGlobalOrdinals.length, true);
  view.setUint32(44, facetGlobalOrdinals.length, true);

  new Float64Array(buffer, positionsOffset, positions.length).set(positions);
  new Uint32Array(buffer, cellTypesOffset, cellTypes.length).set(cellTypes);
  new Uint32Array(buffer, cellOffsetsOffset, cellOffsets.length).set(cellOffsets);
  new Uint32Array(buffer, cellNodesOffset, cellNodes.length).set(cellNodes);
  new Uint32Array(buffer, facetTypesOffset, facetTypes.length).set(facetTypes);
  new Uint32Array(buffer, facetRolesOffset, facetRoles.length).set(facetRoles);
  new Uint32Array(buffer, facetOffsetsOffset, facetOffsets.length).set(facetOffsets);
  new Uint32Array(buffer, facetNodesOffset, facetNodes.length).set(facetNodes);
  new Uint32Array(buffer, cellMarkersOffset, cellMarkers.length).set(cellMarkers);
  new Uint32Array(buffer, facetMarkersOffset, facetMarkers.length).set(facetMarkers);
  new BigUint64Array(
    buffer,
    cellGlobalOrdinalsOffset,
    cellGlobalOrdinals.length,
  ).set(cellGlobalOrdinals);
  new BigUint64Array(
    buffer,
    facetGlobalOrdinalsOffset,
    facetGlobalOrdinals.length,
  ).set(facetGlobalOrdinals);
  return buffer;
}

describe("FMMT v3", () => {
  it("keeps FMVP corner numbering, markers and exact owners on both body and Range reads", () => {
    const body = makeQuadraticBuffer();
    const header = decodeTopologyHeader(body.slice(0, 64));
    const layout = topologyByteLayout(header);
    expect(header.version).toBe(3);
    expect(layout.expectedByteLength).toBe(456);
    expect(layout.geometryEdges).toEqual({ start: 264, end: 311 });
    expect(layout.geometryPointsM).toEqual({ start: 312, end: 455 });
    const data = decodeTopology(body);
    expect(data.nodeCount).toBe(4);
    expect(data.positions).toHaveLength(12);
    expect(data.facetMarkers).toEqual(Uint32Array.of(20));
    expect(data.cellMarkers).toEqual(Uint32Array.of(10));
    expect(data.cellGlobalOrdinals![0]).toBe(BigInt("18446744073709551615"));
    expect(data.facetGlobalOrdinals![0]).toBe(BigInt("9007199254740995"));
    expect(data.quadraticGeometry!.pointsM[2]).toBe(-0.125);
    const sections = {
      ...data,
      quadraticGeometry: {
        edges: new Uint32Array(body.slice(264, 312)),
        pointsM: new Float64Array(body.slice(312)),
      },
    } as TopologySections;
    expect(decodeTopologySections(header, sections)).toEqual(data);
    expect(() => decodeTopologySections(header, {
      ...sections, quadraticGeometry: undefined,
    })).toThrow(/missing.*geometry/i);
    expect(() => decodeTopologySections(header, {
      ...sections, quadraticGeometry: { ...sections.quadraticGeometry!, pointsM: new Float64Array(0) },
    })).toThrow(/point per geometry edge/i);
    expect(decodeTopology(makeTopologyBuffer()).quadraticGeometry).toBeUndefined();
    expect(decodeTopology(makeMixedTopologyBuffer()).quadraticGeometry).toBeUndefined();
  });

  it("requires a real Tet4 face and rejects duplicate facet records in any orientation", () => {
    // Three cells around edge 3-4. All three sides of 0-1-2 exist,
    // but that triangle would cut through the cells.
    const body = makeQuadraticBuffer();
    const header = {
      ...decodeTopologyHeader(body.slice(0, 64)),
      nodeCount: 5, cellCount: 3, elementCount: 3, cellConnectivityCount: 12,
      cellMarkerCount: 3, elementMarkerCount: 3, cellGlobalOrdinalCount: 3,
      geometryEdgeCount: 10,
    };
    const positions = Float64Array.of(1,0,0, 0,1,0, -1,-1,0, 0,0,1, 0,0,-1);
    const edges = Uint32Array.of(0,1, 0,2, 0,3, 0,4, 1,2, 1,3, 1,4, 2,3, 2,4, 3,4);
    const pointsM = Float64Array.from({ length: 30 }, (_, i) => {
      const row = 2 * Math.floor(i / 3), axis = i % 3;
      return (positions[3 * edges[row] + axis] + positions[3 * edges[row + 1] + axis]) / 2;
    });
    const data: TopologySections = {
      ...(decodeTopology(body) as TopologySections),
      positions, quadraticGeometry: { edges, pointsM },
      cellTypes: Uint32Array.of(1, 1, 1), cellOffsets: Uint32Array.of(0, 4, 8, 12),
      cellNodes: Uint32Array.of(0,1,4,3, 1,2,4,3, 2,0,4,3),
      cellMarkers: Uint32Array.of(1,2,3),
      cellGlobalOrdinals: BigUint64Array.of(BigInt(11), BigInt(12), BigInt(13)),
    };
    expect(() => decodeTopologySections(header, data)).toThrow(/not a Tet4 face/);
    const face = Uint32Array.of(4, 1, 3);
    const valid = decodeTopologySections(header, { ...data, facetNodes: face });
    expect(valid.facetNodes).toEqual(face);
    expect(() => decodeTopologySections({
      ...header, facetCount: 2, boundaryFaceCount: 2, facetConnectivityCount: 6,
      facetMarkerCount: 2, boundaryMarkerCount: 2, facetGlobalOrdinalCount: 2,
    }, {
      ...data, facetNodes: Uint32Array.of(4,1,3, 3,4,1),
      facetTypes: Uint32Array.of(1,1), facetRoles: Uint32Array.of(1,1),
      facetOffsets: Uint32Array.of(0,3,6), facetMarkers: Uint32Array.of(2,7),
      facetGlobalOrdinals: BigUint64Array.of(BigInt(23), BigInt(24)),
    })).toThrow(/repeated Tri3 facet/);
  });

  it("keeps the original unpadded v2 terminal marker and the aligned variant readable", () => {
    const body = makeQuadraticBuffer().slice(0, 248);
    new DataView(body).setUint8(4, 2);
    new Uint8Array(body, 40, 12).fill(0);
    for (const length of [244, 248]) {
      const header = decodeTopologyHeader(body.slice(0, 64));
      expect(expectedTopologyByteLength(header, length)).toBe(length);
      expect(decodeTopology(body.slice(0, length)).facetMarkers).toEqual(Uint32Array.of(20));
    }
    expect(() => decodeTopology(body.slice(0, 243))).toThrow(/size mismatch/i);
  });

  it("rejects malformed, truncated and unsupported geometry", () => {
    const body = makeQuadraticBuffer();
    expect(() => decodeTopology(body.slice(0, 448))).toThrow(/size mismatch/i);
    for (const [offset, value, message] of [
      [48, 0, /geometry header/i], [48, 0xffffffff, /geometry header/i],
      [52, 1, /geometry header/i], [200, 3, /non-periodic/i],
      [268, 4, /invalid.*edge/i], [276, 1, /unsorted/i],
      [188, 2, /missing geometry edge/i],
    ] as const) {
      const bad = body.slice(0);
      new DataView(bad).setUint32(offset, value, true);
      expect(() => decodeTopology(bad)).toThrow(message);
    }
    new DataView(body).setFloat64(328, Number.NaN, true);
    expect(() => decodeTopology(body)).toThrow(/non-finite/i);
  });
});

describe("decodeTopology", () => {
  it("normalizes valid FMMT v1 tetra topology to canonical CSR", () => {
    const decoded = decodeTopology(makeTopologyBuffer());

    expect(decoded.nodeCount).toBe(4);
    expect(decoded.elementCount).toBe(1);
    expect(decoded.formatVersion).toBe(1);
    expect(Array.from(decoded.cellTypes ?? [])).toEqual([1]);
    expect(Array.from(decoded.cellOffsets ?? [])).toEqual([0, 4]);
    expect(Array.from(decoded.cellNodes ?? [])).toEqual([0, 1, 2, 3]);
    expect(Array.from(decoded.facetTypes ?? [])).toEqual([1]);
    expect(Array.from(decoded.facetRoles ?? [])).toEqual([1]);
    expect(Array.from(decoded.facetOffsets ?? [])).toEqual([0, 3]);
    expect(Array.from(decoded.facetNodes ?? [])).toEqual([0, 1, 2]);
    expect(Array.from(decoded.cellMarkers ?? [])).toEqual([10]);
    expect(Array.from(decoded.facetMarkers ?? [])).toEqual([20]);
    expect(Array.from(decoded.indices)).toEqual([0, 1, 2, 3]);
    expect(Array.from(decoded.boundaryMarkers)).toEqual([20]);
  });

  it("decodes valid mixed FMMT v2 topology and empties unsafe legacy aliases", () => {
    const decoded = decodeTopology(makeMixedTopologyBuffer());

    expect(decoded.formatVersion).toBe(2);
    expect(decoded.nodeCount).toBe(8);
    expect(decoded.cellCount).toBe(4);
    expect(decoded.facetCount).toBe(2);
    expect(Array.from(decoded.cellTypes ?? [])).toEqual([1, 2, 3, 4]);
    expect(Array.from(decoded.cellOffsets ?? [])).toEqual([0, 4, 10, 15, 23]);
    expect(Array.from(decoded.cellNodes ?? [])).toHaveLength(23);
    expect(Array.from(decoded.facetTypes ?? [])).toEqual([1, 2]);
    expect(Array.from(decoded.facetRoles ?? [])).toEqual([1, 2]);
    expect(Array.from(decoded.facetOffsets ?? [])).toEqual([0, 3, 7]);
    expect(Array.from(decoded.cellMarkers ?? [])).toEqual([10, 11, 12, 13]);
    expect(Array.from(decoded.facetMarkers ?? [])).toEqual([20, 21]);
    expect(decoded.elementCount).toBe(4);
    expect(decoded.indices).toHaveLength(0);
    expect(decoded.elementMarkers).toBe(decoded.cellMarkers);
    expect(decoded.boundaryFaceCount).toBe(2);
    expect(decoded.boundaryFaces).toHaveLength(0);
    expect(decoded.boundaryMarkers).toBe(decoded.facetMarkers);
    expect(decoded.cellGlobalOrdinals).toEqual(new BigUint64Array());
    expect(decoded.facetGlobalOrdinals).toEqual(new BigUint64Array());
  });

  it("decodes exact optional u64 global ordinals without Number precision loss", () => {
    const decoded = decodeTopology(makeMixedTopologyBuffer({
      cellGlobalOrdinals: [
        BigInt(10),
        BigInt(11),
        BigInt("9007199254740993"),
        BigInt("18446744073709551615"),
      ],
      facetGlobalOrdinals: [BigInt(20), BigInt("9007199254740995")],
    }));

    expect(decoded.cellGlobalOrdinals).toEqual(new BigUint64Array([
      BigInt(10),
      BigInt(11),
      BigInt("9007199254740993"),
      BigInt("18446744073709551615"),
    ]));
    expect(decoded.facetGlobalOrdinals).toEqual(new BigUint64Array([
      BigInt(20),
      BigInt("9007199254740995"),
    ]));
    expect(topologyByteLayout(decodeTopologyHeader(
      makeMixedTopologyBuffer({
        cellGlobalOrdinals: [BigInt(10), BigInt(11), BigInt(12), BigInt(13)],
        facetGlobalOrdinals: [BigInt(20), BigInt(21)],
      }),
    )).cellGlobalOrdinals).not.toBeNull();
  });

  it.each([
    ["neither", [], []],
    ["cell only", [BigInt(10), BigInt(11), BigInt(12), BigInt(13)], []],
    ["facet only", [], [BigInt(20), BigInt(21)]],
    [
      "both",
      [BigInt(10), BigInt(11), BigInt(12), BigInt(13)],
      [BigInt(20), BigInt(21)],
    ],
  ])("lays out %s optional global ordinal sections", (
    _variant,
    cellGlobalOrdinals,
    facetGlobalOrdinals,
  ) => {
    const buffer = makeMixedTopologyBuffer({
      cellGlobalOrdinals,
      facetGlobalOrdinals,
    });
    const layout = topologyByteLayout(decodeTopologyHeader(buffer));

    expect(layout.cellGlobalOrdinals === null).toBe(cellGlobalOrdinals.length === 0);
    expect(layout.facetGlobalOrdinals === null).toBe(facetGlobalOrdinals.length === 0);
    if (layout.cellGlobalOrdinals) {
      expect(layout.cellGlobalOrdinals.start % BigUint64Array.BYTES_PER_ELEMENT).toBe(0);
    }
    if (layout.facetGlobalOrdinals) {
      expect(layout.facetGlobalOrdinals.start % BigUint64Array.BYTES_PER_ELEMENT).toBe(0);
    }
    expect(layout.expectedByteLength).toBe(buffer.byteLength);
    expect(decodeTopology(buffer).cellGlobalOrdinals).toEqual(
      new BigUint64Array(cellGlobalOrdinals),
    );
    expect(decodeTopology(buffer).facetGlobalOrdinals).toEqual(
      new BigUint64Array(facetGlobalOrdinals),
    );
  });

  it("rejects optional ordinal counts that are neither zero nor entity counts", () => {
    const buffer = makeMixedTopologyBuffer();
    new DataView(buffer).setUint32(40, 1, true);
    expect(() => decodeTopologyHeader(buffer)).toThrow(/global ordinal counts/i);

    new DataView(buffer).setUint32(40, 0, true);
    new DataView(buffer).setUint32(44, 1, true);
    expect(() => decodeTopologyHeader(buffer)).toThrow(/global ordinal counts/i);
  });

  it("decodes FMMT header and byte layout for chunked topology reads", () => {
    const buffer = makeTopologyBuffer();
    const header = decodeTopologyHeader(buffer.slice(0, 32));
    const layout = topologyByteLayout(header);

    expect(header).toMatchObject({
      boundaryFaceCount: 1,
      boundaryMarkerCount: 1,
      elementCount: 1,
      elementMarkerCount: 1,
      nodeCount: 4,
    });
    expect(expectedTopologyByteLength(header)).toBe(buffer.byteLength);
    expect(layout.positions).toEqual({ start: 32, end: 127 });
    expect(layout.expectedByteLength).toBe(buffer.byteLength);
  });

  it("rejects topology buffers with out-of-range indices", () => {
    const buffer = makeTopologyBuffer();
    const indexOffset = 32 + 4 * 3 * Float64Array.BYTES_PER_ELEMENT;
    new Uint32Array(buffer, indexOffset, 4).set([0, 1, 2, 9]);

    expect(() => decodeTopology(buffer)).toThrow(/out of range/);
  });

  it("rejects unsupported topology payload kinds", () => {
    const buffer = makeTopologyBuffer();
    new DataView(buffer).setUint8(5, 2);

    expect(() => decodeTopology(buffer)).toThrow(/Unsupported FMMT topology kind/);
  });

  it("rejects truncated and misaligned FMMT v2 payloads", () => {
    const valid = makeMixedTopologyBuffer();
    expect(() => decodeTopology(valid.slice(0, valid.byteLength - 1))).toThrow(
      /size mismatch/,
    );

    const misaligned = valid.slice(0);
    new DataView(misaligned).setUint32(36, 63, true);
    expect(() => decodeTopology(misaligned)).toThrow(/header length.*aligned/i);
  });

  it("rejects FMMT v2 section-size overflow before allocating", () => {
    const buffer = makeMixedTopologyBuffer().slice(0, FMMT_V2_HEADER_LEN);
    new DataView(buffer).setUint32(8, 0xffff_ffff, true);

    expect(() => expectedTopologyByteLength(decodeTopologyHeader(buffer))).toThrow(
      /overflow/,
    );
  });

  it("rejects unknown FMMT v2 cell, facet, and role codes", () => {
    const cases = [
      { offset: 256, message: /cell type code/ },
      { offset: 392, message: /facet type code/ },
      { offset: 400, message: /facet role code/ },
    ];
    for (const { offset, message } of cases) {
      const buffer = makeMixedTopologyBuffer();
      new Uint32Array(buffer, offset, 1)[0] = 99;
      expect(() => decodeTopology(buffer)).toThrow(message);
    }
  });
});

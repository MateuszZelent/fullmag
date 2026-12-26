import { describe, expect, it } from "vitest";
import type { DecodedTopology } from "@/kernel/api/codecs";
import { serializeVtkExport } from "@/shared/export-3d";
import { buildFemTargetFromSelection } from "./extractViewport3DExportSource";
import { extractStudyResultPlaybackExportSource } from "./extractSavedPlaybackExportSource";
import { appendEdgeSamples } from "./quadraticFemExport";

function selection() {
  const positions = new Float64Array([0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, -1]);
  const topology: DecodedTopology = {
    formatVersion: 3, nodeCount: 5, positions,
    indices: new Uint32Array([0, 1, 2, 3, 0, 2, 1, 4]),
    elementCount: 2, elementMarkers: new Uint32Array([7, 9]),
    boundaryFaceCount: 0, boundaryFaces: new Uint32Array(), boundaryMarkers: new Uint32Array(),
    quadraticGeometry: {
      edges: new Uint32Array([0, 1, 0, 2, 0, 3, 0, 4, 1, 2, 1, 3, 1, 4, 2, 3, 2, 4]),
      pointsM: new Float64Array([
        0.500000000123, -0.125, 0, 0, 0.5, 0, 0, 0, 0.5, 0, 0, -0.5,
        0.5, 0.5, 0, 0.5, 0, 0.5, 0.5, 0, -0.5, 0, 0.5, 0.5, 0, 0.5, -0.5,
      ]),
    },
  };
  return {
    id: "shared", name: "shared", topology, nodeCount: 5,
    positionsM: Float32Array.from(positions), surfaceIndices: null,
    allowedNodes: new Uint8Array(5).fill(1), appearance: {}, field: null,
  };
}

describe("quadratic geometry export", () => {
  it("shares edge points across materials and writes true VTU Tet10 geometry in SI", () => {
    const target = buildFemTargetFromSelection(selection())!;
    expect(target.positionsM).toHaveLength(14 * 3);
    expect(target.positionsM[15]).toBe(0.500000000123);
    expect(target.positionsM[16]).toBe(-0.125);
    expect(target.surfaceIndices).toHaveLength(6 * 4 * 3);
    expect(target.surfaceIndices).toContain(5);
    expect(target.volumeCells!.cellOffsets).toEqual(new Uint32Array([0, 10, 20]));
    const xml = serializeVtkExport({ targets: [target], options: { format: "vtu" } }).text!;
    expect(xml).toContain('NumberOfPoints="14" NumberOfCells="2"');
    expect(xml).toContain('type="Float64" Name="Points"');
    expect(xml).toContain("0.500000000123 -0.125 0");
    expect(xml).toContain('Name="types" format="ascii">24 24</DataArray>');
    expect(xml).toContain('Name="material_marker" format="ascii">7 9</DataArray>');
    expect(xml).toContain("0 1 2 3 5 9 6 7 10 12 0 2 1 4 6 9 5 8 13 11");
    const binary = serializeVtkExport({
      targets: [target], options: { format: "vtu", vtkEncoding: "binary" },
    }).text!;
    const encoded = /Name="Points"[^>]+format="binary">([^<]+)/.exec(binary)![1];
    const raw = Uint8Array.from(atob(encoded), c => c.charCodeAt(0));
    const view = new DataView(raw.buffer);
    expect(view.getUint32(0, true)).toBe(14 * 3 * 8);
    expect(view.getFloat64(4 + 15 * 8, true)).toBe(0.500000000123);
  });

  it("compacts one material and interpolates complex components in its own local indexing", () => {
    const target = buildFemTargetFromSelection({
      ...selection(), elementStart: 1, elementCount: 1,
      field: {
        kind: "complex", quantityId: "mode", componentCount: 1,
        nodeIndices: [4, 2, 1, 0], realValues: [40, 20, 10, 0], imagValues: [1, 2, 3, -3],
      },
    })!;
    expect(target.nodeIndices).toEqual(new Uint32Array([0, 1, 2, 4]));
    expect(target.positionsM).toHaveLength(10 * 3);
    expect(target.surfaceIndices).toHaveLength(4 * 4 * 3);
    expect(target.volumeCells!.cellMarkers).toEqual(new Uint32Array([9]));
    expect(target.volumeCells!.cellNodes).toEqual(new Uint32Array([0, 2, 1, 3, 5, 7, 4, 6, 9, 8]));
    if (target.field?.kind !== "complex") throw new Error("Missing complex field");
    expect(target.field.realValues).toEqual(new Float64Array([0, 10, 20, 40, 5, 10, 20, 15, 25, 30]));
    expect(target.field.imagValues[4]).toBe(0);
    expect(appendEdgeSamples(new Float64Array([0, 10, 20, 40]), target.geometryEdgeVertices!, 1))
      .toEqual(target.field.realValues);
  });

  it("projects saved frame components in compact corner order", () => {
    const target = buildFemTargetFromSelection({
      ...selection(), allowedNodes: new Uint8Array([1, 1, 1, 0, 1]),
      field: {
        kind: "real", quantityId: "m", componentCount: 3,
        values: [0, 0, 1, 2, 4, 7, 0, 0, 0, 9, 9, 9, 0, 1, 2],
      },
    })!;
    if (target.field?.kind !== "real") throw new Error("Missing real field");
    expect(target.field.values).toHaveLength(30);
    expect(Array.from(target.field.values.slice(12, 15))).toEqual([1, 2, 4]);
    expect(target.volumeCells!.cellMarkers).toEqual(new Uint32Array([9]));
  });

  it("does not widen an empty range or synthesize missing field samples", () => {
    expect(buildFemTargetFromSelection({
      ...selection(), elementStart: 1, elementCount: 1, allowedNodes: new Uint8Array([1, 1, 1, 1, 0]),
    })).toBeNull();
    expect(() => buildFemTargetFromSelection({
      ...selection(), field: {
        kind: "real", quantityId: "m", componentCount: 1, nodeIndices: [1, 2], values: [1, 2],
      },
    })).toThrow(/Missing vertex/);
    const invalid = selection();
    delete invalid.topology.quadraticGeometry;
    expect(() => buildFemTargetFromSelection(invalid)).toThrow(/FMMT v3/);
  });
});

it("exports negotiated P2 samples without replacing them with vertex averages", () => {
  const { topology } = selection();
  const result = {
    project_id: "project", study_id: "study", artifact_id: "final", artifact_sha256: "a".repeat(64),
    source: { run_id: "run", task_id: "task", step_id: "relax", case_id: "default", attempt_id: "attempt", ownership_epoch: 2 },
    codec_id: "state", codec_version: "1", accepted_at: "",
    authored_relation: "authored_input_changed" as const, supports_magnetization_input: true,
  };
  const topologyFingerprint = "b".repeat(64);
  const values = Float64Array.from({ length: 30 }, (_, i) => Number(i % 3 === 0));
  values[12] = values[13] = 0.5;
  const exported = extractStudyResultPlaybackExportSource({
    result,
    descriptor: {
      ...result, domain_generation_id: "saved-domain", topology_fingerprint: topologyFingerprint,
      step: 4, time_s: 0, sample_count: 5, support_available: true,
      geometry: { kind: "fem", node_count: 5, element_count: 2 },
    },
    topology: {
      ...topology, topologyFingerprint, domainGenerationId: "saved-domain",
      cellOffsets: Uint32Array.of(0, 4, 8), cellTypes: Uint32Array.of(1, 1),
      cellNodes: topology.indices, cellMarkers: topology.elementMarkers,
    },
    support: { nodeCount: 5, bits: Uint8Array.of(15) },
    trace: {
      formatVersion: 3, dtype: "float64", quantityId: "m", nComp: 3,
      scopeKind: "bernstein_p2_midpoints_v1", scopeId: "sha256:" + "d".repeat(64),
      domainGenerationId: "saved-domain", meshTopologyHash: topologyFingerprint,
      indexing: "explicit_node_indices", nodeIndices: Uint32Array.of(0,1,2,3, 5,6,7,9,10,12),
      grid: [10,1,1], pointCount: 10, valueCount: 30, values,
    },
  });
  const target = exported.targets[0];
  if (target.kind !== "fem_mesh" || target.field?.kind !== "real") throw new Error("Missing P2 target");
  expect(target.positionsM[13]).toBe(-0.125);
  expect(target.field.values[13]).toBe(0.5);
  expect(target.volumeCells?.cellCount).toBe(1);
  expect(exported.warnings).toEqual([]);
});

import { describe, expect, it } from "vitest";

import { suggestMagnetizationAngle, type AngleScanInput } from "./localMagnetizationAngle";

function magnetizationAngleFixture(): AngleScanInput {
  return {
    partId: "bars", generationId: "g1", fieldRevision: "f1", topologyHash: "hash",
    elementStart: 0, elementCount: 1,
    positions: Float64Array.of(0,0,0, 4e-9,0,0, 0,1e-9,0, 0,0,1e-9),
    cells: { indices: Uint32Array.of(0,1,2,3) },
    field: {
      domainGenerationId: "g1", meshTopologyHash: "hash", indexing: "explicit_node_indices",
      nodeIndices: [1,3,2,0], nComp: 3, pointCount: 4, quantityId: "m",
      dtype: "float64", grid: [4,1,1], valueCount: 12,
      values: Float64Array.of(-1,0,0, 0,1,0, 0,0,1, 1,0,0),
    },
  };
}

describe("maximal neighbour angle", () => {
  it("uses explicit global indices and stages a static world-space proposal in SI", async () => {
    const proposal = await suggestMagnetizationAngle(magnetizationAngleFixture(), new AbortController().signal);
    expect(proposal.target).toEqual({ kind: "point", center: [2e-9,0,0], radius: 4e-9 });
    expect(proposal.patch).toMatchObject({
      frame: "world", hmax: 2e-9, transition: 4e-9,
      field_origin: { metric: "max_neighbor_angle", generation_id: "g1", part_id: "bars",
        field_revision: "f1", angle_rad: Math.PI, edge_length_m: 4e-9 },
    });
  });

  it.each([
    { domainGenerationId: "old" }, { meshTopologyHash: "other" },
    { indexing: "sampled_node_indices" }, { nodeIndices: [0,1,1,2] },
    { values: new Float64Array(12) }, { values: new Float64Array(12).fill(1) },
    { quantityId: "h_eff" }, { nComp: 1 },
  ])("rejects stale, incomplete and invalid magnetization %j", async (patch) => {
    const input = magnetizationAngleFixture();
    Object.assign(input.field, patch);
    await expect(suggestMagnetizationAngle(input, new AbortController().signal)).rejects.toThrow();
  });

  it("rejects mixed cells and cancels before staging an edit", async () => {
    const input = magnetizationAngleFixture();
    input.cells.cellTypes = Uint32Array.of(2);
    await expect(suggestMagnetizationAngle(input, new AbortController().signal)).rejects.toThrow("Tet4");
    const controller = new AbortController();
    controller.abort();
    await expect(suggestMagnetizationAngle(magnetizationAngleFixture(), controller.signal)).rejects.toMatchObject({ name: "AbortError" });
  });
});

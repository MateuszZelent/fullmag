import { describe, expect, it } from "vitest";
import type { DecodedTextureBlockPayload, TextureResultManifestResourceV2 } from "@/kernel/api/apiTypes";
import { hydrateLatticeSummary } from "./magneticLatticeBlocks";

type Descriptor = TextureResultManifestResourceV2["blocks"][number];
function fixture() {
  const arrays: Record<string, {shape: number[]; values: number[]}> = {
    lattice_psi4: {shape: [2, 2], values: [1, 0, 0, 1]},
    lattice_psi6: {shape: [2, 2], values: [0, 1, 1, 0]},
    lattice_edges: {shape: [1, 7], values: [0, 1, 1e-9, 0, 1e-9, 0, 0]},
    lattice_voronoi_offsets: {shape: [3], values: [0, 3, 3]},
    lattice_voronoi_vertices_m: {shape: [3, 2], values: [0, 0, 1e-9, 0, 0, 1e-9]},
    lattice_pair_r_m: {shape: [2], values: [1e-9, 2e-9]},
    lattice_pair_g: {shape: [2], values: [1, NaN]},
    lattice_k_rad_m: {shape: [1, 2], values: [0, 0]},
    lattice_structure_s: {shape: [1], values: [2]},
  };
  const descriptors: Descriptor[] = Object.entries(arrays).map(([id, a]) => ({
    block_id: id, kind: id, codec: "fmtb", dtype: "f64", shape: a.shape,
    unit: "1", byte_length: a.values.length * 8, sha256: "",
  }));
  const load = async (id: string): Promise<DecodedTextureBlockPayload> => ({
    magic: "FMTB", version: 1, dtype: "f64", shape: arrays[id].shape,
    values: Float64Array.from(arrays[id].values), byteLength: arrays[id].values.length * 8,
  });
  return {descriptors, load};
}

describe("lattice binary blocks", () => {
  it("restores polygons, bonds and explicit k without replacing missing bins", async () => {
    const {descriptors, load} = fixture();
    const result = await hydrateLatticeSummary({
      lattice_blocks_schema: "lattice_arrays.v1", site_count: 2, site_ids: ["a", "b"],
    }, descriptors, load);
    expect(result.voronoi_polygons_m).toEqual([[[0, 0], [1e-9, 0], [0, 1e-9]], []]);
    expect(result.edges).toEqual([{source_id: "a", target_id: "b", displacement_m: [1e-9, 0],
      distance_m: 1e-9, image_shift: [0, 0]}]);
    expect(result.k_vectors_rad_m).toEqual([[0, 0]]);
    expect(result.pair_g).toEqual([1, NaN]);
  });
  it("keeps unavailable bond order absent for a chain", async () => {
    const {descriptors, load} = fixture();
    const result = await hydrateLatticeSummary({
      lattice_blocks_schema: "lattice_arrays.v1", resolved_symmetry: "chain", site_count: 2, site_ids: ["a", "b"],
    }, descriptors.filter(d => d.block_id !== "lattice_psi4" && d.block_id !== "lattice_psi6"), load);
    expect(result.psi6_local).toEqual([]);
  });
  it("rejects malformed or oversized blocks before materializing them", async () => {
    const {descriptors, load} = fixture();
    const summary = {lattice_blocks_schema: "lattice_arrays.v1", site_count: 2, site_ids: ["a", "b"]};
    await expect(hydrateLatticeSummary(summary, descriptors.filter(d => d.block_id !== "lattice_psi6"), load))
      .rejects.toThrow("Missing lattice block");
    await expect(hydrateLatticeSummary(summary, descriptors.map(d => d.block_id === "lattice_edges"
      ? {...d, shape: [1000000, 7]} : d), load)).rejects.toThrow("Invalid lattice block dimensions");
    await expect(hydrateLatticeSummary(summary, descriptors, async id => ({
      ...await load(id), ...(id === "lattice_voronoi_offsets" ? {values: Float64Array.from([0, 4, 3])} : {}),
    }))).rejects.toThrow("Invalid lattice polygon offsets");
  });
});

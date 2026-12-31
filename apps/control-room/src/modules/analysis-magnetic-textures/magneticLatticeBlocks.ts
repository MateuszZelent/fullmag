import type { DecodedTextureBlockPayload, TextureResultManifestResourceV2 } from "@/kernel/api/apiTypes";

type Descriptor = TextureResultManifestResourceV2["blocks"][number];
type LoadBlock = (id: string) => Promise<DecodedTextureBlockPayload>;

/** Materialize bounded lattice arrays for the view after validating the binary dimensions. */
export async function hydrateLatticeSummary(
  summary: Readonly<Record<string, unknown>>, descriptors: readonly Descriptor[], load: LoadBlock,
): Promise<Readonly<Record<string, unknown>>> {
  if (summary.lattice_blocks_schema !== "lattice_arrays.v1") return summary;
  const ids = Array.isArray(summary.site_ids) ? summary.site_ids : [];
  const count = ids.length;
  if (count > 2000 || summary.site_count !== count) throw new Error("Invalid lattice site count.");
  const byId = new Map(descriptors.map(d => [d.block_id, d]));
  const read = async (id: string, columns: number | null, maxRows: number, required = false): Promise<number[][]> => {
    const descriptor = byId.get(id);
    if (!descriptor) {
      if (required) throw new Error(`Missing lattice block ${id}.`);
      return [];
    }
    const shape = descriptor.shape;
    if (shape.length !== (columns === null ? 1 : 2) || !Number.isSafeInteger(shape[0]) ||
        shape[0] < 0 || shape[0] > maxRows || (columns !== null && shape[1] !== columns)) {
      throw new Error(`Invalid lattice block dimensions for ${id}.`);
    }
    const block = await load(id);
    if (block.dtype !== "f64" || block.shape.length !== shape.length ||
        block.shape.some((d, i) => d !== shape[i]) || block.values.length !== shape[0] * (columns ?? 1)) {
      throw new Error(`Lattice block dimensions changed for ${id}.`);
    }
    const width = columns ?? 1;
    return Array.from({length: shape[0]}, (_, i) => Array.from(block.values.slice(i * width, (i + 1) * width)));
  };
  const hasBondOrder = count > 0 && summary.resolved_symmetry !== "chain";
  const [p4, p6, edges, offsets, vertices, r, g, k, sk] = await Promise.all([
    read("lattice_psi4", 2, count, hasBondOrder), read("lattice_psi6", 2, count, hasBondOrder),
    read("lattice_edges", 7, 16 * count), read("lattice_voronoi_offsets", null, count + 1, count > 0),
    read("lattice_voronoi_vertices_m", 2, 32 * count), read("lattice_pair_r_m", null, 32),
    read("lattice_pair_g", null, 32), read("lattice_k_rad_m", 2, 1024), read("lattice_structure_s", null, 1024),
  ]);
  if ((hasBondOrder && (p4.length !== count || p6.length !== count)) || (offsets.length && offsets.length !== count + 1) ||
      r.length !== g.length || k.length !== sk.length) throw new Error("Incomplete lattice blocks.");
  const bounds = offsets.map(row => row[0]);
  if (bounds.length && (bounds[0] !== 0 || bounds[count] !== vertices.length ||
      bounds.some((v, i) => !Number.isSafeInteger(v) || v < 0 || v > vertices.length || (i > 0 && v < bounds[i-1])))) {
    throw new Error("Invalid lattice polygon offsets.");
  }
  const graph = edges.map(([a, b, dx, dy, distance, sx, sy]) => {
    if (!Number.isSafeInteger(a) || !Number.isSafeInteger(b) || a < 0 || b < 0 || a >= count || b >= count) {
      throw new Error("Invalid lattice edge indices.");
    }
    return {source_id: ids[a], target_id: ids[b], displacement_m: [dx, dy], distance_m: distance, image_shift: [sx, sy]};
  });
  const complex = (rows: number[][]) => rows.map(([real, imag]) => ({real, imag}));
  return {...summary, psi4_local: complex(p4), psi6_local: complex(p6), edges: graph,
    voronoi_polygons_m: Array.from({length: count}, (_, i) => vertices.slice(bounds[i] ?? 0, bounds[i+1] ?? 0)),
    pair_r_m: r.map(x => x[0]), pair_g: g.map(x => x[0]), k_vectors_rad_m: k, structure_s: sk.map(x => x[0])};
}

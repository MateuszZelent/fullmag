import type { DecodedFieldVector, DecodedTopology } from "@/kernel/api/codecs";
import type { LocalMeshEdit, MeshVector } from "@/shared/domain/mesh/localRules";
import { canonicalMeshTopologyHash } from "@/shared/domain/mesh/topologyFingerprint";

export type AngleScanInput = {
  partId: string;
  generationId: string;
  fieldRevision: string;
  topologyHash: string;
  positions: Float32Array | Float64Array;
  cells: Pick<DecodedTopology, "cellOffsets" | "cellTypes" | "cellNodes" | "indices">;
  elementStart: number;
  elementCount: number;
  field: DecodedFieldVector;
};

function yieldToUI() {
  return new Promise<void>((resolve) => setTimeout(resolve, 0));
}

/** Read the existing immutable binary buffers. The optional lookup takes
 * four bytes per global node. No edge list or second field is materialized. */
export async function suggestMagnetizationAngle(input: AngleScanInput, signal: AbortSignal): Promise<LocalMeshEdit> {
  signal.throwIfAborted();
  const { field, positions, generationId, topologyHash, cells, elementStart, elementCount } = input;
  if (!generationId || !input.fieldRevision || !input.partId || generationId !== field.domainGenerationId ||
      !topologyHash || !field.meshTopologyHash ||
      canonicalMeshTopologyHash(topologyHash) !== canonicalMeshTopologyHash(field.meshTopologyHash)) {
    throw new Error("The field and mesh identities do not match. Load the current magnetization.");
  }
  if (field.quantityId !== "m" || field.nComp !== 3 || field.values.length !== field.pointCount * 3 ||
      field.sourceKind === "artifact_inspection" ||
      (field.indexing !== "full_domain" && field.indexing !== "explicit_node_indices")) {
    throw new Error("Select the complete nodal magnetization vector for this part.");
  }
  const nodeCount = positions.length / 3;
  const nodes = cells.cellNodes ?? cells.indices;
  const end = elementStart + elementCount;
  if (!Number.isSafeInteger(nodeCount) || !Number.isSafeInteger(elementStart) || elementStart < 0 ||
      !Number.isSafeInteger(elementCount) || elementCount <= 0 ||
      (cells.cellOffsets ? end >= cells.cellOffsets.length : end * 4 > nodes.length)) {
    throw new Error("No valid tetrahedron range is available for this part.");
  }

  let checkpoint = performance.now();
  let lookup: Uint32Array | null = null;
  if (field.indexing === "explicit_node_indices") {
    const ids = field.nodeIndices;
    if (!ids || ids.length !== field.pointCount) throw new Error("Missing magnetization node indices.");
    lookup = new Uint32Array(nodeCount);
    for (let i = 0; i < ids.length; i++) {
      const id = ids[i];
      if (!Number.isInteger(id) || id < 0 || id >= nodeCount || lookup[id] !== 0) {
        throw new Error("Invalid or ambiguous magnetization node index.");
      }
      lookup[id] = i + 1;
      if (i % 8192 === 0 && performance.now() - checkpoint > 6) {
        await yieldToUI();
        signal.throwIfAborted();
        checkpoint = performance.now();
      }
    }
  } else if (nodeCount !== field.pointCount) {
    throw new Error("The field does not cover the current mesh.");
  }

  let minCos = 1;
  let first = 0;
  let second = 0;
  const unit = new Float64Array(12);
  const values = field.values;
  for (let cell = elementStart; cell < end; cell++) {
    const offset = cells.cellOffsets?.[cell] ?? 4 * cell;
    if ((cells.cellTypes && cells.cellTypes[cell] !== 1) ||
        (cells.cellOffsets && cells.cellOffsets[cell + 1] !== offset + 4) || offset + 4 > nodes.length) {
      throw new Error("This suggestion requires a Tet4 part.");
    }
    for (let j = 0; j < 4; j++) {
      const id = nodes[offset + j];
      const index = lookup ? lookup[id] - 1 : id;
      if (id >= nodeCount || index < 0 || !Number.isInteger(index)) {
        throw new Error("The field is missing a node in this part.");
      }
      const x = values[index * 3], y = values[index * 3 + 1], z = values[index * 3 + 2];
      const norm = Math.hypot(x, y, z);
      if (!(norm > 0) || !Number.isFinite(norm)) throw new Error("Magnetization has undefined directions.");
      const b = j * 3;
      unit[b] = x / norm;
      unit[b + 1] = y / norm;
      unit[b + 2] = z / norm;
      for (let k = 0; k < j; k++) {
        const a = k * 3;
        const dot = unit[a] * unit[b] + unit[a + 1] * unit[b + 1] + unit[a + 2] * unit[b + 2];
        if (dot < minCos) {
          minCos = dot;
          first = nodes[offset + k];
          second = id;
        }
      }
    }
    if (cell % 512 === 0 && performance.now() - checkpoint > 6) {
      await yieldToUI();
      signal.throwIfAborted();
      checkpoint = performance.now();
    }
  }
  if (minCos >= 1 - 8 * Number.EPSILON) throw new Error("The selected part has no resolved change in direction.");
  const center: MeshVector = [0, 0, 0];
  const distance: MeshVector = [0, 0, 0];
  for (let axis = 0; axis < 3; axis++) {
    const a = positions[first * 3 + axis], b = positions[second * 3 + axis];
    center[axis] = (a + b) / 2;
    distance[axis] = b - a;
  }
  const length = Math.hypot(...distance);
  if (!Number.isFinite(length) || length <= 0) throw new Error("Cannot locate the selected edge.");
  const angle = Math.acos(Math.max(-1, minCos));
  return {
    target: { kind: "point", center, radius: length },
    patch: {
      frame: "world", hmax: length / 2, transition: length,
      name: "Magnetization · " + (angle * 180 / Math.PI).toFixed(2) + "°",
      field_origin: {
        metric: "max_neighbor_angle", generation_id: generationId, field_revision: input.fieldRevision,
        part_id: input.partId, angle_rad: angle, edge_length_m: length,
      },
    },
  };
}

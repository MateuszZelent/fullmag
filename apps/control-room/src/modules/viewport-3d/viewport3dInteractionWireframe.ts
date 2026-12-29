import type { BufferGeometry, LineSegments } from "three";

export const VIEWPORT_3D_INTERACTION_WIREFRAME_SEGMENTS = 12_000;
export const VIEWPORT_3D_INTERACTION_WIREFRAME_CELLS = 4_096;

const MATRIX_COMPONENTS = 16;

export function sampleViewport3DWireframeMatrices(
  source: Float32Array,
  target: Float32Array,
): void {
  const count = target.length / MATRIX_COMPONENTS;
  const sourceCount = source.length / MATRIX_COMPONENTS;
  for (let index = 0; index < count; index += 1) {
    const sourceOffset = sampleOrdinal(index, count, sourceCount) * MATRIX_COMPONENTS;
    target.set(source.subarray(sourceOffset, sourceOffset + MATRIX_COMPONENTS), index * MATRIX_COMPONENTS);
  }
}

function sampleOrdinal(index: number, count: number, sourceCount: number): number {
  return count === 1 ? 0 : Math.round(index * (sourceCount - 1) / (count - 1));
}

/** Uniform edge sampling keeps the moving preview spread across the whole mesh. */
export function sampleViewport3DWireframeEdges(
  indices: ArrayLike<number> | null | undefined,
  maxSegments = VIEWPORT_3D_INTERACTION_WIREFRAME_SEGMENTS,
): Uint32Array | null {
  if (!indices?.length || indices.length % 2 || !Number.isFinite(maxSegments) || maxSegments < 1) return null;
  const segmentCount = indices.length / 2;
  const count = Math.min(segmentCount, Math.floor(maxSegments));
  if (count === segmentCount && indices instanceof Uint32Array) return indices;
  const sampled = new Uint32Array(count * 2);
  for (let index = 0; index < count; index += 1) {
    const source = sampleOrdinal(index, count, segmentCount) * 2;
    sampled[index * 2] = indices[source];
    sampled[index * 2 + 1] = indices[source + 1];
  }
  return sampled;
}

/** Swap prepared geometries without rebuilding topology on camera frames. */
export function updateViewport3DInteractionWireframe(
  line: LineSegments | null,
  full: BufferGeometry,
  interaction: BufferGeometry | null,
  simplified: boolean,
): void {
  if (line) line.geometry = simplified && interaction ? interaction : full;
}

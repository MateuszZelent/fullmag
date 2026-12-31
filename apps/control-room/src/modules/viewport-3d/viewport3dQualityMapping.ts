import type {
  DecodedMeshQualityData,
  DecodedTopology,
} from "@/kernel/api/codecs";
import { memoryBudgetRegistry } from "@/kernel/performance/MemoryBudgetRegistry";
import { recordVisualizationDebugPerformanceMetric } from "@/kernel/performance/visualizationDebugPerformanceProbe";

import type { ScalarColorBuffer } from "./viewport3dFieldMapping";
import { magnitudeColorRgb } from "./viewport3dVectorColoring";
import { topologyCellAt } from "./viewport3dTopologyIndexModel";

export type MeshQualityColorMetric = "gamma" | "sicn" | "volume";

type MeshQualityColorCacheEntry = Partial<
  Record<string, ScalarColorBuffer | null>
>;

const MESH_QUALITY_COLOR_CACHE_MAX_ENTRIES_PER_QUALITY = 8;
export const MESH_QUALITY_COLOR_CACHE_MAX_BYTES_PER_QUALITY = 64 * 1024 * 1024;
const MESH_QUALITY_COLOR_CACHE_MEMORY_BUDGET_ID =
  "viewport3d.render.meshQualityColorCache";
const meshQualityColorCacheCounter = {
  byteLength: 0,
  entryCount: 0,
};

memoryBudgetRegistry.register(
  MESH_QUALITY_COLOR_CACHE_MEMORY_BUDGET_ID,
  () => ({
    byteLength: meshQualityColorCacheCounter.byteLength,
    category: "render-buffer",
    entryCount: meshQualityColorCacheCounter.entryCount,
    id: MESH_QUALITY_COLOR_CACHE_MEMORY_BUDGET_ID,
    label: "Mesh quality color cache",
    maxBytes: MESH_QUALITY_COLOR_CACHE_MAX_BYTES_PER_QUALITY,
  }),
);

const meshQualityVertexColorCache = new WeakMap<
  DecodedTopology,
  WeakMap<DecodedMeshQualityData, MeshQualityColorCacheEntry>
>();

const SUPPORTED_QUALITY_CELL_TYPES = new Set([1, 2, 3, 4]);

/** Supports per-element FMMQ quality mapping on linear mixed-cell topologies. */
export function topologySupportsFmmqQuality(
  topology: DecodedTopology | null | undefined,
  quality?: DecodedMeshQualityData | null | undefined,
): topology is DecodedTopology {
  // FMMQ currently describes corner cells; curved Jacobian quality is unavailable.
  if (!topology || topology.elementCount <= 0 || topology.formatVersion === 3 || topology.quadraticGeometry) return false;
  if (
    topology.cellTypes &&
    topology.cellTypes.some((cellType) => !SUPPORTED_QUALITY_CELL_TYPES.has(cellType))
  ) {
    return false;
  }
  if (quality && quality.elementCount !== topology.elementCount) {
    return false;
  }
  return true;
}

/** Compatibility alias for existing callers. */
export function topologySupportsTet4FmmqQuality(
  topology: DecodedTopology | null | undefined,
): topology is DecodedTopology {
  return topologySupportsFmmqQuality(topology);
}

export function buildMeshQualityVertexColors(
  topology: DecodedTopology | null | undefined,
  quality: DecodedMeshQualityData | null | undefined,
  metric: MeshQualityColorMetric,
  palette = "viridis",
): ScalarColorBuffer | null {
  if (!topologySupportsFmmqQuality(topology, quality) || !quality) return null;

  const cacheKey = `${metric}:${palette}`;
  const cached = cachedMeshQualityVertexColors(topology, quality, cacheKey);
  if (cached !== undefined) {
    recordVisualizationDebugPerformanceMetric("cacheHits");
    return cached;
  }
  recordVisualizationDebugPerformanceMetric("cacheMisses");

  if (quality.elementCount !== topology.elementCount) {
    cacheMeshQualityVertexColors(topology, quality, cacheKey, null);
    return null;
  }
  const values = quality[metric];
  if (!values || values.length !== topology.elementCount) {
    cacheMeshQualityVertexColors(topology, quality, cacheKey, null);
    return null;
  }
  const range = rangeFor(values);
  if (!range) {
    cacheMeshQualityVertexColors(topology, quality, cacheKey, null);
    return null;
  }

  const sums = new Float64Array(topology.nodeCount);
  const counts = new Uint32Array(topology.nodeCount);
  const globalOrdinals = topology.cellGlobalOrdinals;
  if (globalOrdinals?.length && globalOrdinals.length !== topology.elementCount) return null;
  const seenOrdinals = globalOrdinals?.length ? new Uint8Array(values.length) : null;
  for (let element = 0; element < topology.elementCount; element += 1) {
    const ordinal = globalOrdinals?.length ? Number(globalOrdinals[element]) : element;
    if (!Number.isSafeInteger(ordinal) || ordinal < 0 || ordinal >= values.length) return null;
    if (seenOrdinals) {
      if (seenOrdinals[ordinal]) return null;
      seenOrdinals[ordinal] = 1;
    }
    const value = values[ordinal] ?? 0;
    const cell = topologyCellAt(topology, element);
    if (!cell || cell.nodes.length === 0) return null;
    for (const node of cell.nodes) {
      if (node >= topology.nodeCount) return null;
      sums[node] += value;
      counts[node] += 1;
    }
  }

  const colors = new Float32Array(topology.nodeCount * 3);
  for (let node = 0; node < topology.nodeCount; node += 1) {
    const value = counts[node] > 0 ? sums[node] / counts[node] : range.min;
    const [red, green, blue] = magnitudeColorRgb(normalize(value, range), palette);
    const target = node * 3;
    colors[target] = red;
    colors[target + 1] = green;
    colors[target + 2] = blue;
  }

  const result = { colors, range };
  cacheMeshQualityVertexColors(topology, quality, cacheKey, result);
  return result;
}

function cachedMeshQualityVertexColors(
  topology: DecodedTopology,
  quality: DecodedMeshQualityData,
  cacheKey: string,
): ScalarColorBuffer | null | undefined {
  const byQuality = meshQualityVertexColorCache.get(topology);
  if (!byQuality) return undefined;
  const entry = byQuality.get(quality);
  if (!entry || !Object.prototype.hasOwnProperty.call(entry, cacheKey)) {
    return undefined;
  }
  return entry[cacheKey] ?? null;
}

function cacheMeshQualityVertexColors(
  topology: DecodedTopology,
  quality: DecodedMeshQualityData,
  cacheKey: string,
  result: ScalarColorBuffer | null,
): void {
  let byQuality = meshQualityVertexColorCache.get(topology);
  if (!byQuality) {
    byQuality = new WeakMap();
    meshQualityVertexColorCache.set(topology, byQuality);
  }
  const entry = byQuality.get(quality) ?? {};
  entry[cacheKey] = result;
  meshQualityColorCacheCounter.entryCount += 1;
  meshQualityColorCacheCounter.byteLength += meshQualityColorByteLength(result);
  evictOldestMeshQualityColorCacheEntries(entry);
  byQuality.set(quality, entry);
}

function evictOldestMeshQualityColorCacheEntries(
  entry: MeshQualityColorCacheEntry,
  maxEntries = MESH_QUALITY_COLOR_CACHE_MAX_ENTRIES_PER_QUALITY,
  maxBytes = MESH_QUALITY_COLOR_CACHE_MAX_BYTES_PER_QUALITY,
): void {
  const keys = Object.keys(entry);
  let byteLength = meshQualityColorEntryByteLength(entry);
  while (
    keys.length > maxEntries ||
    byteLength > maxBytes
  ) {
    const oldestKey = keys.shift();
    if (!oldestKey) return;
    const value = entry[oldestKey];
    delete entry[oldestKey];
    recordVisualizationDebugPerformanceMetric("cacheEvictions");
    byteLength -= meshQualityColorByteLength(value);
    meshQualityColorCacheCounter.entryCount = Math.max(
      0,
      meshQualityColorCacheCounter.entryCount - 1,
    );
    meshQualityColorCacheCounter.byteLength = Math.max(
      0,
      meshQualityColorCacheCounter.byteLength -
        meshQualityColorByteLength(value),
    );
  }
}

export function evictMeshQualityColorCacheEntriesForTests(
  entry: MeshQualityColorCacheEntry,
  maxEntries: number,
  maxBytes: number,
): void {
  evictOldestMeshQualityColorCacheEntries(entry, maxEntries, maxBytes);
}

function meshQualityColorEntryByteLength(
  entry: MeshQualityColorCacheEntry,
): number {
  return Object.values(entry).reduce(
    (total, result) => total + meshQualityColorByteLength(result),
    0,
  );
}

function meshQualityColorByteLength(
  result: ScalarColorBuffer | null | undefined,
): number {
  return (
    (result?.colors.byteLength ?? 0) +
    (result?.scalarValues?.byteLength ?? 0) +
    (result?.vectorValues?.byteLength ?? 0) +
    (result?.complexRealValues?.byteLength ?? 0) +
    (result?.complexImagValues?.byteLength ?? 0)
  );
}

function rangeFor(values: Float64Array): { max: number; min: number } | null {
  let min = Infinity;
  let max = -Infinity;
  for (const value of values) {
    if (!Number.isFinite(value)) return null;
    min = Math.min(min, value);
    max = Math.max(max, value);
  }
  if (!Number.isFinite(min) || !Number.isFinite(max)) return null;
  return { max, min };
}

function normalize(
  value: number,
  range: { max: number; min: number },
): number {
  const span = Math.max(range.max - range.min, 1e-12);
  return Math.min(Math.max((value - range.min) / span, 0), 1);
}

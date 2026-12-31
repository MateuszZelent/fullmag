import type { TexturePopulationWindow } from "./magneticTexturesTypes";

const record = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === "object" && !Array.isArray(v);
const finite = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);

/** Only accept a server-measured, complete population fit with explicit scope. */
export function readPopulationWindow(value: unknown): TexturePopulationWindow | null {
  if (!record(value) || value.available !== true || value.method !== "population_centroid_linear_fit" ||
      value.steady_state_verified !== false || !finite(value.start_s) || !finite(value.end_s) ||
      value.end_s <= value.start_s || !Number.isInteger(value.sample_count) || Number(value.sample_count) < 2 ||
      typeof value.time_grid_sha256 !== "string" || !/^[0-9a-f]{64}$/.test(value.time_grid_sha256) ||
      !finite(value.speed_m_s) || value.speed_m_s < 0 ||
      !Array.isArray(value.velocity_m_s) || value.velocity_m_s.length !== 2 ||
      !value.velocity_m_s.every(finite) || !Array.isArray(value.object_counts) || !value.object_counts.length) return null;
  const counts: {objectId:string; textureClass:string; count:number}[] = [];
  for (const item of value.object_counts) {
    if (!record(item) || typeof item.object_id !== "string" || !item.object_id ||
        typeof item.texture_class !== "string" || !item.texture_class ||
        !Number.isInteger(item.count) || Number(item.count) < 1) return null;
    counts.push({objectId:item.object_id, textureClass:item.texture_class, count:Number(item.count)});
  }
  return {startS:value.start_s, endS:value.end_s, sampleCount:Number(value.sample_count),
    timeGridHash:value.time_grid_sha256, objectCounts:counts, speedMS:value.speed_m_s};
}

/** IDs of individual tracks are local. Only compare the same measured population scope and clock. */
export function populationComparisonKey(window: TexturePopulationWindow | null | undefined, support: unknown): string | null {
  if (!window || !support) return null;
  const counts = [...window.objectCounts].sort((a,b) =>
    a.objectId.localeCompare(b.objectId) || a.textureClass.localeCompare(b.textureClass));
  return JSON.stringify([window.timeGridHash, window.sampleCount, window.startS, window.endS, counts, support]);
}

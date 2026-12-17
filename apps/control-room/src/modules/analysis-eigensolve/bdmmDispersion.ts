import type { BlochVector3, FemBdmmHarmonic } from "@/shared/domain/analysis/femBdmm";

export type BdmmVector3 = readonly [number, number, number];
export type BdmmWeight = "coherent" | "incoherent";
export type BdmmZones = "three" | "all";

export interface BdmmHarmonic {
  readonly order: number;
  readonly kRadPerM: BdmmVector3;
  readonly coherent: BdmmVector3;
  readonly incoherent: BdmmVector3;
}

function finiteVector(value: unknown, nonnegative = false): BdmmVector3 | null {
  if (!Array.isArray(value) || value.length !== 3 || !value.every(
    (v) => typeof v === "number" && Number.isFinite(v) && (!nonnegative || v >= 0),
  )) return null;
  return [value[0] as number, value[1] as number, value[2] as number];
}

export function parseBdmmHarmonics(value: unknown): readonly BdmmHarmonic[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const harmonics: BdmmHarmonic[] = [];
  for (const item of value) {
    if (!item || typeof item !== "object") continue;
    const raw = item as Record<string, unknown>;
    const kRadPerM = finiteVector(raw.k_rad_per_m);
    const coherent = finiteVector(raw.coherent_xyz, true);
    const incoherent = finiteVector(raw.incoherent_xyz, true);
    if (typeof raw.order !== "number" || !Number.isSafeInteger(raw.order) || !kRadPerM || !coherent || !incoherent) continue;
    harmonics.push({ order: raw.order, kRadPerM, coherent, incoherent });
  }
  return harmonics.length ? harmonics : undefined;
}

interface BdmmMode {
  readonly id: string;
  readonly frequencyGHz: number;
  readonly bdmmHarmonics?: readonly BdmmHarmonic[];
  readonly bdmmBandIndex?: number;
}

export interface BdmmPlotPoint {
  readonly modeId: string;
  readonly order: number;
  readonly kRadPerUm: number;
  readonly kyRadPerUm: number;
  readonly bandIndex?: number;
  readonly frequencyGHz: number;
  readonly xyz: BdmmVector3;
  readonly strength: number;
  readonly color: string;
}

/** Limit chart rendering work while retaining the full spectrum in the resource. */
export function buildBdmmPlotPoints(
  modes: readonly BdmmMode[], weight: BdmmWeight, limit = 20000, zones: BdmmZones = "three",
): {
  readonly points: readonly BdmmPlotPoint[];
  readonly total: number;
} {
  let total = 0;
  let maxStrength = 0;
  const visible = (h: BdmmHarmonic) => zones === "all" || Math.abs(h.order) <= 1;
  for (const mode of modes) {
    if (!Number.isFinite(mode.frequencyGHz)) continue;
    for (const harmonic of mode.bdmmHarmonics ?? []) {
      if (!visible(harmonic)) continue;
      const xyz = harmonic[weight];
      const strength = xyz[0] + xyz[1] + xyz[2];
      if (strength <= 0 || !Number.isFinite(strength)) continue;
      total += 1;
      maxStrength = Math.max(maxStrength, strength);
    }
  }
  const stride = Math.max(1, Math.ceil(total / Math.max(1, limit)));
  const points: BdmmPlotPoint[] = [];
  let index = 0;
  for (const mode of modes) {
    if (!Number.isFinite(mode.frequencyGHz)) continue;
    for (const harmonic of mode.bdmmHarmonics ?? []) {
      if (!visible(harmonic)) continue;
      const xyz = harmonic[weight];
      const strength = xyz[0] + xyz[1] + xyz[2];
      if (strength <= 0 || !Number.isFinite(strength)) continue;
      if (index++ % stride !== 0) continue;
      const maxComponent = Math.max(...xyz);
      const [r, g, b] = xyz.map((v) => Math.round(255 * v / maxComponent));
      const opacity = 0.25 + 0.75 * Math.sqrt(strength / maxStrength);
      points.push({ modeId: mode.id, order: harmonic.order, kRadPerUm: harmonic.kRadPerM[0] * 1e-6,
        kyRadPerUm: harmonic.kRadPerM[1] * 1e-6, bandIndex: mode.bdmmBandIndex,
        frequencyGHz: mode.frequencyGHz, xyz, strength, color: `rgba(${r},${g},${b},${opacity})` });
    }
  }
  return { points, total };
}

interface FemBdmmMode {
  readonly id: string;
  readonly frequencyGHz: number;
  readonly pathS?: number | null;
  readonly kVectorRadPerM?: BlochVector3;
  readonly femBdmmHarmonics?: readonly FemBdmmHarmonic[];
}

export function blochOrderKey(orders: BlochVector3): string {
  return orders.join(",");
}

/** Project one reciprocal order onto the authored path coordinate. */
export function buildFemBdmmPlotPoints(modes: readonly FemBdmmMode[], order: string, limit = 20000) {
  const orders = new Map<string, BlochVector3>();
  let total = 0;
  let maxStrength = 0;
  for (const mode of modes) {
    for (const harmonic of mode.femBdmmHarmonics ?? []) {
      const key = blochOrderKey(harmonic.orders);
      orders.set(key, harmonic.orders);
      if (key !== order || mode.pathS == null || !Number.isFinite(mode.pathS) || !Number.isFinite(mode.frequencyGHz)) continue;
      const strength = harmonic.weights[0] + harmonic.weights[1] + harmonic.weights[2];
      if (!Number.isFinite(strength) || strength <= 0) continue;
      total += 1;
      maxStrength = Math.max(maxStrength, strength);
    }
  }
  const stride = Math.max(1, Math.ceil(total / Math.max(1, limit)));
  const points: {
    modeId: string; pathRadPerUm: number; frequencyGHz: number; q?: BlochVector3;
    harmonic: FemBdmmHarmonic; color: string;
  }[] = [];
  let index = 0;
  for (const mode of modes) {
    if (mode.pathS == null || !Number.isFinite(mode.pathS) || !Number.isFinite(mode.frequencyGHz)) continue;
    for (const harmonic of mode.femBdmmHarmonics ?? []) {
      if (blochOrderKey(harmonic.orders) !== order) continue;
      const strength = harmonic.weights[0] + harmonic.weights[1] + harmonic.weights[2];
      if (!Number.isFinite(strength) || strength <= 0 || index++ % stride !== 0) continue;
      const maxComponent = Math.max(...harmonic.weights);
      const [r, g, b] = harmonic.weights.map((v) => Math.round(255 * v / maxComponent));
      const opacity = 0.25 + 0.75 * Math.sqrt(strength / maxStrength);
      points.push({
        modeId: mode.id, pathRadPerUm: mode.pathS * 1e-6,
        frequencyGHz: mode.frequencyGHz, q: mode.kVectorRadPerM, harmonic,
        color: `rgba(${r}, ${g}, ${b}, ${opacity})`,
      });
    }
  }
  const sortedOrders = [...orders.values()].sort((a, b) => {
    const normA = a.reduce((sum, n) => sum + n * n, 0);
    const normB = b.reduce((sum, n) => sum + n * n, 0);
    return normA - normB || blochOrderKey(a).localeCompare(blochOrderKey(b));
  });
  return { orders: sortedOrders, points, total };
}

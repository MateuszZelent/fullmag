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

function selectTopByStrengthPreservingOrder<T extends { readonly seq: number; readonly strength: number }>(
  candidates: readonly T[],
  limit: number,
): readonly T[] {
  const cap = Math.max(1, Math.floor(limit));
  if (candidates.length <= cap) return candidates;
  const top = [...candidates]
    .sort((a, b) => b.strength - a.strength || a.seq - b.seq)
    .slice(0, cap);
  top.sort((a, b) => a.seq - b.seq);
  return top;
}

/** Limit chart rendering work while retaining the full spectrum in the resource. */
export function buildBdmmPlotPoints(
  modes: readonly BdmmMode[], weight: BdmmWeight, limit = 20000, zones: BdmmZones = "three",
): {
  readonly points: readonly BdmmPlotPoint[];
  readonly total: number;
  readonly axisLabel: "kₓ (rad/μm)" | "kᵧ (rad/μm)";
} {
  let maxStrength = 0;
  let maxAbsKx = 0;
  let maxAbsKy = 0;
  const visible = (h: BdmmHarmonic) => zones === "all" || Math.abs(h.order) <= 1;
  const candidates: {
    readonly seq: number;
    readonly mode: BdmmMode;
    readonly harmonic: BdmmHarmonic;
    readonly xyz: BdmmVector3;
    readonly strength: number;
  }[] = [];

  for (const mode of modes) {
    if (!Number.isFinite(mode.frequencyGHz)) continue;
    for (const harmonic of mode.bdmmHarmonics ?? []) {
      if (!visible(harmonic)) continue;
      const xyz = harmonic[weight];
      const strength = xyz[0] + xyz[1] + xyz[2];
      if (strength <= 0 || !Number.isFinite(strength)) continue;
      maxStrength = Math.max(maxStrength, strength);
      maxAbsKx = Math.max(maxAbsKx, Math.abs(harmonic.kRadPerM[0]));
      maxAbsKy = Math.max(maxAbsKy, Math.abs(harmonic.kRadPerM[1]));
      candidates.push({ seq: candidates.length, mode, harmonic, xyz, strength });
    }
  }

  const useKyAxis = maxAbsKx === 0 && maxAbsKy > 0;
  const axisLabel: "kₓ (rad/μm)" | "kᵧ (rad/μm)" = useKyAxis ? "kᵧ (rad/μm)" : "kₓ (rad/μm)";
  const selected = selectTopByStrengthPreservingOrder(candidates, limit);
  const points: BdmmPlotPoint[] = selected.map(({ mode, harmonic, xyz, strength }) => {
    const maxComponent = Math.max(...xyz);
    const [r, g, b] = xyz.map((v) => Math.round((255 * v) / maxComponent));
    const opacity = 0.25 + 0.75 * Math.sqrt(strength / maxStrength);
    const kCoord = (useKyAxis ? harmonic.kRadPerM[1] : harmonic.kRadPerM[0]) * 1e-6;
    return {
      modeId: mode.id,
      order: harmonic.order,
      kRadPerUm: kCoord,
      kyRadPerUm: harmonic.kRadPerM[1] * 1e-6,
      bandIndex: mode.bdmmBandIndex,
      frequencyGHz: mode.frequencyGHz,
      xyz,
      strength,
      color: `rgba(${r},${g},${b},${opacity})`,
    };
  });
  return { points, total: candidates.length, axisLabel };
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

function inferCollinearPathDirection(modes: readonly FemBdmmMode[]): BlochVector3 | null {
  let firstQ: BlochVector3 | null = null;
  let maxChord = 0;
  let dir: BlochVector3 | null = null;
  const samples: BlochVector3[] = [];
  for (const mode of modes) {
    if (!mode.kVectorRadPerM) continue;
    samples.push(mode.kVectorRadPerM);
    if (!firstQ) {
      firstQ = mode.kVectorRadPerM;
      continue;
    }
    const dx = mode.kVectorRadPerM[0] - firstQ[0];
    const dy = mode.kVectorRadPerM[1] - firstQ[1];
    const dz = mode.kVectorRadPerM[2] - firstQ[2];
    const chord = Math.hypot(dx, dy, dz);
    if (chord > maxChord) {
      maxChord = chord;
      dir = [dx / chord, dy / chord, dz / chord];
    }
  }
  if (!firstQ || !dir || maxChord <= 0) return null;
  for (const q of samples) {
    const dx = q[0] - firstQ[0];
    const dy = q[1] - firstQ[1];
    const dz = q[2] - firstQ[2];
    const proj = dx * dir[0] + dy * dir[1] + dz * dir[2];
    const perp = Math.hypot(dx - proj * dir[0], dy - proj * dir[1], dz - proj * dir[2]);
    if (perp > 1e-6 * maxChord) return null;
  }
  return dir;
}

/** Project one reciprocal order onto the authored (or reciprocal-unfolded) path coordinate. */
export function buildFemBdmmPlotPoints(modes: readonly FemBdmmMode[], order: string, limit = 20000) {
  const orders = new Map<string, BlochVector3>();
  let maxStrength = 0;
  const collinearDir = inferCollinearPathDirection(modes);
  const candidates: {
    readonly seq: number;
    readonly mode: FemBdmmMode;
    readonly harmonic: FemBdmmHarmonic;
    readonly strength: number;
  }[] = [];

  for (const mode of modes) {
    for (const harmonic of mode.femBdmmHarmonics ?? []) {
      const key = blochOrderKey(harmonic.orders);
      orders.set(key, harmonic.orders);
      if (key !== order || mode.pathS == null || !Number.isFinite(mode.pathS) || !Number.isFinite(mode.frequencyGHz)) continue;
      const strength = harmonic.weights[0] + harmonic.weights[1] + harmonic.weights[2];
      if (!Number.isFinite(strength) || strength <= 0) continue;
      maxStrength = Math.max(maxStrength, strength);
      candidates.push({ seq: candidates.length, mode, harmonic, strength });
    }
  }

  const isZeroOrder = order === "0,0,0";
  const selected = selectTopByStrengthPreservingOrder(candidates, limit);
  const points = selected.map(({ mode, harmonic, strength }) => {
    const maxComponent = Math.max(...harmonic.weights);
    const [r, g, b] = harmonic.weights.map((v) => Math.round((255 * v) / maxComponent));
    const opacity = 0.25 + 0.75 * Math.sqrt(strength / maxStrength);
    let unfoldedShiftRadPerM = 0;
    if (!isZeroOrder && mode.kVectorRadPerM) {
      const gx = harmonic.kRadPerM[0] - mode.kVectorRadPerM[0];
      const gy = harmonic.kRadPerM[1] - mode.kVectorRadPerM[1];
      const gz = harmonic.kRadPerM[2] - mode.kVectorRadPerM[2];
      if (collinearDir) {
        unfoldedShiftRadPerM = gx * collinearDir[0] + gy * collinearDir[1] + gz * collinearDir[2];
      } else {
        unfoldedShiftRadPerM = Math.hypot(gx, gy, gz);
      }
    }
    return {
      modeId: mode.id,
      pathRadPerUm: (mode.pathS! + unfoldedShiftRadPerM) * 1e-6,
      frequencyGHz: mode.frequencyGHz,
      q: mode.kVectorRadPerM,
      harmonic,
      color: `rgba(${r}, ${g}, ${b}, ${opacity})`,
    };
  });

  const sortedOrders = [...orders.values()].sort((a, b) => {
    const normA = a.reduce((sum, n) => sum + n * n, 0);
    const normB = b.reduce((sum, n) => sum + n * n, 0);
    return normA - normB || blochOrderKey(a).localeCompare(blochOrderKey(b));
  });
  return { orders: sortedOrders, points, total: candidates.length };
}

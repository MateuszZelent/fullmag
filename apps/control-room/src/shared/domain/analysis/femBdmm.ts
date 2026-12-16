export type BlochVector3 = readonly [number, number, number];

export interface FemBdmmHarmonic {
  readonly orders: BlochVector3;
  readonly kRadPerM: BlochVector3;
  readonly weights: BlochVector3;
}

function object(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown> : null;
}

function vector(value: unknown, nonnegative = false): BlochVector3 | null {
  if (!Array.isArray(value) || value.length !== 3 ||
      !value.every((n) => typeof n === "number" && Number.isFinite(n) && (!nonnegative || n >= 0))) return null;
  return [value[0] as number, value[1] as number, value[2] as number];
}

/** Recognize the FEM projection independently of the physical solver identity. */
export function isFemBdmmSpectrum(value: unknown): boolean {
  const root = object(value);
  const bdmm = object(root?.bdmm);
  const basis = (v: unknown) => Array.isArray(v) && v.length >= 1 && v.length <= 3 && v.every((item) => vector(item) !== null);
  return (root?.schema_version === "eigen_spectrum.v2" || root?.schema_version === "eigen_spectrum.v3") &&
    bdmm?.schema_version === "fem_bdmm.v1" && bdmm.projection === "consistent_p1_envelope" &&
    basis(bdmm.translations_m) && basis(bdmm.reciprocal_rad_per_m) && Array.isArray(root?.samples);
}

export function parseFemBdmmHarmonics(value: unknown): readonly FemBdmmHarmonic[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const result: FemBdmmHarmonic[] = [];
  for (const item of value) {
    const raw = object(item);
    const orders = vector(raw?.orders);
    const kRadPerM = vector(raw?.k_rad_per_m);
    const weights = vector(raw?.weights_xyz, true);
    if (!orders?.every(Number.isSafeInteger) || !kRadPerM || !weights) continue;
    result.push({ orders, kRadPerM, weights });
  }
  return result.length ? result : undefined;
}

export function readFemBdmmMode(value: unknown, sampleIndex: number | null, rawModeIndex: number | null) {
  if (!isFemBdmmSpectrum(value) || sampleIndex === null || rawModeIndex === null) return null;
  const samples = object(value)?.samples as unknown[];
  const sample = samples.map(object).find((s) => s?.sample_index === sampleIndex);
  const modes = Array.isArray(sample?.modes) ? sample.modes : [];
  const mode = modes.map(object).find((m) => m?.raw_mode_index === rawModeIndex);
  const harmonics = parseFemBdmmHarmonics(mode?.bloch_harmonics);
  return harmonics ? { harmonics, kVector: vector(sample?.k_vector ?? sample?.k_rad_per_m) } : null;
}

import type { JsonObject, JsonValue, SceneResource } from "@/kernel/api/apiTypes";

export const MECHANICAL_LOAD_KINDS = ["body_force", "prescribed_strain", "prescribed_stress"] as const;
export type MechanicalLoadKind = (typeof MECHANICAL_LOAD_KINDS)[number];

export type MechanicalLoadIR =
  | { readonly kind: "body_force"; readonly f: readonly [number, number, number] }
  | { readonly kind: "prescribed_strain"; readonly strain: readonly [number, number, number, number, number, number] }
  | { readonly kind: "prescribed_stress"; readonly stress: readonly [number, number, number, number, number, number] };

export const MECHANICAL_LOAD_KIND_LABELS: Record<MechanicalLoadKind, string> = {
  body_force: "Uniform body force",
  prescribed_strain: "Prescribed strain",
  prescribed_stress: "Prescribed stress",
};

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

function finiteVector(value: unknown, length: 3 | 6): number[] | null {
  if (
    !Array.isArray(value)
    || value.length !== length
    || !value.every((component) => typeof component === "number" && Number.isFinite(component))
  ) {
    return null;
  }
  return value as number[];
}

export function parseMechanicalLoad(value: unknown): MechanicalLoadIR | null {
  const raw = record(value);
  if (!raw) return null;

  if (raw.kind === "body_force") {
    const f = finiteVector(raw.f, 3);
    return f ? { kind: "body_force", f: [f[0]!, f[1]!, f[2]!] } : null;
  }
  if (raw.kind === "prescribed_strain") {
    const strain = finiteVector(raw.strain, 6);
    return strain
      ? { kind: "prescribed_strain", strain: [strain[0]!, strain[1]!, strain[2]!, strain[3]!, strain[4]!, strain[5]!] }
      : null;
  }
  if (raw.kind === "prescribed_stress") {
    const stress = finiteVector(raw.stress, 6);
    return stress
      ? { kind: "prescribed_stress", stress: [stress[0]!, stress[1]!, stress[2]!, stress[3]!, stress[4]!, stress[5]!] }
      : null;
  }
  return null;
}

export function defaultMechanicalLoad(kind: MechanicalLoadKind): MechanicalLoadIR {
  if (kind === "body_force") return { kind, f: [0, 0, 0] };
  if (kind === "prescribed_strain") return { kind, strain: [0, 0, 0, 0, 0, 0] };
  return { kind, stress: [0, 0, 0, 0, 0, 0] };
}

function serializeMechanicalLoad(load: MechanicalLoadIR, previous?: unknown): JsonObject {
  const previousRecord = record(previous);
  const serialized: JsonObject = previousRecord ? { ...(previousRecord as JsonObject) } : {};
  delete serialized.f;
  delete serialized.strain;
  delete serialized.stress;

  switch (load.kind) {
    case "body_force":
      return { ...serialized, kind: load.kind, f: [...load.f] };
    case "prescribed_strain":
      return { ...serialized, kind: load.kind, strain: [...load.strain] };
    case "prescribed_stress":
      return { ...serialized, kind: load.kind, stress: [...load.stress] };
  }
}

function mergePatchWithLoads(loads: readonly JsonValue[]): JsonObject {
  return { mechanical_loads: [...loads] };
}

export function buildAddMechanicalLoadMergePatch(
  existing: readonly JsonValue[],
  kind: MechanicalLoadKind,
): JsonObject {
  return mergePatchWithLoads([...existing, serializeMechanicalLoad(defaultMechanicalLoad(kind))]);
}

export function buildUpdateMechanicalLoadMergePatch(
  existing: readonly JsonValue[],
  index: number,
  load: MechanicalLoadIR,
): JsonObject {
  if (!Number.isInteger(index) || index < 0 || index >= existing.length) {
    throw new RangeError(`Mechanical load index ${index} is outside the scene collection.`);
  }
  const next = [...existing];
  next[index] = serializeMechanicalLoad(load, existing[index]);
  return mergePatchWithLoads(next);
}

export function buildDeleteMechanicalLoadMergePatch(
  existing: readonly JsonValue[],
  index: number,
): JsonObject {
  if (!Number.isInteger(index) || index < 0 || index >= existing.length) {
    throw new RangeError(`Mechanical load index ${index} is outside the scene collection.`);
  }
  return mergePatchWithLoads(existing.filter((_, entryIndex) => entryIndex !== index));
}

type SceneWithMechanicalLoads = SceneResource & { mechanical_loads?: unknown };

export function extractSceneMechanicalLoads(
  scene: SceneResource | null | undefined,
): JsonValue[] {
  const raw = (scene as SceneWithMechanicalLoads | null | undefined)?.mechanical_loads;
  return Array.isArray(raw) ? raw as JsonValue[] : [];
}

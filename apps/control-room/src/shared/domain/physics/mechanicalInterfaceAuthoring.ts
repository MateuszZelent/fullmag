import type { JsonObject, JsonValue, SceneResource } from "@/kernel/api/apiTypes";

/* ── Exact 1:1 Backend IR Types (`crates/fullmag-ir/src/mechanics.rs`) ── */

export type MechanicalInterfaceKind = "schoenberg_linear_slip";

export interface SchoenbergLinearSlipInterfaceIR {
  readonly kind: "schoenberg_linear_slip";
  readonly id: string;
  readonly object_a: string;
  readonly object_b: string;
  /** Normal interface stiffness K_n > 0 [N/m³ = Pa/m]. */
  readonly k_n_pa_per_m: number;
  /** First tangential interface stiffness K_t1 > 0 [N/m³ = Pa/m]. */
  readonly k_t1_pa_per_m: number;
  /** Second tangential interface stiffness K_t2 > 0 [N/m³ = Pa/m]. */
  readonly k_t2_pa_per_m: number;
  /** Passive normal viscous interface damping D_n >= 0 [Pa·s/m]. */
  readonly d_n_pa_s_per_m: number;
  /** Passive first tangential viscous interface damping D_t1 >= 0 [Pa·s/m]. */
  readonly d_t1_pa_s_per_m: number;
  /** Passive second tangential viscous interface damping D_t2 >= 0 [Pa·s/m]. */
  readonly d_t2_pa_s_per_m: number;
  /** Optional explicit unit normal pointing from object_a to object_b. */
  readonly normal?: readonly [number, number, number];
  /** Optional reference tangent axis t1 (projected orthogonal to normal). */
  readonly tangent_axis?: readonly [number, number, number];
}

export type MechanicalInterfaceIR = SchoenbergLinearSlipInterfaceIR;

export const MECHANICAL_INTERFACE_KINDS: readonly MechanicalInterfaceKind[] = [
  "schoenberg_linear_slip",
] as const;

export const MECHANICAL_INTERFACE_KIND_LABELS: Record<MechanicalInterfaceKind, string> = {
  schoenberg_linear_slip: "Schoenberg Linear-Slip Interface (K_if, D_if)",
};

export const MECHANICAL_INTERFACE_SHORT_LABELS: Record<MechanicalInterfaceKind, string> = {
  schoenberg_linear_slip: "Schoenberg slip",
};

/* ── Safe Scene Extraction ── */

function asRecord(value: unknown): Record<string, unknown> | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function finiteNum(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function readOptionalVec3(value: unknown): [number, number, number] | undefined {
  if (
    Array.isArray(value) &&
    value.length === 3 &&
    value.every((v) => typeof v === "number" && Number.isFinite(v))
  ) {
    return [value[0] as number, value[1] as number, value[2] as number];
  }
  return undefined;
}

export function parseMechanicalInterface(raw: unknown): MechanicalInterfaceIR | null {
  const rec = asRecord(raw);
  if (!rec || rec.kind !== "schoenberg_linear_slip") return null;
  const normal = readOptionalVec3(rec.normal);
  const tangentAxis = readOptionalVec3(rec.tangent_axis);
  return {
    kind: "schoenberg_linear_slip",
    id: typeof rec.id === "string" && rec.id.trim() ? rec.id : "schoenberg_if_1",
    object_a: typeof rec.object_a === "string" ? rec.object_a : "",
    object_b: typeof rec.object_b === "string" ? rec.object_b : "",
    k_n_pa_per_m: finiteNum(rec.k_n_pa_per_m, 1e18),
    k_t1_pa_per_m: finiteNum(rec.k_t1_pa_per_m, 5e17),
    k_t2_pa_per_m: finiteNum(rec.k_t2_pa_per_m, 5e17),
    d_n_pa_s_per_m: finiteNum(rec.d_n_pa_s_per_m, 0),
    d_t1_pa_s_per_m: finiteNum(rec.d_t1_pa_s_per_m, 0),
    d_t2_pa_s_per_m: finiteNum(rec.d_t2_pa_s_per_m, 0),
    ...(normal ? { normal } : {}),
    ...(tangentAxis ? { tangent_axis: tangentAxis } : {}),
  };
}

export function extractSceneMechanicalInterfaces(
  scene: SceneResource | null | undefined,
): MechanicalInterfaceIR[] {
  const raw = scene?.mechanical_interfaces;
  if (!Array.isArray(raw)) return [];
  const parsed: MechanicalInterfaceIR[] = [];
  for (const entry of raw) {
    const iface = parseMechanicalInterface(entry);
    if (iface) parsed.push(iface);
  }
  return parsed;
}

/* ── Validation (1:1 with `crates/fullmag-ir/src/validation.rs::validate_v22_mechanics_extensions`) ── */

export interface MechanicalInterfaceValidationContext {
  readonly knownObjectIds: ReadonlySet<string>;
  readonly elasticObjectIds: ReadonlySet<string>;
  readonly existingInterfaces: readonly MechanicalInterfaceIR[];
  readonly previousId: string | null;
}

export function buildMechanicalInterfaceValidationContext(
  scene: SceneResource | null | undefined,
  previousId: string | null = null,
): MechanicalInterfaceValidationContext {
  const knownObjectIds = new Set<string>();
  for (const obj of scene?.objects ?? []) {
    if (typeof obj?.id === "string" && obj.id.trim()) {
      knownObjectIds.add(obj.id.trim());
    }
  }
  const elasticObjectIds = new Set<string>();
  for (const mod of scene?.elasticity_modules ?? []) {
    const rec = asRecord(mod);
    if (typeof rec?.object_id === "string" && rec.object_id.trim()) {
      elasticObjectIds.add(rec.object_id.trim());
    }
  }
  return {
    knownObjectIds,
    elasticObjectIds,
    existingInterfaces: extractSceneMechanicalInterfaces(scene),
    previousId,
  };
}

function norm3(v: readonly [number, number, number]): number {
  return Math.hypot(v[0], v[1], v[2]);
}

export function validateMechanicalInterface(
  iface: MechanicalInterfaceIR,
  ctx?: MechanicalInterfaceValidationContext,
): string | null {
  const safeCtx: MechanicalInterfaceValidationContext = ctx ?? {
    knownObjectIds: new Set(),
    elasticObjectIds: new Set(),
    existingInterfaces: [],
    previousId: null,
  };

  const id = iface.id.trim();
  if (!id) return "Mechanical interface requires a non-empty id.";
  const duplicateId = safeCtx.existingInterfaces.some(
    (other) => other.id === id && other.id !== safeCtx.previousId,
  );
  if (duplicateId) {
    return `Mechanical interface ID '${id}' already exists in mechanical_interfaces.`;
  }

  const objA = iface.object_a.trim();
  const objB = iface.object_b.trim();
  if (!objA) return "Select a valid object_a for the Schoenberg interface.";
  if (!objB) return "Select a valid object_b for the Schoenberg interface.";
  if (objA === objB) {
    return `Schoenberg interface requires distinct object_a and object_b (got '${objA}').`;
  }

  if (safeCtx.knownObjectIds.size > 0) {
    if (!safeCtx.knownObjectIds.has(objA)) {
      return `Interface object_a '${objA}' does not match any object in the scene.`;
    }
    if (!safeCtx.knownObjectIds.has(objB)) {
      return `Interface object_b '${objB}' does not match any object in the scene.`;
    }
  }
  if (safeCtx.elasticObjectIds.size > 0) {
    if (!safeCtx.elasticObjectIds.has(objA)) {
      return `Interface object_a '${objA}' has no elasticity module attached.`;
    }
    if (!safeCtx.elasticObjectIds.has(objB)) {
      return `Interface object_b '${objB}' has no elasticity module attached.`;
    }
  }

  const pairKey = objA <= objB ? `${objA}::${objB}` : `${objB}::${objA}`;
  const duplicatePair = safeCtx.existingInterfaces.some((other) => {
    if (other.id === safeCtx.previousId) return false;
    const otherKey =
      other.object_a <= other.object_b
        ? `${other.object_a}::${other.object_b}`
        : `${other.object_b}::${other.object_a}`;
    return otherKey === pairKey;
  });
  if (duplicatePair) {
    return `A compliant interface between '${objA}' and '${objB}' already exists.`;
  }

  const kChecks: ReadonlyArray<[string, number]> = [
    ["K_n", iface.k_n_pa_per_m],
    ["K_t1", iface.k_t1_pa_per_m],
    ["K_t2", iface.k_t2_pa_per_m],
  ];
  for (const [label, val] of kChecks) {
    if (!Number.isFinite(val) || val <= 0) {
      return `Interface stiffness ${label} must be finite and strictly > 0 [Pa/m] (SPD).`;
    }
  }

  const dChecks: ReadonlyArray<[string, number]> = [
    ["D_n", iface.d_n_pa_s_per_m],
    ["D_t1", iface.d_t1_pa_s_per_m],
    ["D_t2", iface.d_t2_pa_s_per_m],
  ];
  for (const [label, val] of dChecks) {
    if (!Number.isFinite(val) || val < 0) {
      return `Interface viscous damping ${label} must be finite and >= 0 [Pa·s/m] (PSD).`;
    }
  }

  let unitN: [number, number, number] | null = null;
  if (iface.normal) {
    const nNorm = norm3(iface.normal);
    if (!iface.normal.every(Number.isFinite) || !Number.isFinite(nNorm) || nNorm <= 1e-12) {
      return "Optional interface normal must be a finite non-zero 3D vector.";
    }
    unitN = [iface.normal[0] / nNorm, iface.normal[1] / nNorm, iface.normal[2] / nNorm];
  }
  if (iface.tangent_axis) {
    const tNorm = norm3(iface.tangent_axis);
    if (!iface.tangent_axis.every(Number.isFinite) || !Number.isFinite(tNorm) || tNorm <= 1e-12) {
      return "Optional interface tangent_axis must be a finite non-zero 3D vector.";
    }
    if (unitN) {
      const th: [number, number, number] = [
        iface.tangent_axis[0] / tNorm,
        iface.tangent_axis[1] / tNorm,
        iface.tangent_axis[2] / tNorm,
      ];
      const cross: [number, number, number] = [
        unitN[1] * th[2] - unitN[2] * th[1],
        unitN[2] * th[0] - unitN[0] * th[2],
        unitN[0] * th[1] - unitN[1] * th[0],
      ];
      if (norm3(cross) <= 1e-9) {
        return "Optional interface tangent_axis must not be collinear with normal.";
      }
    }
  }

  return null;
}

/* ── Physics Thin-Layer Helper & Defaults ── */

/**
 * Thin compliant adhesive/interlayer stiffness approximation:
 *   `K_n = M_L / h` (longitudinal modulus over thickness), `K_t = G / h` (shear modulus over thickness).
 */
export function computeThinLayerSchoenbergStiffness(
  longitudinalModulusPa: number,
  shearModulusPa: number,
  thicknessM: number,
): { readonly kNPaPerM: number; readonly kTPaPerM: number } | null {
  if (
    !Number.isFinite(longitudinalModulusPa) ||
    longitudinalModulusPa <= 0 ||
    !Number.isFinite(shearModulusPa) ||
    shearModulusPa <= 0 ||
    !Number.isFinite(thicknessM) ||
    thicknessM <= 0
  ) {
    return null;
  }
  return {
    kNPaPerM: longitudinalModulusPa / thicknessM,
    kTPaPerM: shearModulusPa / thicknessM,
  };
}

function suggestUniqueInterfaceId(
  prefix: string,
  existing: readonly MechanicalInterfaceIR[],
): string {
  const used = new Set(existing.map((i) => i.id));
  if (!used.has(prefix)) return prefix;
  let idx = 2;
  while (used.has(`${prefix}_${idx}`)) idx += 1;
  return `${prefix}_${idx}`;
}

export function defaultMechanicalInterface(
  existing: readonly MechanicalInterfaceIR[],
  defaultObjectA = "",
  defaultObjectB = "",
): MechanicalInterfaceIR {
  return {
    kind: "schoenberg_linear_slip",
    id: suggestUniqueInterfaceId("schoenberg_if", existing),
    object_a: defaultObjectA,
    object_b: defaultObjectB,
    k_n_pa_per_m: 1e18,
    k_t1_pa_per_m: 5e17,
    k_t2_pa_per_m: 5e17,
    d_n_pa_s_per_m: 0,
    d_t1_pa_s_per_m: 0,
    d_t2_pa_s_per_m: 0,
  };
}

export function mechanicalInterfaceDisplayLabel(iface: MechanicalInterfaceIR): string {
  return iface.id || `${iface.object_a || "?"} ↔ ${iface.object_b || "?"}`;
}

export function formatMechanicalInterfaceSummary(iface: MechanicalInterfaceIR): string {
  const dampTag =
    iface.d_n_pa_s_per_m > 0 || iface.d_t1_pa_s_per_m > 0 || iface.d_t2_pa_s_per_m > 0
      ? " · damped"
      : "";
  return `${iface.object_a || "?"} ↔ ${iface.object_b || "?"} · K_n=${iface.k_n_pa_per_m.toExponential(1)} Pa/m${dampTag}`;
}

/* ── Atomic `merge_patch` Builders ── */

export function serializeMechanicalInterface(iface: MechanicalInterfaceIR): JsonObject {
  return {
    kind: "schoenberg_linear_slip",
    id: iface.id.trim(),
    object_a: iface.object_a.trim(),
    object_b: iface.object_b.trim(),
    k_n_pa_per_m: iface.k_n_pa_per_m,
    k_t1_pa_per_m: iface.k_t1_pa_per_m,
    k_t2_pa_per_m: iface.k_t2_pa_per_m,
    d_n_pa_s_per_m: iface.d_n_pa_s_per_m,
    d_t1_pa_s_per_m: iface.d_t1_pa_s_per_m,
    d_t2_pa_s_per_m: iface.d_t2_pa_s_per_m,
    ...(iface.normal
      ? { normal: [iface.normal[0], iface.normal[1], iface.normal[2]] }
      : {}),
    ...(iface.tangent_axis
      ? {
          tangent_axis: [
            iface.tangent_axis[0],
            iface.tangent_axis[1],
            iface.tangent_axis[2],
          ],
        }
      : {}),
  };
}

export function buildUpsertMechanicalInterfaceMergePatch(
  existing: readonly MechanicalInterfaceIR[],
  candidate: MechanicalInterfaceIR,
  previousId: string | null,
): { readonly mergePatch: JsonObject; readonly interfaceId: string } {
  const serialized = serializeMechanicalInterface(candidate);
  const nextId = candidate.id.trim();
  const next: JsonObject[] = [];
  let replaced = false;
  for (const item of existing) {
    if (previousId !== null && item.id === previousId) {
      next.push(serialized);
      replaced = true;
    } else {
      next.push(serializeMechanicalInterface(item));
    }
  }
  if (!replaced) {
    next.push(serialized);
  }
  return {
    mergePatch: { mechanical_interfaces: next as JsonValue },
    interfaceId: nextId,
  };
}

export function buildDeleteMechanicalInterfaceMergePatch(
  existing: readonly MechanicalInterfaceIR[],
  interfaceId: string,
): { readonly mergePatch: JsonObject } {
  const next = existing
    .filter((item) => item.id !== interfaceId)
    .map((item) => serializeMechanicalInterface(item));
  return { mergePatch: { mechanical_interfaces: next as JsonValue } };
}

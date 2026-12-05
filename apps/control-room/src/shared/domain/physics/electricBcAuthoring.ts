import type { JsonObject, JsonValue, SceneResource } from "@/kernel/api/apiTypes";
import {
  parseMechanicalSurfaceSpec,
  type TimeEnvelopeIR,
} from "@/shared/domain/physics/mechanicsAuthoring";

/* ── Exact 1:1 Backend IR Types (`crates/fullmag-ir/src/mechanics.rs`) ── */

export type ElectricBoundaryConditionKind =
  | "open_circuit"
  | "grounded"
  | "dirichlet_potential"
  | "floating_electrode"
  | "idt_voltage_drive";

export type ElectricBoundaryConditionIR =
  | { readonly kind: "open_circuit"; readonly surface: string }
  | { readonly kind: "grounded"; readonly surface: string }
  | {
      readonly kind: "dirichlet_potential";
      readonly surface: string;
      readonly voltage_v: number;
      readonly voltage_phasor_v?: readonly [number, number];
      readonly envelope?: TimeEnvelopeIR;
    }
  | {
      readonly kind: "floating_electrode";
      readonly electrode_id: string;
      readonly surface: string;
      readonly total_charge_c: number;
    }
  | {
      readonly kind: "idt_voltage_drive";
      readonly drive_id: string;
      readonly object_id: string;
      readonly surface: string;
      readonly center_m: readonly [number, number, number];
      readonly direction: readonly [number, number, number];
      readonly pitch_m: number;
      readonly finger_pairs: number;
      readonly metallization_ratio: number;
      readonly aperture_m: number;
      readonly voltage_amplitude_v: number;
      readonly voltage_phasor_v?: readonly [number, number];
      readonly frequency_hz: number;
      readonly phase_rad: number;
      readonly bipolar: boolean;
      readonly envelope?: TimeEnvelopeIR;
    };

export const ELECTRIC_BC_KINDS: readonly ElectricBoundaryConditionKind[] = [
  "grounded",
  "open_circuit",
  "dirichlet_potential",
  "floating_electrode",
  "idt_voltage_drive",
] as const;

export const ELECTRIC_BC_KIND_LABELS: Record<ElectricBoundaryConditionKind, string> = {
  open_circuit: "Open Circuit (D · n = 0)",
  grounded: "Grounded Electrode (φ_e = 0)",
  dirichlet_potential: "Dirichlet Potential (φ_e = V)",
  floating_electrode: "Floating Equipotential Electrode (Q₀)",
  idt_voltage_drive: "IDT Alternating-Finger Voltage Drive",
};

export const ELECTRIC_BC_SHORT_LABELS: Record<ElectricBoundaryConditionKind, string> = {
  open_circuit: "Open circuit",
  grounded: "Grounded",
  dirichlet_potential: "Dirichlet V",
  floating_electrode: "Floating Q₀",
  idt_voltage_drive: "IDT voltage",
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

function readVec3(
  value: unknown,
  fallback: readonly [number, number, number],
): [number, number, number] {
  if (
    Array.isArray(value) &&
    value.length === 3 &&
    value.every((v) => typeof v === "number" && Number.isFinite(v))
  ) {
    return [value[0] as number, value[1] as number, value[2] as number];
  }
  return [fallback[0], fallback[1], fallback[2]];
}

function readPhasor2(value: unknown): [number, number] | undefined {
  if (
    Array.isArray(value) &&
    value.length === 2 &&
    typeof value[0] === "number" &&
    Number.isFinite(value[0]) &&
    typeof value[1] === "number" &&
    Number.isFinite(value[1])
  ) {
    return [value[0], value[1]];
  }
  return undefined;
}

export function parseElectricBc(raw: unknown): ElectricBoundaryConditionIR | null {
  const rec = asRecord(raw);
  if (!rec || typeof rec.kind !== "string") return null;
  const kind = rec.kind as ElectricBoundaryConditionKind;
  switch (kind) {
    case "open_circuit":
    case "grounded":
      return {
        kind,
        surface: typeof rec.surface === "string" ? rec.surface : "z-",
      };
    case "dirichlet_potential": {
      const phasor = readPhasor2(rec.voltage_phasor_v);
      const env = asRecord(rec.envelope);
      return {
        kind,
        surface: typeof rec.surface === "string" ? rec.surface : "z+",
        voltage_v: finiteNum(rec.voltage_v, 1.0),
        ...(phasor ? { voltage_phasor_v: phasor } : {}),
        ...(env && typeof env.kind === "string"
          ? { envelope: structuredClone(env) as TimeEnvelopeIR }
          : {}),
      };
    }
    case "floating_electrode":
      return {
        kind,
        electrode_id:
          typeof rec.electrode_id === "string" && rec.electrode_id.trim()
            ? rec.electrode_id
            : "electrode_1",
        surface: typeof rec.surface === "string" ? rec.surface : "z+",
        total_charge_c: finiteNum(rec.total_charge_c, 0),
      };
    case "idt_voltage_drive": {
      const phasor = readPhasor2(rec.voltage_phasor_v);
      const env = asRecord(rec.envelope);
      return {
        kind,
        drive_id:
          typeof rec.drive_id === "string" && rec.drive_id.trim()
            ? rec.drive_id
            : "idt_v_1",
        object_id: typeof rec.object_id === "string" ? rec.object_id : "",
        surface: typeof rec.surface === "string" ? rec.surface : "z+",
        center_m: readVec3(rec.center_m, [0, 0, 0]),
        direction: readVec3(rec.direction, [1, 0, 0]),
        pitch_m: finiteNum(rec.pitch_m, 200e-9),
        finger_pairs: Math.max(1, Math.trunc(finiteNum(rec.finger_pairs, 4))),
        metallization_ratio: finiteNum(rec.metallization_ratio, 0.5),
        aperture_m: finiteNum(rec.aperture_m, 500e-9),
        voltage_amplitude_v: finiteNum(rec.voltage_amplitude_v, 1.0),
        ...(phasor ? { voltage_phasor_v: phasor } : {}),
        frequency_hz: finiteNum(rec.frequency_hz, 5e9),
        phase_rad: finiteNum(rec.phase_rad, 0),
        bipolar: typeof rec.bipolar === "boolean" ? rec.bipolar : true,
        ...(env && typeof env.kind === "string"
          ? { envelope: structuredClone(env) as TimeEnvelopeIR }
          : {}),
      };
    }
    default:
      return null;
  }
}

export function extractSceneElectricBcs(
  scene: SceneResource | null | undefined,
): ElectricBoundaryConditionIR[] {
  const raw = scene?.electric_bcs;
  if (!Array.isArray(raw)) return [];
  const parsed: ElectricBoundaryConditionIR[] = [];
  for (const entry of raw) {
    const bc = parseElectricBc(entry);
    if (bc) parsed.push(bc);
  }
  return parsed;
}

/* ── Validation (1:1 with `crates/fullmag-ir/src/validation.rs`) ── */

export interface ElectricBcValidationContext {
  readonly knownObjectIds: ReadonlySet<string>;
  readonly piezoObjectIds: ReadonlySet<string>;
  readonly existingBcs: readonly ElectricBoundaryConditionIR[];
  readonly editingIndex: number | null;
}

export function buildElectricBcValidationContext(
  scene: SceneResource | null | undefined,
  editingIndex: number | null = null,
): ElectricBcValidationContext {
  const knownObjectIds = new Set<string>();
  for (const obj of scene?.objects ?? []) {
    if (typeof obj?.id === "string" && obj.id.trim()) {
      knownObjectIds.add(obj.id.trim());
    }
  }
  const piezoObjectIds = new Set<string>();
  for (const mod of scene?.piezoelectric_modules ?? []) {
    const rec = asRecord(mod);
    if (typeof rec?.object_id === "string" && rec.object_id.trim()) {
      piezoObjectIds.add(rec.object_id.trim());
    }
  }
  return {
    knownObjectIds,
    piezoObjectIds,
    existingBcs: extractSceneElectricBcs(scene),
    editingIndex,
  };
}

function validateElectricSurface(
  surface: string,
  ctx: ElectricBcValidationContext,
): string | null {
  const parsed = parseMechanicalSurfaceSpec(surface);
  if (!parsed.ok) return parsed.error;
  if (parsed.spec.owner) {
    if (ctx.knownObjectIds.size > 0 && !ctx.knownObjectIds.has(parsed.spec.owner)) {
      return `Surface owner '${parsed.spec.owner}' does not match any object in the scene.`;
    }
    if (ctx.piezoObjectIds.size > 0 && !ctx.piezoObjectIds.has(parsed.spec.owner)) {
      return `Surface owner '${parsed.spec.owner}' has no piezoelectric module attached.`;
    }
  }
  return null;
}

function validateEnvelope(env: TimeEnvelopeIR | undefined): string | null {
  if (!env) return null;
  switch (env.kind) {
    case "constant":
      return Number.isFinite(env.value) ? null : "Envelope constant value must be finite.";
    case "sinusoidal":
      if (!Number.isFinite(env.amplitude)) return "Envelope amplitude must be finite.";
      if (!Number.isFinite(env.frequency_hz) || env.frequency_hz < 0) {
        return "Envelope frequency_hz must be finite and >= 0.";
      }
      if (!Number.isFinite(env.phase_rad)) return "Envelope phase_rad must be finite.";
      if (!Number.isFinite(env.offset)) return "Envelope offset must be finite.";
      return null;
    case "pulse":
      if (!Number.isFinite(env.amplitude)) return "Pulse envelope amplitude must be finite.";
      if (!Number.isFinite(env.t_on_s) || !Number.isFinite(env.t_off_s)) {
        return "Pulse envelope times t_on_s and t_off_s must be finite.";
      }
      if (env.t_off_s < env.t_on_s) {
        return "Pulse envelope requires t_off_s >= t_on_s.";
      }
      return null;
    case "sinc":
      if (!Number.isFinite(env.amplitude)) return "Sinc envelope amplitude must be finite.";
      if (!Number.isFinite(env.center_s)) return "Sinc envelope center_s must be finite.";
      if (!Number.isFinite(env.bandwidth_hz) || env.bandwidth_hz <= 0) {
        return "Sinc envelope bandwidth_hz must be finite and > 0.";
      }
      if (!Number.isFinite(env.offset)) return "Sinc envelope offset must be finite.";
      return null;
    default:
      return null;
  }
}

export function validateElectricBc(
  bc: ElectricBoundaryConditionIR,
  ctx?: ElectricBcValidationContext,
): string | null {
  const safeCtx: ElectricBcValidationContext = ctx ?? {
    knownObjectIds: new Set(),
    piezoObjectIds: new Set(),
    existingBcs: [],
    editingIndex: null,
  };

  if (safeCtx.knownObjectIds.size > 0 && safeCtx.piezoObjectIds.size === 0) {
    return "Electric boundary conditions require at least one object with an active piezoelectric module.";
  }

  const checkStaticDirichletConflict = (surface: string, voltageV: number): string | null => {
    const parsed = parseMechanicalSurfaceSpec(surface);
    if (!parsed.ok) return null;
    for (let idx = 0; idx < safeCtx.existingBcs.length; idx += 1) {
      if (idx === safeCtx.editingIndex) continue;
      const other = safeCtx.existingBcs[idx]!;
      let otherSurface: string | null = null;
      let otherV: number | null = null;
      if (other.kind === "grounded") {
        otherSurface = other.surface;
        otherV = 0;
      } else if (
        other.kind === "dirichlet_potential" &&
        !other.envelope &&
        !other.voltage_phasor_v
      ) {
        otherSurface = other.surface;
        otherV = other.voltage_v;
      }
      if (otherSurface === null || otherV === null) continue;
      const parsedOther = parseMechanicalSurfaceSpec(otherSurface);
      if (!parsedOther.ok) continue;
      if ((parsedOther.spec.owner ?? null) !== (parsed.spec.owner ?? null)) continue;
      const overlaps = parsed.spec.faces.some(
        (f: boolean, i: number) => f && parsedOther.spec.faces[i],
      );
      if (!overlaps) continue;
      const tol = 1e-12 * Math.max(Math.abs(voltageV), Math.abs(otherV)) + 1e-24;
      if (Math.abs(voltageV - otherV) > tol) {
        return `Conflicting Dirichlet electric potential on '${surface}' (${otherV} V vs ${voltageV} V).`;
      }
    }
    return null;
  };

  switch (bc.kind) {
    case "open_circuit":
      return validateElectricSurface(bc.surface, safeCtx);
    case "grounded": {
      const surfErr = validateElectricSurface(bc.surface, safeCtx);
      if (surfErr) return surfErr;
      return checkStaticDirichletConflict(bc.surface, 0);
    }
    case "dirichlet_potential": {
      const surfErr = validateElectricSurface(bc.surface, safeCtx);
      if (surfErr) return surfErr;
      if (!Number.isFinite(bc.voltage_v)) {
        return "Prescribed potential voltage_v must be a finite number [V].";
      }
      if (bc.voltage_phasor_v) {
        if (!Number.isFinite(bc.voltage_phasor_v[0]) || !Number.isFinite(bc.voltage_phasor_v[1])) {
          return "Harmonic voltage phasor [Re, Im] must contain finite values [V].";
        }
      }
      const envErr = validateEnvelope(bc.envelope);
      if (envErr) return envErr;
      if (!bc.envelope && !bc.voltage_phasor_v) {
        return checkStaticDirichletConflict(bc.surface, bc.voltage_v);
      }
      return null;
    }
    case "floating_electrode": {
      const id = bc.electrode_id.trim();
      if (!id) return "Floating electrode requires a non-empty electrode_id.";
      const duplicate = safeCtx.existingBcs.some(
        (other, idx) =>
          idx !== safeCtx.editingIndex &&
          other.kind === "floating_electrode" &&
          other.electrode_id === id,
      );
      if (duplicate) {
        return `Floating electrode ID '${id}' already exists in electric_bcs.`;
      }
      if (!Number.isFinite(bc.total_charge_c)) {
        return "Total free electrode charge Q₀ must be a finite number [C].";
      }
      return validateElectricSurface(bc.surface, safeCtx);
    }
    case "idt_voltage_drive": {
      const id = bc.drive_id.trim();
      if (!id) return "IDT voltage drive requires a non-empty drive_id.";
      const duplicate = safeCtx.existingBcs.some(
        (other, idx) =>
          idx !== safeCtx.editingIndex &&
          other.kind === "idt_voltage_drive" &&
          other.drive_id === id,
      );
      if (duplicate) {
        return `IDT voltage drive ID '${id}' already exists in electric_bcs.`;
      }
      const objId = bc.object_id.trim();
      if (!objId) return "IDT voltage drive must target a piezoelectric object_id.";
      if (safeCtx.knownObjectIds.size > 0 && !safeCtx.knownObjectIds.has(objId)) {
        return `IDT target object '${objId}' does not exist in the scene.`;
      }
      if (safeCtx.piezoObjectIds.size > 0 && !safeCtx.piezoObjectIds.has(objId)) {
        return `IDT target object '${objId}' has no piezoelectric module attached.`;
      }
      const surfErr = validateElectricSurface(bc.surface, safeCtx);
      if (surfErr) return surfErr;
      if (!bc.center_m.every(Number.isFinite)) {
        return "IDT center_m must contain three finite coordinates [m].";
      }
      const dirNormSq =
        bc.direction[0] * bc.direction[0] +
        bc.direction[1] * bc.direction[1] +
        bc.direction[2] * bc.direction[2];
      if (!bc.direction.every(Number.isFinite) || dirNormSq <= 0) {
        return "IDT propagation direction must be a finite non-zero 3D vector.";
      }
      if (!Number.isFinite(bc.pitch_m) || bc.pitch_m <= 0) {
        return "IDT pitch_m must be finite and > 0 [m].";
      }
      if (!Number.isInteger(bc.finger_pairs) || bc.finger_pairs < 1) {
        return "IDT finger_pairs must be an integer >= 1.";
      }
      if (
        !Number.isFinite(bc.metallization_ratio) ||
        bc.metallization_ratio <= 0 ||
        bc.metallization_ratio >= 1
      ) {
        return "IDT metallization_ratio must be strictly in (0, 1).";
      }
      if (!Number.isFinite(bc.aperture_m) || bc.aperture_m <= 0) {
        return "IDT aperture_m must be finite and > 0 [m].";
      }
      if (!Number.isFinite(bc.voltage_amplitude_v)) {
        return "IDT voltage_amplitude_v must be finite [V].";
      }
      if (bc.voltage_phasor_v) {
        if (!Number.isFinite(bc.voltage_phasor_v[0]) || !Number.isFinite(bc.voltage_phasor_v[1])) {
          return "IDT voltage_phasor_v [Re, Im] must contain finite values [V].";
        }
      }
      if (!Number.isFinite(bc.frequency_hz) || bc.frequency_hz < 0) {
        return "IDT frequency_hz must be finite and >= 0 [Hz].";
      }
      if (!Number.isFinite(bc.phase_rad)) {
        return "IDT phase_rad must be finite [rad].";
      }
      return validateEnvelope(bc.envelope);
    }
  }
}

/* ── Defaults & Display Formatters ── */

function suggestUniqueElectricId(
  prefix: string,
  existing: readonly ElectricBoundaryConditionIR[],
): string {
  const used = new Set<string>();
  for (const bc of existing) {
    if (bc.kind === "floating_electrode") used.add(bc.electrode_id);
    if (bc.kind === "idt_voltage_drive") used.add(bc.drive_id);
  }
  if (!used.has(prefix)) return prefix;
  let idx = 2;
  while (used.has(`${prefix}_${idx}`)) idx += 1;
  return `${prefix}_${idx}`;
}

export function defaultElectricBc(
  kind: ElectricBoundaryConditionKind,
  existing: readonly ElectricBoundaryConditionIR[],
  defaultObjectId = "",
): ElectricBoundaryConditionIR {
  const scopedBottom = defaultObjectId ? `${defaultObjectId}:z-` : "z-";
  const scopedTop = defaultObjectId ? `${defaultObjectId}:z+` : "z+";
  switch (kind) {
    case "grounded":
      return { kind: "grounded", surface: scopedBottom };
    case "open_circuit":
      return { kind: "open_circuit", surface: scopedTop };
    case "dirichlet_potential":
      return { kind: "dirichlet_potential", surface: scopedTop, voltage_v: 1.0 };
    case "floating_electrode":
      return {
        kind: "floating_electrode",
        electrode_id: suggestUniqueElectricId("electrode", existing),
        surface: scopedTop,
        total_charge_c: 0,
      };
    case "idt_voltage_drive":
      return {
        kind: "idt_voltage_drive",
        drive_id: suggestUniqueElectricId("idt_v", existing),
        object_id: defaultObjectId,
        surface: "z+",
        center_m: [0, 0, 0],
        direction: [1, 0, 0],
        pitch_m: 200e-9,
        finger_pairs: 4,
        metallization_ratio: 0.5,
        aperture_m: 500e-9,
        voltage_amplitude_v: 1.0,
        frequency_hz: 5e9,
        phase_rad: 0,
        bipolar: true,
      };
  }
}

export function electricBcDisplayLabel(bc: ElectricBoundaryConditionIR, index: number): string {
  switch (bc.kind) {
    case "floating_electrode":
      return bc.electrode_id || `Floating #${index + 1}`;
    case "idt_voltage_drive":
      return bc.drive_id || `IDT #${index + 1}`;
    default:
      return `${ELECTRIC_BC_SHORT_LABELS[bc.kind]} (${bc.surface || `#${index + 1}`})`;
  }
}

export function formatElectricBcSummary(bc: ElectricBoundaryConditionIR): string {
  switch (bc.kind) {
    case "open_circuit":
      return `${bc.surface} · D·n = 0`;
    case "grounded":
      return `${bc.surface} · φ_e = 0 V`;
    case "dirichlet_potential":
      return bc.voltage_phasor_v
        ? `${bc.surface} · Ṽ = (${bc.voltage_phasor_v[0].toPrecision(3)} + j${bc.voltage_phasor_v[1].toPrecision(3)}) V`
        : `${bc.surface} · φ_e = ${bc.voltage_v} V`;
    case "floating_electrode":
      return `${bc.surface} · Q₀ = ${bc.total_charge_c.toExponential(2)} C`;
    case "idt_voltage_drive":
      return `${bc.object_id || "?"}:${bc.surface} · ${(bc.frequency_hz / 1e9).toFixed(2)} GHz · ${bc.voltage_amplitude_v} V (${bc.bipolar ? "±V" : "0/+V"})`;
  }
}

/* ── Atomic `merge_patch` Builders ── */

export function serializeElectricBc(bc: ElectricBoundaryConditionIR): JsonObject {
  switch (bc.kind) {
    case "open_circuit":
    case "grounded":
      return { kind: bc.kind, surface: bc.surface.trim() };
    case "dirichlet_potential":
      return {
        kind: "dirichlet_potential",
        surface: bc.surface.trim(),
        voltage_v: bc.voltage_v,
        ...(bc.voltage_phasor_v
          ? { voltage_phasor_v: [bc.voltage_phasor_v[0], bc.voltage_phasor_v[1]] }
          : {}),
        ...(bc.envelope
          ? { envelope: structuredClone(bc.envelope) as unknown as JsonValue }
          : {}),
      };
    case "floating_electrode":
      return {
        kind: "floating_electrode",
        electrode_id: bc.electrode_id.trim(),
        surface: bc.surface.trim(),
        total_charge_c: bc.total_charge_c,
      };
    case "idt_voltage_drive":
      return {
        kind: "idt_voltage_drive",
        drive_id: bc.drive_id.trim(),
        object_id: bc.object_id.trim(),
        surface: bc.surface.trim(),
        center_m: [bc.center_m[0], bc.center_m[1], bc.center_m[2]],
        direction: [bc.direction[0], bc.direction[1], bc.direction[2]],
        pitch_m: bc.pitch_m,
        finger_pairs: Math.trunc(bc.finger_pairs),
        metallization_ratio: bc.metallization_ratio,
        aperture_m: bc.aperture_m,
        voltage_amplitude_v: bc.voltage_amplitude_v,
        ...(bc.voltage_phasor_v
          ? { voltage_phasor_v: [bc.voltage_phasor_v[0], bc.voltage_phasor_v[1]] }
          : {}),
        frequency_hz: bc.frequency_hz,
        phase_rad: bc.phase_rad,
        bipolar: bc.bipolar,
        ...(bc.envelope
          ? { envelope: structuredClone(bc.envelope) as unknown as JsonValue }
          : {}),
      };
  }
}

export function buildUpsertElectricBcMergePatch(
  existing: readonly ElectricBoundaryConditionIR[],
  candidate: ElectricBoundaryConditionIR,
  replaceIndex: number | null,
): { readonly mergePatch: JsonObject; readonly nextIndex: number } {
  const next = existing.map((item) => serializeElectricBc(item));
  const serialized = serializeElectricBc(candidate);
  let nextIndex: number;
  if (replaceIndex !== null && replaceIndex >= 0 && replaceIndex < next.length) {
    next[replaceIndex] = serialized;
    nextIndex = replaceIndex;
  } else {
    nextIndex = next.length;
    next.push(serialized);
  }
  return {
    mergePatch: { electric_bcs: next as JsonValue },
    nextIndex,
  };
}

export function buildDeleteElectricBcMergePatch(
  existing: readonly ElectricBoundaryConditionIR[],
  deleteIndex: number,
): { readonly mergePatch: JsonObject } {
  const next = existing
    .filter((_, idx) => idx !== deleteIndex)
    .map((item) => serializeElectricBc(item));
  return { mergePatch: { electric_bcs: next as JsonValue } };
}

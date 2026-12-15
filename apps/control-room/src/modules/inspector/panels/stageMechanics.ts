import type { JsonObject, JsonValue } from "@/kernel/api/apiTypes";
import { parseQuantityInput } from "@/kernel/authoring/object-edit/quantityInput";

export const MECHANICAL_MODE_LABELS: Record<string, string> = {
  inherit: "Study default",
  none: "Off",
  prescribed_strain: "Prescribed strain",
  quasistatic: "Quasistatic",
  elastodynamics: "Elastodynamics",
};
export const PREVIOUS_RELAX = "stage_handoff:previous_relax";
export const FDM_SCHEMES = ["verlet", "imex_z", "implicit_hht"];
export const FEM_SCHEMES = ["central_difference", "generalized_alpha"];
export type MechanicalStage = "run" | "relax" | "eigenmodes" | "frequency_response";

const spectralFields = ["include_mechanics", "equilibrium_mechanics", "mechanical_damping_policy"];
const mechanicsKeys = [
  "mechanics", "displacement_order", "use_taylor_hood_p2_p1", "use_mixed_up_incompressible",
  "mechanical_solver", "mechanical_scheme", "mechanical_dt", "mechanical_layout", "rho_inf",
  "elastic_rtol", "kinematics",
  "newton_max_iterations", "newton_rtol", "newton_atol", "load_steps", "max_picard_iterations",
  ...spectralFields,
  ...spectralFields.flatMap((field) => ["eigen_" + field, "frequency_" + field]),
];

export function preservedStageMechanicsMetadata(raw?: Record<string, unknown>): JsonObject {
  const values: JsonObject = {};
  if (raw) {
    for (const key of mechanicsKeys) {
      if (raw[key] !== undefined) values[key] = structuredClone(raw[key]) as JsonValue;
    }
  }
  return values;
}

export function asMechanicalRecord(value: JsonValue | undefined): JsonObject | undefined {
  return value && typeof value === "object" && !Array.isArray(value) ? value : undefined;
}

const nestedAliases: Record<string, string> = {
  mechanical_scheme: "scheme", mechanical_solver: "solver", elastic_rtol: "picard_tolerance",
};

export const newtonKeys = ["load_steps", "newton_max_iterations", "newton_atol", "newton_rtol"];

function nestedKeys(nested: JsonObject, key: string): string[] {
  const alias = nestedAliases[key];
  const keys = [key, ...(alias ? [alias] : [])].filter((name) => name in nested);
  if (key === "elastic_rtol") keys.reverse();
  return keys;
}

export function readMechanicalSetting(values: JsonObject, key: string): JsonValue | undefined {
  const nested = asMechanicalRecord(values.mechanics);
  const fields = nested && nestedKeys(nested, key);
  return nested && fields?.length ? nested[fields[fields.length - 1]] : values[key];
}

/** Write through legacy aliases so a stale companion cannot undo the edit on export. */
export function editMechanicalSetting(values: JsonObject, key: string, value: JsonValue): JsonObject {
  const next = { ...values };
  const nested = asMechanicalRecord(values.mechanics);
  const fields = nested ? nestedKeys(nested, key) : [];
  if (nested && !fields.length && !(key in values) &&
      ["mechanical_dt", "mechanical_layout", "rho_inf", "elastic_rtol"].includes(key)) {
    fields.push(nestedAliases[key] ?? key);
  }
  if (nested && fields.length) {
    const updated = { ...nested };
    for (const field of fields) updated[field] = value;
    next.mechanics = updated;
  }
  if (!fields.length || key in values) next[key] = value;
  return next;
}

/** Remove every authored copy while retaining unrelated nested mechanics metadata. */
export function clearMechanicalSetting(values: JsonObject, key: string): JsonObject {
  const next = { ...values };
  delete next[key];
  const nested = asMechanicalRecord(values.mechanics);
  if (nested) {
    const updated = { ...nested };
    delete updated[key];
    const alias = nestedAliases[key];
    if (alias) delete updated[alias];
    next.mechanics = updated;
  }
  return next;
}

export function mechanicsMode(values: JsonObject): string {
  const mode = asMechanicalRecord(values.mechanics)?.kind ?? values.mechanics;
  return mode === "quasistatic_elasticity" ? "quasistatic" : String(mode ?? "inherit");
}

export function spectralFieldsFor(values: JsonObject, kind: string) {
  const prefix = kind === "eigenmodes" ? "eigen_" : "frequency_";
  const key = (name: string) => name in values && !(prefix + name in values) ? name : prefix + name;
  return {
    enabled: key("include_mechanics"),
    damping: key("mechanical_damping_policy"),
    equilibrium: key("equilibrium_mechanics"),
  };
}

function numberField(values: JsonObject, key: string, integer = false) {
  const raw = values[key];
  if (raw == null) return;
  const text = typeof raw === "string" || typeof raw === "number" ? String(raw).trim() : "";
  const time = key === "mechanical_dt" ? parseQuantityInput(text, "time") : null;
  const value = time
    ? time.parseStatus === "valid" ? time.parsedSI : null
    : text ? Number(text) : null;
  const allowZero = key === "newton_atol" || key === "elastic_residual_norm" || key === "rho_inf";
  if (value === null || !Number.isFinite(value) || (allowZero ? value < 0 : value <= 0)) {
    throw new Error(key + " must be " + (allowZero ? "non-negative" : "positive") + " and finite.");
  }
  if (key === "rho_inf" && value > 1) {
    throw new Error("rho_inf must lie between 0 and 1.");
  }
  if (integer && (!Number.isInteger(value) || value > 0xffff_ffff)) {
    throw new Error(key + " must be an integer from 1 to 4294967295.");
  }
  values[key] = value;
}

function certifyEquilibrium(state: JsonObject) {
  const id = state.u0_tensor_id;
  if (typeof id !== "string" || !id.trim()) throw new Error("Provide an equilibrium displacement file.");
  if (id.trim().toLowerCase() !== PREVIOUS_RELAX && state.elastic_residual_norm == null) {
    throw new Error("A displacement file requires the measured elastic residual.");
  }
  numberField(state, "elastic_residual_norm");
  if (Number(state.elastic_residual_norm) > 1e-10) {
    throw new Error("The certified elastic residual must be at most 1e-10.");
  }
  if (state.u0_sha256 != null &&
      (typeof state.u0_sha256 !== "string" || !/^[0-9a-f]{64}$/i.test(state.u0_sha256))) {
    throw new Error("The displacement SHA-256 must contain exactly 64 hexadecimal digits.");
  }
}

/** Serialize only authored fields. An explicitly empty draft clears earlier overrides. */
export function stageMechanicsValues(
  draft: { kind: string; preservedMechanics?: JsonObject; rawStage?: JsonObject },
  backend?: string,
): JsonObject {
  let values = draft.preservedMechanics === undefined
    ? preservedStageMechanicsMetadata(draft.rawStage)
    : structuredClone(draft.preservedMechanics);
  if (draft.kind === "frequency_response" || draft.kind === "eigenmodes") {
    const stageValues = clearMechanicalSetting(clearMechanicalSetting(values, "rho_inf"), "mechanical_layout");
    const keys = spectralFieldsFor(stageValues, draft.kind);
    const enabled = stageValues[keys.enabled];
    const state = stageValues[keys.equilibrium];
    const damping = stageValues[keys.damping];
    if (enabled != null && typeof enabled !== "boolean") {
      throw new Error("include_mechanics must be boolean.");
    }
    if (!enabled && (state != null || damping != null)) {
      throw new Error("Enable mechanics to use elastic equilibrium or mechanical damping.");
    }
    if (damping != null && damping !== "ignore" && damping !== "include") {
      throw new Error("Mechanical damping must be set to ignore or include.");
    }
    if (state != null) {
      const record = asMechanicalRecord(state);
      if (!record) throw new Error("Invalid mechanical equilibrium state.");
      certifyEquilibrium(record);
    }
    return stageValues;
  }
  if (draft.kind !== "run" && draft.kind !== "relax") {
    return clearMechanicalSetting(clearMechanicalSetting(values, "rho_inf"), "mechanical_layout");
  }
  const mode = mechanicsMode(values);
  if (mode === "elastodynamics" && draft.kind === "relax") {
    throw new Error("Relax supports quasistatic mechanics or prescribed strain, without elastic time integration.");
  }
  const scheme = readMechanicalSetting(values, "mechanical_scheme");
  const solver = readMechanicalSetting(values, "mechanical_solver");
  const usesFemGeneralizedAlpha = draft.kind === "run" && mode === "elastodynamics" &&
    backend !== "fdm" && (scheme == null || scheme === "auto" || scheme === "generalized_alpha");
  if (!usesFemGeneralizedAlpha) values = clearMechanicalSetting(values, "rho_inf");
  const layout = readMechanicalSetting(values, "mechanical_layout");
  if (layout == null) {
    values = clearMechanicalSetting(values, "mechanical_layout");
  } else if (layout === "lebedev" || layout === "lebedev_4grid") {
    values = editMechanicalSetting(values, "mechanical_layout", "lebedev_4grid");
  } else {
    throw new Error("mechanical_layout must be lebedev_4grid when explicitly set.");
  }
  if (mode === "elastodynamics" && typeof scheme === "string" && scheme !== "auto") {
    if ((backend === "fdm" && FEM_SCHEMES.includes(scheme)) ||
        (backend === "fem" && scheme !== "verlet" && FDM_SCHEMES.includes(scheme))) {
      throw new Error(scheme + " is unavailable for " + backend.toUpperCase() + " mechanics.");
    }
    if ((scheme === "verlet" || scheme === "central_difference") &&
        solver != null && solver !== "auto") {
      throw new Error("Use automatic solver selection with an explicit mechanical scheme.");
    }
  }
  for (const key of ["mechanical_dt", "elastic_rtol", "newton_rtol", "newton_atol", "rho_inf"]) numberField(values, key);
  for (const key of ["newton_max_iterations", "load_steps"]) numberField(values, key, true);
  const nested = asMechanicalRecord(values.mechanics);
  if (nested) {
    for (const key of ["mechanical_dt", "elastic_rtol", "picard_tolerance", "newton_rtol", "newton_atol", "rho_inf"]) {
      numberField(nested, key);
    }
    for (const key of ["newton_max_iterations", "load_steps"]) numberField(nested, key, true);
  }
  return values;
}

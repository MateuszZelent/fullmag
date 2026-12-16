import type {
  MaterialParameterFieldListResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import type { components } from "@/kernel/api/generated/openapi-v2-types";

export type SceneMaterialParameterAssignment =
  components["schemas"]["SceneMaterialParameterAssignment"];
type SceneMaterialParameterField =
  components["schemas"]["SceneMaterialParameterField"];
export type SceneMaterialParameterName =
  components["schemas"]["SceneMaterialParameterName"];
export type SceneRegionConflictPolicy =
  components["schemas"]["SceneRegionConflictPolicy"];
export type SceneRegionFrame = components["schemas"]["SceneRegionFrame"];
export type MaterialFieldSerializationLane = "fdm" | "fem" | "unknown";

export interface MaterialFieldSerializationOptions {
  meshPolicyLane?: MaterialFieldSerializationLane;
}

export type MaterialFieldKind = "constant" | "linear" | "radial";

export interface MaterialFieldDraft {
  assignmentId: string;
  base: number;
  center: [number, number, number];
  conflictPolicy: SceneRegionConflictPolicy;
  frame: SceneRegionFrame;
  gradient: [number, number, number];
  inside: number;
  kind: MaterialFieldKind;
  outside: number;
  parameter: SceneMaterialParameterName;
  priority: number;
  radius: number;
  scalar: number;
  unit: string;
}

export interface MaterialFieldDraftState {
  fields: MaterialFieldDraft[];
  key: string;
}

export interface MaterialFieldRealizationRow {
  label: string;
  value: string;
}

export const MATERIAL_FIELD_PARAMETERS: SceneMaterialParameterName[] = [
  "ms",
  "aex",
  "aex_perp",
  "tc",
  "alpha",
  "ku1",
  "ku2",
  "dind",
  "dbulk",
];

function vector3FromValue(
  value: unknown,
  fallback: [number, number, number],
): [number, number, number] {
  return Array.isArray(value) &&
    value.length === 3 &&
    value.every((entry) => typeof entry === "number" && Number.isFinite(entry))
    ? [value[0], value[1], value[2]]
    : fallback;
}

export function unitForMaterialParameter(
  parameter: SceneMaterialParameterName,
): string {
  const param = String(parameter);
  if (param === "aex" || param === "aex_perp") return "J/m";
  if (param === "tc") return "K";
  if (param === "alpha") return "";
  if (param === "ku1" || param === "ku2") return "J/m^3";
  if (param === "dind" || param === "dbulk") return "J/m^2";
  if (param === "anisotropy_axis" || param === "dmi_interface_normal") {
    return "";
  }
  return "A/m";
}

export function defaultMaterialFieldDraft(model: {
  objectId: string;
  priority: number | null;
  regionId: string;
}): MaterialFieldDraft {
  return {
    assignmentId: `${model.objectId}:${model.regionId}:field:${Date.now()}`,
    base: 800e3,
    center: [0, 0, 0],
    conflictPolicy: "higher_priority_wins",
    frame: "object",
    gradient: [0, 0, 0],
    inside: 800e3,
    kind: "linear",
    outside: 800e3,
    parameter: "ms",
    priority: model.priority ?? 0,
    radius: 10e-9,
    scalar: 800e3,
    unit: "A/m",
  };
}

export function isEditableMaterialField(
  field: SceneMaterialParameterAssignment,
): boolean {
  return (
    field.value.kind === "constant" ||
    field.value.kind === "linear" ||
    field.value.kind === "radial"
  );
}

/**
 * Read-only view of a `function` field (`fm.fields.function`): an equation of
 * `x, y, z` in metres with named parameter values. The Control Room shows it
 * and preserves it unchanged; it has no editor.
 */
export interface MaterialFunctionFieldSummary {
  assignmentId: string;
  parameter: SceneMaterialParameterName;
  frame: string;
  /** `def` name, or `null` for an equation string. */
  definition: string | null;
  locals: { name: string; expression: string }[];
  equation: string;
  parameters: { name: string; value: number }[];
  unit: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

// The schema types the `function` payload as an open record, so its members are
// checked here before they are shown.
export function materialFunctionFieldSummary(
  field: SceneMaterialParameterAssignment,
): MaterialFunctionFieldSummary | null {
  const value = field.value;
  if (value.kind !== "function" || !isRecord(value.function)) {
    return null;
  }
  const fn = value.function;
  const outputs = Array.isArray(fn.outputs) ? fn.outputs : [];
  if (outputs.length !== 1 || typeof outputs[0] !== "string") return null;
  const parameters = (Array.isArray(fn.parameters) ? fn.parameters : []).flatMap((entry) =>
    isRecord(entry) && typeof entry.name === "string" && typeof entry.value === "number"
      ? [{ name: entry.name, value: entry.value }]
      : [],
  );
  const locals = (Array.isArray(fn.locals) ? fn.locals : []).flatMap((entry) =>
    isRecord(entry) && typeof entry.name === "string" && typeof entry.expression === "string"
      ? [{ name: entry.name, expression: entry.expression }]
      : [],
  );
  return {
    assignmentId: field.assignment_id,
    definition: typeof fn.name === "string" ? fn.name : null,
    equation: outputs[0],
    frame: typeof value.frame === "string" ? value.frame : "object",
    locals,
    parameter: field.parameter,
    parameters,
    unit:
      typeof value.unit === "string" ? value.unit : unitForMaterialParameter(field.parameter),
  };
}

export function materialFieldDraftFromAssignment(
  field: SceneMaterialParameterAssignment,
): MaterialFieldDraft | null {
  if (!isEditableMaterialField(field)) return null;
  const value = field.value;
  const unit = value.unit ?? unitForMaterialParameter(field.parameter);
  if (value.kind === "constant") {
    const scalar = typeof value.value === "number" ? value.value : 0;
    return {
      assignmentId: field.assignment_id,
      base: scalar,
      center: [0, 0, 0],
      conflictPolicy: field.conflict_policy ?? "higher_priority_wins",
      frame: "object",
      gradient: [0, 0, 0],
      inside: scalar,
      kind: "constant",
      outside: scalar,
      parameter: field.parameter,
      priority: field.priority ?? 0,
      radius: 10e-9,
      scalar,
      unit,
    };
  }
  if (value.kind === "linear") {
    return {
      assignmentId: field.assignment_id,
      base: value.base,
      center: [0, 0, 0],
      conflictPolicy: field.conflict_policy ?? "higher_priority_wins",
      frame: value.frame ?? "object",
      gradient: vector3FromValue(value.gradient, [0, 0, 0]),
      inside: value.base,
      kind: "linear",
      outside: value.base,
      parameter: field.parameter,
      priority: field.priority ?? 0,
      radius: 10e-9,
      scalar: value.base,
      unit,
    };
  }
  if (value.kind === "radial") {
    return {
      assignmentId: field.assignment_id,
      base: value.inside,
      center: vector3FromValue(value.center, [0, 0, 0]),
      conflictPolicy: field.conflict_policy ?? "higher_priority_wins",
      frame: value.frame ?? "object",
      gradient: [0, 0, 0],
      inside: value.inside,
      kind: "radial",
      outside: value.outside,
      parameter: field.parameter,
      priority: field.priority ?? 0,
      radius: value.radius,
      scalar: value.inside,
      unit,
    };
  }
  return null;
}

export function materialFieldFromDraft(
  draft: MaterialFieldDraft,
  model: { objectId: string; regionId: string },
  options: MaterialFieldSerializationOptions = {},
): SceneMaterialParameterAssignment {
  let value: SceneMaterialParameterField;
  if (draft.kind === "constant") {
    value = {
      kind: "constant",
      unit: draft.unit || null,
      value: draft.scalar,
    };
  } else if (draft.kind === "linear") {
    value = {
      base: draft.base,
      frame: draft.frame,
      gradient: draft.gradient,
      kind: "linear",
      unit: draft.unit || null,
    };
  } else {
    value = {
      center: draft.center,
      frame: draft.frame,
      inside: draft.inside,
      kind: "radial",
      outside: draft.outside,
      radius: draft.radius,
      unit: draft.unit || null,
    };
  }

  const meshPolicyLane = options.meshPolicyLane ?? "fem";
  const conflictPolicy =
    meshPolicyLane !== "fem" && draft.conflictPolicy === "min_mesh_size_wins"
      ? undefined
      : draft.conflictPolicy;

  return {
    assignment_id: draft.assignmentId,
    owner_object: model.objectId,
    parameter: draft.parameter,
    priority: Math.trunc(draft.priority),
    region_id: model.regionId,
    value,
    ...(conflictPolicy ? { conflict_policy: conflictPolicy } : {}),
  };
}

export function materialFieldDraftKey(
  fields: readonly SceneMaterialParameterAssignment[],
): string {
  return JSON.stringify(fields);
}

function formatRealizedValue(value: number, unit: string | null | undefined): string {
  return `${value} ${unit ?? ""}`.trim();
}

export function materialFieldRealizationRows(
  assignmentId: string,
  materialFields: MaterialParameterFieldListResource | null | undefined,
): MaterialFieldRealizationRow[] {
  const field = materialFields?.fields.find(
    (entry) => entry.assignment_id === assignmentId,
  );
  if (!field) return [];

  const rows: MaterialFieldRealizationRow[] = [];
  if (field.realization_status) {
    rows.push({ label: "Realization", value: field.realization_status });
  }
  if (typeof field.sample_count === "number") {
    rows.push({ label: "Samples", value: String(field.sample_count) });
  }
  if (typeof field.min === "number") {
    rows.push({
      label: "Min",
      value: formatRealizedValue(field.min, field.unit),
    });
  }
  if (typeof field.max === "number") {
    rows.push({
      label: "Max",
      value: formatRealizedValue(field.max, field.unit),
    });
  }
  if (typeof field.mean === "number") {
    rows.push({
      label: "Mean",
      value: formatRealizedValue(field.mean, field.unit),
    });
  }
  if (field.warnings?.length) {
    rows.push({ label: "Warnings", value: field.warnings.join("; ") });
  }
  return rows;
}

export function sceneObjectMaterialFields(
  sceneData: SceneResource | null | undefined,
  objectId: string,
): SceneMaterialParameterAssignment[] {
  const object = sceneData?.objects?.find((entry) => entry.id === objectId);
  return object?.material_parameter_fields ?? [];
}

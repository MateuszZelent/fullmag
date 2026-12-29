import { defaultCadTarget, validateCadTarget, type CadTarget } from "./cadSelection";
import { readWoodpileParams, woodpileMetrics, type WoodpileParams } from "../geometry/woodpile";

/** The persisted value is {kind: "LocalRule", params: LocalMeshRule}.
 * Coordinates, distances and overrides are SI. Ordinals in origin are evidence
 * for one generation only. Edits and selections always use the durable ID.
 */
export type MeshVector = [number, number, number];
export const localMeshTargetNames = {
  cad: "CAD selection", box: "Box", ball: "Sphere", cylinder: "Cylinder", point: "Point", edge: "Edge",
  surface: "Surface patch", object: "Object", region: "Region", pair: "Object pair",
  crossing: "Crossing", layers: "Layer pairs", caps: "End caps", wall: "Shell wall",
} as const;

export type LocalMeshTarget = Partial<Omit<CadTarget, "kind">> & {
  kind: keyof typeof localMeshTargetNames;
  center?: MeshVector;
  size?: MeshVector;
  axis?: MeshVector;
  end?: MeshVector;
  radius?: number;
  height?: number;
  thickness?: number;
  through_thickness_elements?: number;
  region_id?: string;
  first_id?: string;
  other_id?: string;
  shared_only?: boolean;
  hit_id?: string;
  layer?: number;
  zone?: "core" | "rim" | "air";
  state?: "overlap" | "tangent" | "gap";
  inner_state?: "overlap" | "tangent" | "gap";
};

export type LocalMeshRule = {
  id: string;
  name: string;
  enabled: boolean;
  frame: "world" | "object";
  hmax: number;
  transition: number;
  target: LocalMeshTarget;
  exclude?: string[];
  overrides?: Record<string, number>;
  origin?: { generation_id: string; element_index: number; metric: string };
  field_origin?: {
    generation_id: string;
    field_revision: string;
    part_id: string;
    metric: "max_neighbor_angle";
    angle_rad: number;
    edge_length_m: number;
  };
};

export type LocalMeshEdit = {
  openCad?: boolean;
  ruleId?: string;
  target?: LocalMeshTarget;
  patch?: Partial<LocalMeshRule>;
  remove?: boolean;
  duplicate?: boolean;
};

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

function localParams(field: unknown): LocalMeshRule | null {
  if (!record(field) || field.kind !== "LocalRule" || !record(field.params)) return null;
  const { id, target } = field.params;
  if (typeof id !== "string" || !record(target) || typeof target.kind !== "string") return null;
  return field.params as LocalMeshRule;
}

export function readLocalMeshRules(sizeFields: unknown): LocalMeshRule[] {
  return Array.isArray(sizeFields)
    ? sizeFields.map(localParams).filter((rule): rule is LocalMeshRule => rule !== null)
    : [];
}

const positive = (n: unknown): n is number => typeof n === "number" && Number.isFinite(n) && n > 0;
const text = (value: unknown) => typeof value === "string" && value.trim().length > 0;
const vector = (v: unknown): v is MeshVector => Array.isArray(v) && v.length === 3 && v.every(Number.isFinite);
function crossingIndices(id: unknown): number[] | null {
  if (typeof id !== "string") return null;
  const match = /^L(0|[1-9]\d{0,3}):R(0|[1-9]\d{0,3})\/L(0|[1-9]\d{0,3}):R(0|[1-9]\d{0,3})$/.exec(id);
  if (!match) return null;
  const indices = match.slice(1).map(Number);
  return indices[0] + 1 === indices[2] ? indices : null;
}

export function isCrossingId(id: unknown): boolean {
  return !!crossingIndices(id);
}

/** Resolve by stable index range, without expanding all pairs on every edit. */
export function crossingSelection(rule: LocalMeshRule, p: WoodpileParams) {
  const t = rule.target;
  if ((t.layer ?? 0) >= p.layers - 1) return { error: "Select two existing adjacent layers.", count: 0 };
  const ids = [...(rule.exclude ?? []), ...Object.keys(rule.overrides ?? {})];
  if (t.kind === "crossing") ids.push(t.hit_id ?? "");
  for (const id of ids) {
    const indices = crossingIndices(id);
    if (!indices || indices[2] >= p.layers || indices[1] >= p.rods_per_layer ||
        indices[3] >= p.rods_per_layer || (t.layer !== undefined && t.layer !== indices[0]) ||
        (t.kind === "crossing" && t.hit_id !== id)) {
      return { error: "Crossing " + id + " is outside the selection. Rebind the rule.", count: 0 };
    }
  }
  const total = t.kind === "crossing" ? 1 : (t.layer == null ? p.layers - 1 : 1) * p.rods_per_layer ** 2;
  return { error: null, count: total - (rule.exclude?.length ?? 0) };
}

type RuleOwner = {
  id: string;
  geometry?: Record<string, unknown> | null;
  regions?: readonly { region_id?: string; enabled?: boolean }[];
};

export function ownerWoodpile(owner?: RuleOwner): WoodpileParams | null {
  let geo = owner?.geometry;
  for (let depth=0; geo && depth <= 8; depth++) {
    const kind = String(geo.geometry_kind ?? geo.kind).toLowerCase();
    const params: unknown = geo.geometry_params ?? geo.params;
    if (kind === "woodpile") return readWoodpileParams(record(params) ? params : geo);
    if (!["translate","transform"].includes(kind) || !record(params)) break;
    const child: unknown = params.child ?? params.base;
    if (!record(child)) break;
    geo = child;
  }
  return null;
}

function validateWoodpileBinding(rule: LocalMeshRule, owner?: RuleOwner): string | null {
  const t = rule.target;
  if (!["crossing", "layers", "caps", "wall"].includes(t.kind)) return null;
  const p = ownerWoodpile(owner);
  if (!p) return "This target needs a parametric Woodpile. Select another target or disable the rule.";
  if (t.kind === "wall") {
    return p.shell_thickness || t.thickness ? null : "Enter a wall thickness for solid rods.";
  }
  if (t.kind === "caps") return (t.layer ?? 0) < p.layers ? null : "The selected layer is missing.";
  const selection = crossingSelection(rule, p);
  if (selection.error) return selection.error;
  const { state, inner_state } = woodpileMetrics(p);
  if (inner_state !== t.inner_state) return "Inner contact changed. Rebind the geometry state or disable the rule.";
  if (state !== t.state) return "Contact changed to " + state + ". Rebind the geometry state or disable the rule.";
  return null;
}

function validateTarget(t: LocalMeshTarget, ownerId?: string): string | null {
  if (!Object.hasOwn(localMeshTargetNames, t.kind)) return "Unsupported target type.";
  if (["box", "ball", "cylinder", "point", "edge", "surface"].includes(t.kind) && !vector(t.center)) {
    return "Provide three finite center coordinates.";
  }
  if (t.kind === "box" && (!vector(t.size) || !t.size.every(positive))) return "Box sizes must be positive.";
  if (t.kind === "cylinder" && !positive(t.height)) return "Cylinder height must be positive.";
  if (["cylinder", "surface"].includes(t.kind) && (!vector(t.axis) || !Math.hypot(...t.axis))) {
    return "Provide a nonzero direction.";
  }
  if (t.kind === "edge" && (!vector(t.end) || t.end.every((x, i) => x === t.center?.[i]))) {
    return "Provide two different edge endpoints.";
  }
  if (t.first_id !== undefined || t.shared_only !== undefined) {
    if (t.kind !== "pair" || !text(t.first_id) || t.shared_only !== true || t.center !== undefined || t.radius !== undefined) {
      return "A material pair needs two objects and an unanchored shared interface.";
    }
  }
  if (t.kind === "pair") {
    if (!text(t.other_id) || t.other_id === (t.first_id ?? ownerId)) return "Select a different second object.";
    if ((t.center !== undefined || t.radius !== undefined) && (!vector(t.center) || !positive(t.radius))) {
      return "An anchored pair needs a center and a positive radius.";
    }
  }
  if ((["ball", "cylinder", "surface", "edge"].includes(t.kind) || t.radius !== undefined) && !positive(t.radius)) {
    return "Radius must be positive.";
  }
  if (t.thickness !== undefined && !positive(t.thickness)) return "Thickness must be positive.";
  if (t.through_thickness_elements !== undefined && (!Number.isInteger(t.through_thickness_elements) || t.through_thickness_elements < 1)) {
    return "Through-thickness count must be a positive integer.";
  }
  if (t.layer !== undefined && (!Number.isInteger(t.layer) || t.layer < 0)) return "Use a nonnegative layer index.";
  if (t.kind === "region" && !text(t.region_id)) return "Choose a region.";
  if (t.kind === "crossing" && !isCrossingId(t.hit_id)) return "Choose a crossing such as L0:R0/L1:R0.";
  if (t.zone !== undefined && !["core", "rim", "air"].includes(t.zone)) return "Choose a crossing zone.";
  if (t.inner_state !== undefined && (!["layers", "crossing"].includes(t.kind) ||
      !["overlap", "tangent", "gap"].includes(t.inner_state))) return "Choose a valid inner contact.";
  if (t.state !== undefined && !["overlap", "tangent", "gap"].includes(t.state)) return "Choose a geometry state.";
  return null;
}

/** Validate on Apply as well as in the visual editor. JSON edits use this same gate. */
export function validateLocalMeshFields(
  sizeFields: unknown, ownerId?: string, objects?: readonly RuleOwner[],
): string | null {
  if (sizeFields == null) return null;
  if (!Array.isArray(sizeFields)) return "Object mesh policy size_fields must be an array.";
  const ids = new Set<string>();
  const byId = objects && new Map(objects.map((obj) => [obj.id, obj]));
  const owner = ownerId ? byId?.get(ownerId) : undefined;
  const enabledRegions = new Set(owner?.regions?.filter((item) => item.enabled !== false).map((item) => item.region_id));
  for (const field of sizeFields) {
    if (!record(field) || field.kind !== "LocalRule") continue;
    const r = localParams(field);
    if (!r || !text(r.id)) return "Each local rule needs a stable ID and a target.";
    if (ids.has(r.id)) return "Duplicate local rule ID " + r.id;
    ids.add(r.id);
    if (!text(r.name)) return "Enter a local rule name.";
    if (typeof r.enabled !== "boolean" || !["world", "object"].includes(r.frame)) return "Invalid local rule frame or enabled flag.";
    if (!positive(r.hmax) || !Number.isFinite(r.transition) || r.transition < 0) {
      return r.name + " requires a positive size and a nonnegative transition distance.";
    }
    if (r.target.kind === "cad") {
      const problem = validateCadTarget(r.target as Partial<CadTarget>, r.hmax, r.enabled);
      if (problem) return r.name + " · " + problem;
      if (r.exclude?.length || (r.overrides && Object.keys(r.overrides).length)) {
        return "CAD exceptions belong to the target, not the Woodpile crossing list.";
      }
    }
    const error = validateTarget(r.target, ownerId);
    if (error) return r.name + " · " + error;
    if (r.enabled && objects && ownerId) {
      const t = r.target;
      if (t.kind === "pair" && t.first_id && !byId?.has(t.first_id)) {
        return r.name + " · Object " + t.first_id + " is missing. Rebind the first object or disable the rule.";
      }
      if (t.kind === "pair" && (!t.other_id || !byId?.has(t.other_id))) {
        return r.name + " · Object " + t.other_id + " is missing. Choose another object or disable the rule.";
      }
      if (t.kind === "region" && !enabledRegions.has(t.region_id)) {
        return r.name + " · Region " + t.region_id + " is missing or disabled. Rebind or disable the rule.";
      }
    }
    if (r.origin !== undefined && (!record(r.origin) || !text(r.origin.generation_id) || !["gamma", "sicn"].includes(r.origin.metric) ||
      !Number.isSafeInteger(r.origin.element_index) || r.origin.element_index < 0)) {
      return "Quality evidence requires a generation ID, metric and nonnegative element index.";
    }
    const fieldOrigin = r.field_origin;
    if (fieldOrigin !== undefined && (r.origin !== undefined || !record(fieldOrigin) ||
      fieldOrigin.metric !== "max_neighbor_angle" || !text(fieldOrigin.generation_id) ||
      !text(fieldOrigin.field_revision) || !text(fieldOrigin.part_id) ||
      !Number.isFinite(fieldOrigin.angle_rad) || fieldOrigin.angle_rad < 0 ||
      fieldOrigin.angle_rad > Math.PI || !positive(fieldOrigin.edge_length_m))) {
      return "Invalid magnetization angle evidence.";
    }
    if (r.exclude !== undefined && (!Array.isArray(r.exclude) || !r.exclude.every(isCrossingId) || new Set(r.exclude).size !== r.exclude.length)) {
      return "Use unique crossing IDs for exclusions.";
    }
    const excluded = new Set(r.exclude);
    if (r.overrides !== undefined && (!record(r.overrides) ||
      Object.entries(r.overrides).some(([id, h]) => !isCrossingId(id) || !positive(h) || excluded.has(id)))) {
      return "Overrides require a positive size for each included crossing.";
    }
    if (r.enabled && objects && ownerId) {
      const error = validateWoodpileBinding(r, owner);
      if (error) return r.name + " · " + error;
    }
  }
  return null;
}

export function defaultLocalMeshTarget(kind: LocalMeshTarget["kind"], h: number): LocalMeshTarget {
  const center: MeshVector = [0, 0, 0];
  const axis: MeshVector = [0, 0, 1];
  switch (kind) {
    case "cad": return defaultCadTarget(h);
    case "box": return { kind, center, size: [8 * h, 8 * h, 8 * h] };
    case "ball": return { kind, center, radius: 4 * h };
    case "cylinder": return { kind, center, axis, radius: 4 * h, height: 8 * h };
    case "point": return { kind, center };
    case "edge": return { kind, center, end: [8 * h, 0, 0], radius: 2 * h };
    case "surface": return { kind, center, axis, radius: 4 * h };
    case "crossing": case "layers": return { kind, zone: "core" };
    default: return { kind };
  }
}

/** Update only the selected entry, preserving extension keys, all other
 * descriptors and their order. A lost ID must never fall back to the first row.
 */
export function editLocalMeshRule(fields: readonly unknown[], edit: LocalMeshEdit, hmax = 2e-9) {
  const next = [...fields];
  if (!edit.ruleId) {
    const target = edit.target ?? edit.patch?.target ?? defaultLocalMeshTarget("box", hmax);
    const rule: LocalMeshRule = {
      name: localMeshTargetNames[target.kind] + " " + (readLocalMeshRules(fields).length + 1),
      frame: "world", enabled: true, hmax, transition: 2 * hmax, ...edit.patch,
      id: crypto.randomUUID(), target,
    };
    next.push({ kind: "LocalRule", params: rule });
    return { fields: next, activeId: rule.id };
  }
  const i = fields.findIndex((entry) => localParams(entry)?.id === edit.ruleId);
  const old = localParams(fields[i]);
  if (!old) throw new Error("The selected local rule no longer exists. Select it again.");
  const field = fields[i] as Record<string, unknown>;
  if (edit.remove) {
    next.splice(i, 1);
    return { fields: next, activeId: readLocalMeshRules(next)[0]?.id ?? null };
  }
  const rule = {
    ...old, ...edit.patch, id: old.id,
    target: edit.target ?? edit.patch?.target ?? old.target,
  };
  if (edit.duplicate) {
    rule.id = crypto.randomUUID();
    rule.name += " copy";
    next.splice(i + 1, 0, { ...field, params: rule });
  } else {
    next[i] = { ...field, params: rule };
  }
  return { fields: next, activeId: rule.id };
}

/** A finite exterior target or extra Gmsh options cannot be represented by
 * LocalRule. Leave these, derived boxes and unknown descriptors untouched. */
export function manualBoxGeometry(field: unknown): Pick<LocalMeshRule, "hmax" | "target"> | null {
  if (!record(field) || field.kind !== "Box" || !record(field.params)) return null;
  const p = field.params;
  const source = field.source ?? p.Source;
  if (source != null && source !== "object_policy_manual_box") return null;
  if (Object.keys(field).some((key) => !["kind", "source", "params"].includes(key))) return null;
  if (Object.keys(p).some((key) => !["VIn","VOut","Source","XMin","XMax","YMin","YMax","ZMin","ZMax"].includes(key))) return null;
  if (!positive(p.VIn) || !positive(p.VOut) || p.VOut < 1e22) return null;
  const min = [p.XMin, p.YMin, p.ZMin];
  const max = [p.XMax, p.YMax, p.ZMax];
  if (!vector(min) || !vector(max) || max.some((n, i) => n <= min[i])) return null;
  return {
    hmax: p.VIn,
    target: {
      kind: "box",
      center: min.map((v, i) => (v + max[i]) / 2) as MeshVector,
      size: min.map((v, i) => max[i] - v) as MeshVector,
    },
  };
}

export function migrateManualBoxes(fields: readonly unknown[]): unknown[] {
  return fields.map((field, i) => {
    const box = manualBoxGeometry(field);
    if (!box) return field;
    const params: LocalMeshRule = {
      ...box, name: "Box " + (i + 1), frame: "world", id: crypto.randomUUID(),
      enabled: true, transition: 0,
    };
    return { kind: "LocalRule", params };
  });
}

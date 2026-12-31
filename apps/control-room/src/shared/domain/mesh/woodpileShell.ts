import { computeSceneGeometryBoundsMeters, type SceneGeometryBoundsMeters } from "../geometry/sceneGeometryBounds";
import type { MeshVector } from "./localRules";

type RecordValue = Record<string, unknown>;
export type ShellProfile = {
  cap_start: number;
  cap_maximum_element_size: number;
  transition_distance: number;
  grading_half_size: MeshVector;
  interface_tolerance: number;
};
export type ShellRegion = {
  splits: number;
  outside_xy?: number;
  bounds?: [MeshVector, MeshVector];
  priority_ramp?: [number, number];
};
export type ShellRecipe = { profile: ShellProfile; regions: ShellRegion[] };

function record(value: unknown): value is RecordValue {
  return typeof value === "object" && !!value && !Array.isArray(value);
}

export function readShellPolicyText(text: string): Record<string, unknown> | null {
  try {
    const value = JSON.parse(text || "{}");
    return value && typeof value === "object" && !Array.isArray(value) ? value : null;
  } catch {
    return null;
  }
}

export function hasShellOperations(text: string): boolean {
  return readShellRecipe(readShellPolicyText(text)?.operations) !== null;
}

function vector(value: unknown, length: number): value is number[] {
  return Array.isArray(value) && value.length === length && value.every(Number.isFinite);
}

function unexpected(value: RecordValue, allowed: string[]) {
  return Object.keys(value).find(key => !allowed.includes(key));
}

/** The Python mesh builder accepts one profile followed by zero or more
 * ordered passes. Reject unrepresentable fields before serializing a draft. */
export function readShellRecipe(operations: unknown): ShellRecipe | string | null {
  if (!Array.isArray(operations) || !operations.some(op =>
    record(op) && (op.kind === "woodpile_shell" || op.kind === "refine_region"))) return null;
  const regions: ShellRegion[] = [];
  for (const [index, op] of operations.entries()) {
    const expected = index ? "refine_region" : "woodpile_shell";
    if (!record(op) || op.kind !== expected) return "Expected " + expected + " at operation " + (index + 1) + ".";
    const extra = unexpected(op, ["kind", "params"]);
    if (extra !== undefined) return expected + " does not support " + extra + ".";
    const p = op.params;
    if (!record(p)) return expected + " requires params.";
    if (!index) {
      const lengths = ["cap_start", "cap_maximum_element_size", "transition_distance", "interface_tolerance"];
      const field = unexpected(p, [...lengths, "grading_half_size"]);
      if (field !== undefined) return "Unknown woodpile_shell parameter " + field + ".";
      if (!vector(p.grading_half_size, 3)) return "grading_half_size requires three finite lengths.";
      for (const key of lengths) if (!Number.isFinite(p[key])) return key + " requires a finite length.";
      continue;
    }
    const error = "Region " + index + " · ";
    const field = unexpected(p, ["bounds", "outside_xy", "priority_ramp", "splits"]);
    if (field !== undefined) return error + "unknown parameter " + field + ".";
    if ((p.bounds == null) === (p.outside_xy == null)) return error + "choose exactly one of bounds and outside_xy.";
    if (p.bounds != null && (!Array.isArray(p.bounds) || p.bounds.length !== 2 ||
        !p.bounds.every(point => vector(point, 3)))) return error + "bounds require two finite XYZ corners.";
    if (p.outside_xy != null && !Number.isFinite(p.outside_xy)) return error + "outside_xy must be finite.";
    if (p.priority_ramp != null && !vector(p.priority_ramp, 2)) return error + "priority_ramp requires two distances.";
    if (!Number.isFinite(p.splits)) return error + "enter the number of splits.";
    regions.push(p as ShellRegion);
  }
  return { profile: operations[0].params as ShellProfile, regions };
}

function size(value: unknown): number {
  return typeof value === "number" || (typeof value === "string" && value.trim()) ? Number(value) : NaN;
}

export function shellSizingError(config: RecordValue) {
  const keys = ["mode", "operations", "build_requested", "hmin", "hmax", "minimum_element_size", "maximum_element_size"];
  for (const [key, value] of Object.entries(config)) {
    if (!keys.includes(key) && value != null && value !== "" && !(Array.isArray(value) && !value.length)) {
      return "Woodpile shell cannot be combined with " + key + ".";
    }
  }
  const max = size(config.maximum_element_size ?? config.hmax);
  const min = size(config.minimum_element_size ?? config.hmin);
  if (!(min > 0 && min <= max && Number.isFinite(max))) return "Set positive object sizes with minimum ≤ maximum.";
  if ((config.hmin && size(config.hmin) !== min) || (config.hmax && size(config.hmax) !== max)) {
    return "Resolve conflicting minimum or maximum size aliases.";
  }
  return null;
}

export function shellPolicyError(config: RecordValue): string | null {
  const shell = readShellRecipe(config.operations);
  if (!shell || typeof shell === "string") return shell;
  const sizing = shellSizingError(config);
  if (sizing) return sizing;
  const p = shell.profile;
  const min = size(config.minimum_element_size ?? config.hmin);
  const max = size(config.maximum_element_size ?? config.hmax);
  if (p.cap_maximum_element_size < min || p.cap_maximum_element_size > max) {
    return "Required order is object minimum ≤ cap_maximum_element_size ≤ object maximum.";
  }
  if (p.cap_start <= 0 || p.transition_distance <= 0) return "cap_start and transition_distance must be positive.";
  if (p.grading_half_size.some(x => x <= 0)) return "grading_half_size must be positive on each axis.";
  if (p.interface_tolerance < 0) return "interface_tolerance must be nonnegative.";
  for (const [index, region] of shell.regions.entries()) {
    const error = "Region " + (index + 1) + " · ";
    const { bounds, outside_xy, splits, priority_ramp } = region;
    if (!Number.isSafeInteger(splits) || splits < 1) return error + "splits must be a positive integer.";
    if (outside_xy != null && outside_xy <= 0) return error + "outside_xy must be positive.";
    if (bounds && bounds[0].some((lo, i) => lo > bounds[1][i])) return error + "check the lower and upper bounds.";
    if (priority_ramp && !(0 <= priority_ramp[0] && priority_ramp[0] < priority_ramp[1])) {
      return error + "priority_ramp requires 0 ≤ start < end.";
    }
  }
  return null;
}

function stack(value: unknown, depth = 0): boolean {
  if (depth > 16 || !record(value)) return false;
  const p = value.geometry_params ?? value.params;
  if (!record(p)) return false;
  switch (String(value.geometry_kind ?? value.kind).toLowerCase()) {
    case "translate":
    case "transform": return stack(p.child ?? p.base, depth + 1);
    case "union": return stack(p.a, depth + 1) && stack(p.b, depth + 1);
    case "woodpile": return p.layers === 1 && (p.mode ?? "union") === "union" && !p.shell_thickness;
    default: return false;
  }
}

/** Candidate only. Alignment and volume certification belong to Build All. */
export function shellExtent(geometry: unknown): SceneGeometryBoundsMeters | null {
  if (!record(geometry) || String(geometry.geometry_kind ?? geometry.kind).toLowerCase() !== "difference") return null;
  const p = geometry.geometry_params ?? geometry.params;
  if (!record(p) || !stack(p.base) || !stack(p.tool)) return null;
  return computeSceneGeometryBoundsMeters(p.base);
}

export type ShellBox = { center: MeshVector; size: MeshVector };
export type ShellZones = { label: string; boxes: ShellBox[] };

/** Edge midpoint envelopes in world metres. Outside XY is the complement of
 * a square. Clip it to the outer stack's extent, without overlapping corners. */
export function shellZones(shell: ShellRecipe, extent: SceneGeometryBoundsMeters, index: number): ShellZones {
  const region = shell.regions[index - 1];
  const label = index ? "Region " + index : "Cap sizing";
  const boxes: ShellBox[] = [];
  function clip(lo: MeshVector, hi: MeshVector) {
    const low = (k: number) => Math.max(extent.min[k], lo[k]);
    const high = (k: number) => Math.min(extent.max[k], hi[k]);
    const middle = (k: number) => (low(k) + high(k)) / 2;
    const size: MeshVector = [high(0) - low(0), high(1) - low(1), high(2) - low(2)];
    if (size.every(x => x >= 0)) boxes.push({ center: [middle(0), middle(1), middle(2)], size });
  }
  if (region?.bounds) {
    // An authored box is shown at its exact coordinates. A disjoint box
    // should still warn that there is no overlap with this stack.
    const [lo, hi] = region.bounds;
    if (lo.every((x, i) => x <= extent.max[i] && hi[i] >= extent.min[i])) boxes.push({
      center: [(lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2, (lo[2] + hi[2]) / 2],
      size: [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]],
    });
  } else {
    const r = region?.outside_xy ?? shell.profile.cap_start;
    const [x0, y0, z0] = extent.min;
    const [x1, y1, z1] = extent.max;
    if (x0 < -r) clip([x0, y0, z0], [-r, y1, z1]);
    if (x1 > r) clip([r, y0, z0], [x1, y1, z1]);
    if (y0 < -r) clip([-r, y0, z0], [r, -r, z1]);
    if (y1 > r) clip([-r, r, z0], [r, y1, z1]);
  }
  return { label, boxes };
}

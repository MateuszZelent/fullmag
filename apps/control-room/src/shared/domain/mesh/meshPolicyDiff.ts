import type { JsonObject } from "@/kernel/api/apiTypes";

export type MeshPolicyDiffScope = "airbox" | "object" | "region" | "shared-domain";
export type MeshPolicyDiffState =
  | "added"
  | "changed"
  | "realized-drift"
  | "removed"
  | "unchanged";
export type MeshPolicyDiffImpact =
  | "airbox"
  | "backend"
  | "cost"
  | "general"
  | "geometry"
  | "optimizer"
  | "order"
  | "quality"
  | "region"
  | "resolution"
  | "topology";

export interface MeshPolicyDiffRow {
  currentValue: string;
  draftValue: string;
  impact: MeshPolicyDiffImpact;
  label: string;
  path: string;
  realizedValue: string;
  scope: MeshPolicyDiffScope;
  scopeLabel?: string;
  state: MeshPolicyDiffState;
}

export interface MeshPolicyDiffInput {
  current?: JsonObject | null;
  draft?: JsonObject | null;
  impacts?: Partial<Record<string, MeshPolicyDiffImpact>>;
  labels?: Partial<Record<string, string>>;
  realized?: JsonObject | null;
  scope: MeshPolicyDiffScope;
  scopeLabel?: string;
}

const MISSING = Symbol("missing");

type FlatValue = string | number | boolean | null | typeof MISSING;

/**
 * Internal/plumbing metadata keys emitted by backend policy responses that
 * represent transport/presence state rather than user-authored mesh settings.
 */
const IGNORED_DIFF_LEAF_KEYS = new Set([
  "build_requested",
  "config_synchronized",
  "geometry",
  "geometry_name",
  "object_id",
  "object_name",
  "present",
  "revision",
  "schema_version",
  "source",
]);

function isIgnoredDiffPath(path: string): boolean {
  const leaf = (path.split(".").at(-1) ?? path).toLowerCase();
  if (IGNORED_DIFF_LEAF_KEYS.has(leaf)) return true;
  if (leaf.startsWith("resolved_")) return true;
  return false;
}

function isEmptyFlatValue(value: FlatValue): boolean {
  if (value === MISSING || value === null) return true;
  if (typeof value === "string" && value.trim().length === 0) return true;
  return false;
}

function flatten(
  value: unknown,
  prefix = "",
  output = new Map<string, FlatValue>(),
): Map<string, FlatValue> {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    if (prefix.length > 0 && !isIgnoredDiffPath(prefix)) {
      output.set(prefix, primitiveValue(value));
    }
    return output;
  }

  for (const [key, nested] of Object.entries(value)) {
    const path = prefix.length > 0 ? `${prefix}.${key}` : key;
    if (isIgnoredDiffPath(path)) continue;
    // Compare ordered mesh operations by their individual settings.
    if (key === "operations" && Array.isArray(nested) && nested.length) {
      nested.forEach((op, index) => flatten(op, `${path}[${index + 1}]`, output));
    } else if (nested && typeof nested === "object" && !Array.isArray(nested)) {
      flatten(nested, path, output);
    } else {
      output.set(path, primitiveValue(nested));
    }
  }
  return output;
}

function primitiveValue(value: unknown): FlatValue {
  if (value === undefined || value === null) return MISSING;
  if (Array.isArray(value) && value.length === 0) return MISSING;
  if (
    typeof value === "string" ||
    typeof value === "number" ||
    typeof value === "boolean"
  ) {
    return value;
  }
  return JSON.stringify(value);
}

function numericEquivalent(value: FlatValue): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed.length === 0) return null;
  const number = Number(trimmed);
  return Number.isFinite(number) ? number : null;
}

function equivalent(left: FlatValue, right: FlatValue): boolean {
  if (isEmptyFlatValue(left) && isEmptyFlatValue(right)) return true;
  if (isEmptyFlatValue(left) || isEmptyFlatValue(right)) return false;
  const leftNumber = numericEquivalent(left);
  const rightNumber = numericEquivalent(right);
  if (leftNumber !== null && rightNumber !== null) {
    return Object.is(leftNumber, rightNumber);
  }
  return Object.is(left, right);
}

function displayValue(value: FlatValue): string {
  if (isEmptyFlatValue(value)) return "unset";
  return String(value);
}

function impactForPath(
  path: string,
  scope: MeshPolicyDiffScope,
  impacts: MeshPolicyDiffInput["impacts"],
): MeshPolicyDiffImpact {
  const explicit = impacts?.[path];
  if (explicit) return explicit;
  const lower = path.toLowerCase();
  const leaf = lower.split(".").at(-1) ?? lower;
  if (leaf === "order") return "order";
  if (
    lower.includes("mesh_strategy") ||
    lower.includes("topology") ||
    lower.includes("element_family") ||
    lower.includes("through_thickness") ||
    lower.includes("exact_layer_count") ||
    lower.includes("transition_policy") ||
    lower.includes("sweep_")
  ) {
    return "topology";
  }
  if (
    lower.includes("hmax") ||
    lower.includes("hmin") ||
    lower.includes("element_size") ||
    lower.includes("growth") ||
    lower.includes("resolution") ||
    lower.includes("size_field") ||
    lower.includes("size_preset") ||
    lower.includes("size_factor") ||
    lower.includes("curvature") ||
    lower.includes("narrow_region") ||
    lower.includes("transition_distance") ||
    lower.includes("boundary_layer") ||
    lower.includes("surface_sampling") ||
    lower.includes("core_relaxation")
  ) {
    return "resolution";
  }
  if (
    lower.includes("algorithm") ||
    lower.includes("optimize") ||
    lower.includes("smoothing") ||
    lower.includes("calibrate_for")
  ) {
    return "optimizer";
  }
  if (lower.includes("quality")) return "quality";
  if (
    scope === "airbox" ||
    lower.includes("airbox_") ||
    lower.includes("padding") ||
    lower.includes("center") ||
    leaf === "size" ||
    leaf === "mode" ||
    leaf === "shape" ||
    lower.startsWith("universe.")
  ) {
    return "airbox";
  }
  if (
    scope === "region" ||
    lower.startsWith("regions.") ||
    lower.includes("realization_policy")
  ) {
    return "region";
  }
  return "general";
}

function stateForValues(
  current: FlatValue,
  draft: FlatValue,
  realized: FlatValue,
): MeshPolicyDiffState {
  const currentEmpty = isEmptyFlatValue(current);
  const draftEmpty = isEmptyFlatValue(draft);
  const realizedEmpty = isEmptyFlatValue(realized);
  if (currentEmpty && draftEmpty) return "unchanged";
  if (currentEmpty && !draftEmpty) return "added";
  if (!currentEmpty && draftEmpty) return "removed";
  if (!equivalent(current, draft)) return "changed";
  if (!realizedEmpty && !equivalent(draft, realized)) {
    return "realized-drift";
  }
  return "unchanged";
}

export function diffMeshPolicies(input: MeshPolicyDiffInput): MeshPolicyDiffRow[] {
  const current = flatten(input.current ?? {});
  const draft = flatten(input.draft ?? {});
  const realized = flatten(input.realized ?? {});
  const paths = [...new Set([...current.keys(), ...draft.keys(), ...realized.keys()])]
    .toSorted((left, right) => left.localeCompare(right));

  return paths.map((path) => {
    const currentValue = current.get(path) ?? MISSING;
    const draftValue = draft.get(path) ?? MISSING;
    const realizedValue = realized.get(path) ?? MISSING;
    return {
      currentValue: displayValue(currentValue),
      draftValue: displayValue(draftValue),
      impact: impactForPath(path, input.scope, input.impacts),
      label: input.labels?.[path] ?? path,
      path,
      realizedValue: displayValue(realizedValue),
      scope: input.scope,
      ...(input.scopeLabel ? { scopeLabel: input.scopeLabel } : {}),
      state: stateForValues(currentValue, draftValue, realizedValue),
    };
  });
}

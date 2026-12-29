export const MU0_T_PER_APM = 4 * Math.PI * 1e-7;

export const MAX_SWEEP_AXIS_SAMPLES = 10_000;
export const MAX_SWEEP_TOTAL_CASES = 10_000;
export const MAX_SWEEP_WORKERS = 32;

export const SWEEP_AXIS_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;
export const SWEEP_SHA256_HEX_RE = /^[0-9a-fA-F]{64}$/;

export const CANONICAL_SWEEP_SI_UNITS = [
  "A/m",
  "rad/m",
  "Hz",
  "rad",
  "m",
  "A/m^2",
  "J/m^3",
  "J/m^2",
  "K",
  "1",
] as const;

export type CanonicalSweepSiUnit = (typeof CANONICAL_SWEEP_SI_UNITS)[number];

export type StudyPipelineSweepAxisGenerator =
  | {
      kind: "linspace";
      start_si: number;
      stop_si: number;
      count: number;
    }
  | {
      kind: "logspace";
      start_si: number;
      stop_si: number;
      count: number;
    }
  | {
      kind: "explicit_list";
      values_si: number[];
    }
  | {
      kind: "symmetric_loop";
      peak_si: number;
      points_per_branch: number;
    };

export interface StudyPipelineSweepAxisSnapshot {
  name: string;
  target_path: string;
  expression?: string | null;
  generator: StudyPipelineSweepAxisGenerator;
  si_unit: string;
  display_unit?: string | null;
  values_si: number[];
}

export type StudyPipelineSweepCombinator = "product" | "zip";

export interface StudyPipelineSweepCarryPort {
  from_stage_id: string;
  from_port: string;
  to_stage_id: string;
  to_port: string;
}

export type StudyPipelineSweepInitialSeed =
  | { kind: "authored_initial_state" }
  | {
      kind: "pinned_artifact";
      artifact_id: string;
      content_sha256: string;
    };

export type StudyPipelineSweepStatePolicy =
  | {
      kind: "independent";
      seed?: StudyPipelineSweepInitialSeed;
    }
  | {
      kind: "continuation";
      carry_ports?: StudyPipelineSweepCarryPort[];
      rollback_supervisor?: Record<string, unknown> | null;
    }
  | {
      kind: "pipelined_continuation";
      carry_ports?: StudyPipelineSweepCarryPort[];
      rollback_supervisor?: Record<string, unknown> | null;
      sequential_prefix_until_stage_id: string;
    };

export type StudyPipelineSweepInvalidationScope =
  | "spectral_only"
  | "equilibrium_fixed_mesh"
  | "geometry_and_mesh";

export type ResolvedSweepInvalidationScope =
  | StudyPipelineSweepInvalidationScope
  | "unknown";

export type StudyPipelineModalFieldRetentionKind =
  | "all"
  | "top_modes"
  | "stride"
  | "spectrum_only";

export interface StudyPipelineModalFieldRetentionPolicy {
  policy: StudyPipelineModalFieldRetentionKind;
  top_k?: number | null;
  stride?: number | null;
  store_equilibrium_m: boolean;
}

export interface StudyPipelineAdaptiveBisectionPolicy {
  enabled: boolean;
  max_depth: number;
  max_additional_cases: number;
  min_step_si?: number | null;
  overlap_trigger_threshold: number;
  equilibrium_jump_trigger: number;
  soft_mode_frequency_hz?: number | null;
  holonomy_trigger: boolean;
}

export interface StudyPipelineSweepComputeRouting {
  default: string;
  stage_kind_routes?: Record<string, string>;
  max_workers?: number | null;
}

export interface SweepExpandedCaseRow {
  caseIndex: number;
  caseId: string;
  tupleIndices: readonly number[];
  axisValuesSi: Readonly<Record<string, number>>;
  stateLabel: string;
  retain3DField: boolean;
  retentionLabel: string;
}

export interface SweepAxisGeneratorLengthResult {
  len: number;
  error: string | null;
}

export function expectedSweepAxisGeneratorLen(
  generator: StudyPipelineSweepAxisGenerator,
): SweepAxisGeneratorLengthResult {
  let len = 0;
  switch (generator.kind) {
    case "linspace":
      if (!Number.isInteger(generator.count) || generator.count < 1) {
        return { len: 0, error: "linspace count must be an integer >= 1." };
      }
      len = generator.count;
      break;
    case "logspace":
      if (!Number.isInteger(generator.count) || generator.count < 1) {
        return { len: 0, error: "logspace count must be an integer >= 1." };
      }
      len = generator.count;
      break;
    case "explicit_list":
      if (!Array.isArray(generator.values_si) || generator.values_si.length === 0) {
        return { len: 0, error: "explicit_list values_si must not be empty." };
      }
      len = generator.values_si.length;
      break;
    case "symmetric_loop":
      if (!Number.isInteger(generator.points_per_branch) || generator.points_per_branch < 2) {
        return { len: 0, error: "symmetric_loop points_per_branch must be an integer >= 2." };
      }
      len = generator.points_per_branch * 2 - 1;
      break;
  }

  if (len > MAX_SWEEP_AXIS_SAMPLES) {
    return {
      len,
      error: `Sweep axis sample count ${len} exceeds maximum allowed ${MAX_SWEEP_AXIS_SAMPLES}.`,
    };
  }
  return { len, error: null };
}

export function expandSweepAxisGeneratorValuesSi(
  generator: StudyPipelineSweepAxisGenerator,
): { values: number[]; error: string | null } {
  const lengthCheck = expectedSweepAxisGeneratorLen(generator);
  if (lengthCheck.error) {
    return { values: [], error: lengthCheck.error };
  }

  switch (generator.kind) {
    case "linspace": {
      const { start_si, stop_si, count } = generator;
      if (!Number.isFinite(start_si) || !Number.isFinite(stop_si)) {
        return { values: [], error: "linspace start_si and stop_si must be finite." };
      }
      if (count === 1) return { values: [start_si], error: null };
      const denom = count - 1;
      const out: number[] = [];
      for (let i = 0; i < count; i += 1) {
        const value =
          i === 0
            ? start_si
            : i + 1 === count
              ? stop_si
              : start_si + (stop_si - start_si) * (i / denom);
        if (!Number.isFinite(value)) {
          return { values: [], error: `linspace produced non-finite value at index ${i}.` };
        }
        out.push(value);
      }
      return { values: out, error: null };
    }
    case "logspace": {
      const { start_si, stop_si, count } = generator;
      if (!Number.isFinite(start_si) || !Number.isFinite(stop_si)) {
        return { values: [], error: "logspace start_si and stop_si must be finite." };
      }
      if (start_si <= 0 || stop_si <= 0) {
        return {
          values: [],
          error: "logspace start_si and stop_si must be strictly positive.",
        };
      }
      if (count === 1) return { values: [start_si], error: null };
      const logStart = Math.log(start_si);
      const logStop = Math.log(stop_si);
      const denom = count - 1;
      const out: number[] = [];
      for (let i = 0; i < count; i += 1) {
        const value =
          i === 0
            ? start_si
            : i + 1 === count
              ? stop_si
              : Math.exp(logStart + (logStop - logStart) * (i / denom));
        if (!Number.isFinite(value)) {
          return { values: [], error: `logspace produced non-finite value at index ${i}.` };
        }
        out.push(value);
      }
      return { values: out, error: null };
    }
    case "explicit_list": {
      for (let i = 0; i < generator.values_si.length; i += 1) {
        if (!Number.isFinite(generator.values_si[i])) {
          return { values: [], error: `explicit_list values_si[${i}] must be finite.` };
        }
      }
      return { values: [...generator.values_si], error: null };
    }
    case "symmetric_loop": {
      const { peak_si, points_per_branch } = generator;
      if (!Number.isFinite(peak_si) || peak_si <= 0) {
        return {
          values: [],
          error: "symmetric_loop peak_si must be finite and strictly positive.",
        };
      }
      const denom = points_per_branch - 1;
      const out: number[] = [];
      // Descending branch: +peak_si -> -peak_si
      for (let i = 0; i < points_per_branch; i += 1) {
        const value =
          i === 0
            ? peak_si
            : i + 1 === points_per_branch
              ? -peak_si
              : peak_si * (1 - 2 * (i / denom));
        if (!Number.isFinite(value)) {
          return {
            values: [],
            error: `symmetric_loop produced non-finite value at descending index ${i}.`,
          };
        }
        out.push(value);
      }
      // Ascending branch: -peak_si -> +peak_si (skipping duplicate turnaround vertex)
      for (let i = 1; i < points_per_branch; i += 1) {
        const value =
          i + 1 === points_per_branch
            ? peak_si
            : peak_si * (2 * (i / denom) - 1);
        if (!Number.isFinite(value)) {
          return {
            values: [],
            error: `symmetric_loop produced non-finite value at ascending index ${i}.`,
          };
        }
        out.push(value);
      }
      return { values: out, error: null };
    }
  }
}

export function resolveAxisSampleCount(axis: StudyPipelineSweepAxisSnapshot): number {
  const gen = expectedSweepAxisGeneratorLen(axis.generator);
  if (!gen.error && gen.len > 0) return gen.len;
  return axis.values_si.length;
}

export function resolveAxisValuesSi(axis: StudyPipelineSweepAxisSnapshot): number[] {
  const expanded = expandSweepAxisGeneratorValuesSi(axis.generator);
  if (!expanded.error && expanded.values.length > 0) {
    return expanded.values;
  }
  return axis.values_si.filter((v) => Number.isFinite(v));
}

export function computeSweepAxisCaseCount(
  axes: readonly StudyPipelineSweepAxisSnapshot[],
  combinator: StudyPipelineSweepCombinator,
): { count: number; error: string | null } {
  if (axes.length === 0) {
    return { count: 0, error: "At least one sweep axis must be declared." };
  }

  const lengths: number[] = [];
  for (const axis of axes) {
    const expanded = expandSweepAxisGeneratorValuesSi(axis.generator);
    if (expanded.error) {
      return {
        count: 0,
        error: `Axis '${axis.name || "unnamed"}': ${expanded.error}`,
      };
    }
    lengths.push(expanded.values.length);
  }

  if (combinator === "zip") {
    const first = lengths[0] ?? 0;
    for (let i = 1; i < axes.length; i += 1) {
      if (lengths[i] !== first) {
        return {
          count: 0,
          error: `Zip combinator requires equal axis lengths: expected ${first}, axis '${axes[i]?.name ?? i}' has ${lengths[i]}.`,
        };
      }
    }
    return { count: first, error: null };
  }

  let total = 1;
  for (const len of lengths) {
    total *= len;
    if (!Number.isSafeInteger(total) || total > MAX_SWEEP_TOTAL_CASES) {
      return {
        count: total,
        error: `Sweep expands to ${total} cases, exceeding the maximum cap of ${MAX_SWEEP_TOTAL_CASES}.`,
      };
    }
  }
  return { count: total, error: null };
}

export interface SweepAxesValidationResult {
  valid: boolean;
  totalCases: number;
  errors: string[];
}

/**
 * Full structural and physical-domain validation for `SweepLoopNode::axes`
 * and `combinator`, matching `builder.rs` and `sweep_invalidation.rs`.
 */
export function validateSweepAxes(
  axes: readonly StudyPipelineSweepAxisSnapshot[],
  combinator: StudyPipelineSweepCombinator,
): SweepAxesValidationResult {
  const errors: string[] = [];
  if (axes.length === 0) {
    return {
      valid: false,
      totalCases: 0,
      errors: ["At least one sweep axis must be declared."],
    };
  }

  const seenNames = new Set<string>();
  const lengths: number[] = [];

  for (let i = 0; i < axes.length; i += 1) {
    const axis = axes[i]!;
    const label = axis.name.trim() || `#${i + 1}`;
    if (!SWEEP_AXIS_NAME_RE.test(axis.name)) {
      errors.push(
        `Axis '${label}' name must be a valid ASCII identifier matching [A-Za-z_][A-Za-z0-9_]*.`,
      );
    } else if (seenNames.has(axis.name)) {
      errors.push(`Duplicate sweep axis name '${axis.name}'.`);
    } else {
      seenNames.add(axis.name);
    }

    const pathResult = classifySweepTargetPathWithError(axis.target_path);
    if (pathResult.error) {
      errors.push(`Axis '${label}' target_path: ${pathResult.error}`);
    }

    const expanded = expandSweepAxisGeneratorValuesSi(axis.generator);
    if (expanded.error) {
      errors.push(`Axis '${label}': ${expanded.error}`);
    } else {
      lengths.push(expanded.values.length);
    }
  }

  let totalCases = 0;
  if (lengths.length === axes.length) {
    const countRes = computeSweepAxisCaseCount(axes, combinator);
    totalCases = countRes.count;
    if (countRes.error) {
      errors.push(countRes.error);
    }
  }

  return {
    valid: errors.length === 0,
    totalCases,
    errors,
  };
}

/**
 * Normalizes UI display unit strings to canonical ASCII wire strings accepted
 * by Python `fullmag.model.sweep.resolve_sweep_unit`.
 */
export function normalizeWireDisplayUnit(unit: string | null | undefined): string {
  const trimmed = (unit ?? "").trim();
  if (trimmed === "µm") return "um";
  if (trimmed === "rad/µm") return "rad/um";
  if (trimmed === "µT") return "uT";
  return trimmed;
}

/** Human-readable typography label for an ASCII wire display unit. */
export function formatDisplayUnitUiLabel(unit: string): string {
  const wire = normalizeWireDisplayUnit(unit);
  if (wire === "um") return "µm";
  if (wire === "rad/um") return "rad/µm";
  if (wire === "uT") return "µT";
  return wire;
}

export function displayUnitToSiFactor(
  siUnit: string,
  displayUnit?: string | null,
): number {
  const display = normalizeWireDisplayUnit(displayUnit ?? siUnit);
  if (siUnit === "A/m") {
    if (display === "mT") return 1e-3 / MU0_T_PER_APM;
    if (display === "T") return 1 / MU0_T_PER_APM;
    if (display === "uT") return 1e-6 / MU0_T_PER_APM;
    if (display === "Oe") return 1e3 / (4 * Math.PI);
    if (display === "kOe") return 1e6 / (4 * Math.PI);
    if (display === "kA/m") return 1e3;
    if (display === "MA/m") return 1e6;
    return 1;
  }
  if (siUnit === "rad") {
    if (display === "deg") return Math.PI / 180;
    return 1;
  }
  if (siUnit === "Hz") {
    if (display === "GHz") return 1e9;
    if (display === "MHz") return 1e6;
    if (display === "kHz") return 1e3;
    return 1;
  }
  if (siUnit === "rad/m") {
    if (display === "rad/um") return 1e6;
    if (display === "rad/nm") return 1e9;
    return 1;
  }
  if (siUnit === "m") {
    if (display === "nm") return 1e-9;
    if (display === "um") return 1e-6;
    if (display === "mm") return 1e-3;
    return 1;
  }
  if (siUnit === "J/m^3") {
    if (display === "kJ/m^3") return 1e3;
    if (display === "MJ/m^3") return 1e6;
    return 1;
  }
  if (siUnit === "J/m^2") {
    if (display === "mJ/m^2") return 1e-3;
    return 1;
  }
  return 1;
}

export function siToDisplayValue(
  valueSi: number,
  siUnit: string,
  displayUnit?: string | null,
): number {
  const factor = displayUnitToSiFactor(siUnit, displayUnit);
  return factor === 0 ? valueSi : valueSi / factor;
}

export function displayToSiValue(
  displayValue: number,
  siUnit: string,
  displayUnit?: string | null,
): number {
  return displayValue * displayUnitToSiFactor(siUnit, displayUnit);
}

/** Canonical ASCII wire `display_unit` choices compatible with `sweep.py`. */
export function displayUnitsForSiUnit(siUnit: string): readonly string[] {
  switch (siUnit) {
    case "A/m":
      return ["mT", "T", "uT", "Oe", "kOe", "kA/m", "MA/m", "A/m"];
    case "rad":
      return ["deg", "rad"];
    case "Hz":
      return ["GHz", "MHz", "kHz", "Hz"];
    case "rad/m":
      return ["rad/um", "rad/nm", "rad/m"];
    case "m":
      return ["nm", "um", "mm", "m"];
    case "J/m^3":
      return ["kJ/m^3", "MJ/m^3", "J/m^3"];
    case "J/m^2":
      return ["mJ/m^2", "J/m^2"];
    default:
      return [siUnit];
  }
}

export function formatCompactNumber(value: number): string {
  if (!Number.isFinite(value)) return "—";
  const normalized = Math.abs(value) < 1e-12 ? 0 : value;
  const abs = Math.abs(normalized);
  if (abs === 0) return "0";
  if (abs >= 1e5 || abs < 1e-3) return normalized.toExponential(3);
  return Number(normalized.toPrecision(5)).toString();
}

export function formatSweepAxisDisplayValue(
  valueSi: number,
  siUnit: string,
  displayUnit?: string | null,
): { displayText: string; siText: string; unitLabel: string; wireUnit: string } {
  const wireUnit = normalizeWireDisplayUnit(displayUnit ?? siUnit) || siUnit;
  const unitLabel = formatDisplayUnitUiLabel(wireUnit);
  const displayVal = siToDisplayValue(valueSi, siUnit, wireUnit);
  return {
    displayText: `${formatCompactNumber(displayVal)} ${unitLabel}`,
    siText: `${formatCompactNumber(valueSi)} ${siUnit}`,
    unitLabel,
    wireUnit,
  };
}

function stripIndexSuffixStrict(segment: string): { base: string | null; error: string | null } {
  const bracketPos = segment.indexOf("[");
  if (bracketPos >= 0) {
    if (!segment.endsWith("]")) {
      return { base: null, error: "unclosed bracket expression in target_path segment." };
    }
    const base = segment.slice(0, bracketPos);
    const inner = segment.slice(bracketPos + 1, -1);
    if (!base || !inner || inner.includes("[") || inner.includes("]")) {
      return { base: null, error: "malformed bracket index in target_path segment." };
    }
    return { base, error: null };
  }
  if (segment.includes("]")) {
    return { base: null, error: "unexpected ']' in target_path segment." };
  }
  return { base: segment, error: null };
}

/**
 * Classifies a sweep axis `target_path` fail-closed identically to Rust
 * `crates/fullmag-plan/src/sweep_invalidation.rs::classify_target_path`.
 */
export function classifySweepTargetPathWithError(
  targetPath: string,
): { scope: ResolvedSweepInvalidationScope; error: string | null } {
  const trimmed = targetPath.trim();
  if (!trimmed) {
    return { scope: "unknown", error: "target_path must not be empty." };
  }
  if (/\s/.test(trimmed)) {
    return { scope: "unknown", error: "target_path must not contain whitespace." };
  }
  const rawSegments = trimmed.split(".");
  if (rawSegments.some((seg) => seg.length === 0)) {
    return { scope: "unknown", error: "target_path contains an empty path segment." };
  }

  const base: string[] = [];
  for (const seg of rawSegments) {
    const stripped = stripIndexSuffixStrict(seg);
    if (stripped.error || !stripped.base) {
      return { scope: "unknown", error: stripped.error ?? "malformed segment." };
    }
    base.push(stripped.base);
  }

  // 1. SpectralOnly
  const isSpectral =
    base[0] === "k_sampling" ||
    (base[0] === "eigen" &&
      base.length >= 2 &&
      (base[1]!.startsWith("k_") ||
        base[1] === "k_sampling" ||
        base[1] === "frequency_hz")) ||
    (base[0] === "frequency_hz" && base.length === 1) ||
    (base[0] === "drive" &&
      base.length >= 2 &&
      (base[1]!.startsWith("frequency") ||
        base[1]!.startsWith("rf_drive_amplitude"))) ||
    base[0] === "rf_drive_amplitude" ||
    base[0] === "small_signal_excitation" ||
    (base[0] === "frequency_response" &&
      base.length >= 2 &&
      (base[1]!.startsWith("frequency") || base[1] === "drive"));
  if (isSpectral) return { scope: "spectral_only", error: null };

  // 2. GeometryAndMesh
  const isGeometryAndMesh =
    (base[0] === "geometry" && base.length >= 2) ||
    (base[0] === "mesh" && base.length >= 2) ||
    (base[0] === "objects" &&
      base.length >= 3 &&
      (base[2]!.startsWith("size") ||
        base[2]!.startsWith("radius") ||
        base[2]!.startsWith("thickness") ||
        base[2]!.startsWith("transform"))) ||
    (base[0] === "regions" && base.length >= 3 && base[2]!.startsWith("bounds"));
  if (isGeometryAndMesh) return { scope: "geometry_and_mesh", error: null };

  // 3. EquilibriumFixedMesh
  const isEquilibriumFixedMesh =
    (base[0] === "interactions" &&
      base.length >= 3 &&
      (base[1] === "zeeman" ||
        base[1] === "dmi" ||
        base[1] === "anisotropy" ||
        base[1] === "exchange")) ||
    (base[0] === "zeeman" && base.length >= 2) ||
    ((base[0] === "material" || base[0] === "materials") && base.length >= 2) ||
    (base[0] === "objects" && base.length >= 4 && base[2] === "material") ||
    (base[0] === "dmi" && base.length >= 2) ||
    (base[0] === "anisotropy" && base.length >= 2) ||
    base[0]!.startsWith("current_density") ||
    base[0]!.startsWith("temperature") ||
    base[0]!.startsWith("b_ext") ||
    base[0]!.startsWith("h_ext");
  if (isEquilibriumFixedMesh) {
    return { scope: "equilibrium_fixed_mesh", error: null };
  }

  // Fail closed for unrecognized target paths
  return {
    scope: "unknown",
    error: `unrecognized sweep target_path '${targetPath}'; cannot determine invalidation scope safely.`,
  };
}

export function classifySweepTargetPath(
  targetPath: string,
): ResolvedSweepInvalidationScope {
  return classifySweepTargetPathWithError(targetPath).scope;
}

const SCOPE_SEVERITY: Record<StudyPipelineSweepInvalidationScope, number> = {
  spectral_only: 0,
  equilibrium_fixed_mesh: 1,
  geometry_and_mesh: 2,
};

export function inferSweepInvalidationScope(
  axes: readonly StudyPipelineSweepAxisSnapshot[],
  explicitScope?: StudyPipelineSweepInvalidationScope | null,
): ResolvedSweepInvalidationScope {
  if (explicitScope) return explicitScope;
  if (axes.length === 0) return "unknown";
  let worst: StudyPipelineSweepInvalidationScope = "spectral_only";
  for (const axis of axes) {
    const scope = classifySweepTargetPath(axis.target_path);
    if (scope === "unknown") return "unknown";
    if (SCOPE_SEVERITY[scope] > SCOPE_SEVERITY[worst]) {
      worst = scope;
    }
  }
  return worst;
}

export function formatInvalidationScopeLabel(
  scope: ResolvedSweepInvalidationScope,
): string {
  switch (scope) {
    case "spectral_only":
      return "Spectral";
    case "equilibrium_fixed_mesh":
      return "Equilibrium (fixed mesh)";
    case "geometry_and_mesh":
      return "Geometry + Mesh";
    case "unknown":
      return "Unrecognized target";
  }
}

export function formatStatePolicyLabel(
  policy: StudyPipelineSweepStatePolicy,
): string {
  switch (policy.kind) {
    case "independent":
      return "Independent";
    case "continuation":
      return "Continuation";
    case "pipelined_continuation":
      return "Pipelined";
  }
}

export function formatFieldRetentionLabel(
  retention: StudyPipelineModalFieldRetentionPolicy,
): string {
  switch (retention.policy) {
    case "all":
      return "All 3D";
    case "top_modes":
      return `Top ${retention.top_k ?? 1}`;
    case "stride":
      return `Stride ${retention.stride ?? 1}`;
    case "spectrum_only":
      return "Spectrum only";
  }
}

export function formatSweepPolicyBadge(
  policy: StudyPipelineSweepStatePolicy,
  totalCases: number,
  enabled = true,
): string {
  const prefix =
    policy.kind === "independent"
      ? "Parallel"
      : policy.kind === "pipelined_continuation"
        ? "Pipelined"
        : "Continuation";
  const base = `${prefix} · ${totalCases}`;
  return enabled ? base : `${base} · disabled`;
}

export function formatSweepLoopDefaultLabel(
  axes: readonly StudyPipelineSweepAxisSnapshot[],
  totalCases: number,
): string {
  const primaryName = axes[0]?.name?.trim() || "param";
  return `Loop (${primaryName}, ${totalCases} pts)`;
}

function isFieldAxis(axis: StudyPipelineSweepAxisSnapshot): boolean {
  const path = axis.target_path.toLowerCase();
  const name = axis.name.toLowerCase();
  return (
    axis.si_unit === "A/m" ||
    path.includes("zeeman") ||
    path.includes("field") ||
    path.includes("h_ext") ||
    path.includes("b_ext") ||
    name.startsWith("b_") ||
    name.startsWith("h_")
  );
}

export interface CoerciveFieldScanDetection {
  isCoerciveScan: boolean;
  axisName: string | null;
  reason: string | null;
}

export function detectCoerciveOrReversingFieldScan(
  axes: readonly StudyPipelineSweepAxisSnapshot[],
): CoerciveFieldScanDetection {
  for (const axis of axes) {
    if (!isFieldAxis(axis)) continue;
    if (axis.generator.kind === "symmetric_loop") {
      return {
        isCoerciveScan: true,
        axisName: axis.name,
        reason: `Symmetric hysteresis loop on '${axis.name}' traverses descending and ascending branches.`,
      };
    }
    const values = resolveAxisValuesSi(axis);
    if (values.length < 2) continue;
    const first = values[0]!;
    const last = values[values.length - 1]!;
    let minVal = first;
    let maxVal = first;
    let prevSign = 0;
    let reversesDirection = false;
    for (let i = 1; i < values.length; i += 1) {
      const curr = values[i]!;
      const prev = values[i - 1]!;
      if (curr < minVal) minVal = curr;
      if (curr > maxVal) maxVal = curr;
      const diff = curr - prev;
      const sign = diff > 0 ? 1 : diff < 0 ? -1 : 0;
      if (sign !== 0) {
        if (prevSign !== 0 && sign !== prevSign) {
          reversesDirection = true;
        }
        prevSign = sign;
      }
    }
    if (reversesDirection) {
      return {
        isCoerciveScan: true,
        axisName: axis.name,
        reason: `Field scan '${axis.name}' reverses scan direction across branches.`,
      };
    }
    if (minVal < 0 && maxVal > 0) {
      return {
        isCoerciveScan: true,
        axisName: axis.name,
        reason: `Field scan '${axis.name}' crosses zero field (coercive switching region).`,
      };
    }
    if (first > last) {
      return {
        isCoerciveScan: true,
        axisName: axis.name,
        reason: `Descending field scan on '${axis.name}' requires causal magnetization carry.`,
      };
    }
  }
  return { isCoerciveScan: false, axisName: null, reason: null };
}

export interface EffectiveParallelismEstimate {
  requestedWorkers: number;
  effectiveWorkers: number;
  clampedReason: string | null;
  summary: string;
}

export function computeEffectiveSweepParallelism(
  policy: StudyPipelineSweepStatePolicy,
  totalCases: number,
  requestedMaxWorkers: number,
  hasStatelessDownstreamStage = true,
): EffectiveParallelismEstimate {
  const clampedRequested = Math.max(
    1,
    Math.min(MAX_SWEEP_WORKERS, Math.round(requestedMaxWorkers || 1)),
  );
  const caseBound = Math.max(1, totalCases);

  if (policy.kind === "continuation") {
    return {
      requestedWorkers: clampedRequested,
      effectiveWorkers: 1,
      clampedReason: clampedRequested > 1 ? "pure_continuation_chain_serial" : null,
      summary:
        clampedRequested > 1
          ? `1× serial (clamped from ${clampedRequested} — pure continuation chain)`
          : "1× serial",
    };
  }

  if (policy.kind === "pipelined_continuation") {
    if (!hasStatelessDownstreamStage) {
      return {
        requestedWorkers: clampedRequested,
        effectiveWorkers: 1,
        clampedReason: "no_stateless_downstream_stage",
        summary: "1× serial (no stateless downstream spectral consumer)",
      };
    }
    const effective = Math.min(caseBound, clampedRequested);
    const fanout = Math.max(1, effective - 1);
    return {
      requestedWorkers: clampedRequested,
      effectiveWorkers: effective,
      clampedReason: null,
      summary:
        effective > 1
          ? `1 warm producer + ${fanout}× downstream fan-out`
          : "1× sequential producer",
    };
  }

  const effective = Math.min(caseBound, clampedRequested);
  return {
    requestedWorkers: clampedRequested,
    effectiveWorkers: effective,
    clampedReason: null,
    summary: `${effective}× parallel workers`,
  };
}

function pad4(n: number): string {
  return String(n).padStart(4, "0");
}

export function expandSweepCases(
  axes: readonly StudyPipelineSweepAxisSnapshot[],
  combinator: StudyPipelineSweepCombinator,
  statePolicy: StudyPipelineSweepStatePolicy,
  fieldRetention: StudyPipelineModalFieldRetentionPolicy,
  maxCases = MAX_SWEEP_TOTAL_CASES,
): SweepExpandedCaseRow[] {
  const countCheck = computeSweepAxisCaseCount(axes, combinator);
  if (countCheck.error || countCheck.count <= 0) return [];

  const resolvedLists = axes.map((axis) => resolveAxisValuesSi(axis));
  const total = Math.min(countCheck.count, maxCases);
  const rows: SweepExpandedCaseRow[] = [];

  const buildRow = (
    caseIndex: number,
    tupleIndices: number[],
    axisValueIndices: number[],
  ): SweepExpandedCaseRow => {
    const axisValuesSi: Record<string, number> = {};
    for (let d = 0; d < axes.length; d += 1) {
      const axis = axes[d]!;
      axisValuesSi[axis.name] = resolvedLists[d]?.[axisValueIndices[d] ?? 0] ?? 0;
    }
    const caseId = `case_${tupleIndices.map(pad4).join("_")}`;

    let stateLabel = "Authored seed";
    if (statePolicy.kind === "independent") {
      stateLabel =
        statePolicy.seed?.kind === "pinned_artifact"
          ? `Pinned (${statePolicy.seed.artifact_id})`
          : "Authored seed";
    } else if (statePolicy.kind === "continuation") {
      stateLabel = caseIndex === 0 ? "Initial state" : `Carry from #${caseIndex - 1}`;
    } else {
      stateLabel =
        caseIndex === 0
          ? "Seed → fan-out"
          : `Carry #${caseIndex - 1} → fan-out`;
    }

    let retain3DField = true;
    let retentionLabel = "All modes";
    if (fieldRetention.policy === "spectrum_only") {
      retain3DField = false;
      retentionLabel = "Spectrum only";
    } else if (fieldRetention.policy === "top_modes") {
      retain3DField = true;
      retentionLabel = `Top ${fieldRetention.top_k ?? 1} modes`;
    } else if (fieldRetention.policy === "stride") {
      const stride = Math.max(1, fieldRetention.stride ?? 1);
      const outerIdx = tupleIndices[0] ?? caseIndex;
      const outerLen =
        combinator === "zip" ? countCheck.count : (resolvedLists[0]?.length ?? 0);
      // Parity with ADR 0093 §4, Rust `parametric_cube_writer.rs`, and `parametricWorkbenchModel.ts`:
      // stride along outer axis0 and always retain both outer endpoints (0 and outerLen - 1).
      retain3DField =
        outerIdx % stride === 0 || (outerLen > 0 && outerIdx + 1 === outerLen);
      retentionLabel = retain3DField ? `Retained (÷${stride})` : "Omitted (stride)";
    }

    return {
      caseIndex,
      caseId,
      tupleIndices,
      axisValuesSi,
      stateLabel,
      retain3DField,
      retentionLabel,
    };
  };

  if (combinator === "zip") {
    // Parity with Rust `sweep_invalidation.rs:1017-1057`: zip emits 1-element tuple_indices [i] -> case_0000
    for (let i = 0; i < total; i += 1) {
      rows.push(
        buildRow(
          i,
          [i],
          axes.map(() => i),
        ),
      );
    }
    return rows;
  }

  // Row-major Cartesian product preserving exact declared order of every axis
  const strides: number[] = new Array<number>(axes.length).fill(1);
  for (let d = axes.length - 2; d >= 0; d -= 1) {
    strides[d] = strides[d + 1]! * (resolvedLists[d + 1]?.length || 1);
  }
  for (let i = 0; i < total; i += 1) {
    const tupleIndices: number[] = [];
    let rem = i;
    for (let d = 0; d < axes.length; d += 1) {
      const stride = strides[d]!;
      const idx = Math.floor(rem / stride);
      rem %= stride;
      tupleIndices.push(idx);
    }
    rows.push(buildRow(i, tupleIndices, tupleIndices));
  }
  return rows;
}

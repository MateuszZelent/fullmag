import type {
  AssertionLimitOverrides,
  ManifestSweep,
  ScenarioAssertion,
  SweepPointConfig,
  ValidationIssue,
} from "./types.js";

/** Numeric limits that a discretization may override, per assertion kind. */
const OVERRIDABLE_LIMITS: Readonly<Partial<Record<ScenarioAssertion["kind"], readonly string[]>>> = {
  "numeric.close": ["atol", "rtol"],
  "parity.close": ["atol", "rtol"],
  "series.close": ["max_rel_l2", "max_linf", "max_lag_s", "max_switch_time_err_s"],
  "field3d.close": [
    "max_rel_l2_global",
    "max_linf_global",
    "max_rel_l2_interior",
    "max_linf_interior",
  ],
  "convergence.order": ["min_order_p", "min_r2", "max_finest_error"],
};

/**
 * Applies the limits declared for the discretization that produced the evidence.
 * The base limits are the strict ones, so an unknown discretization is never judged
 * more leniently than the manifest's default.
 */
export function resolveAssertionLimits<T extends ScenarioAssertion>(
  assertion: T,
  discretization: string | null | undefined,
): T {
  const overrides = (assertion as { readonly discretization_limits?: AssertionLimitOverrides })
    .discretization_limits;
  if (!overrides || (discretization !== "fdm" && discretization !== "fem")) return assertion;
  const limits = overrides[discretization];
  return limits ? ({ ...assertion, ...limits } as T) : assertion;
}

export function validateAssertionLimitOverrides(
  raw: unknown,
  assertion: ScenarioAssertion,
  field: string,
  errors: ValidationIssue[],
): AssertionLimitOverrides | undefined {
  if (raw === undefined || raw === null) return undefined;
  const allowed = OVERRIDABLE_LIMITS[assertion.kind];
  const base = assertion as unknown as Record<string, unknown>;
  const reject = (message: string): undefined => {
    errors.push({ field, code: "INVALID_DISCRETIZATION_LIMITS", message });
    return undefined;
  };
  if (!allowed || typeof raw !== "object" || Array.isArray(raw)) {
    return reject(`discretization_limits nie jest dozwolone lub ma zły kształt dla '${assertion.kind}'.`);
  }
  const result: Record<string, Record<string, number>> = {};
  for (const [lane, limits] of Object.entries(raw)) {
    if ((lane !== "fdm" && lane !== "fem") || !limits || typeof limits !== "object" || Array.isArray(limits)) {
      return reject("discretization_limits przyjmuje tylko obiekty 'fdm' i 'fem'.");
    }
    const entries = Object.entries(limits as Record<string, unknown>);
    if (entries.length === 0) return reject(`discretization_limits.${lane} jest puste.`);
    for (const [key, value] of entries) {
      if (!allowed.includes(key) || typeof base[key] !== "number") {
        return reject(`Limit '${key}' nie ma wartości podstawowej w asercji '${assertion.kind}'.`);
      }
      if (typeof value !== "number" || !Number.isFinite(value) || value < 0 ||
          (key === "min_order_p" && value === 0) || (key === "min_r2" && (value === 0 || value > 1))) {
        return reject(`Limit '${lane}.${key}' ma niedozwoloną wartość.`);
      }
    }
    result[lane] = Object.fromEntries(entries) as Record<string, number>;
  }
  return Object.keys(result).length > 0 ? (result as AssertionLimitOverrides) : undefined;
}

/** A declared sweep lists its points from the coarsest to the finest. */
export function validateManifestSweep(raw: unknown, errors: ValidationIssue[]): ManifestSweep | undefined {
  if (raw === undefined || raw === null) return undefined;
  const reject = (message: string): undefined => {
    errors.push({ field: "default_sweep", code: "INVALID_DEFAULT_SWEEP", message });
    return undefined;
  };
  if (typeof raw !== "object" || Array.isArray(raw)) return reject("default_sweep musi być obiektem.");
  const { param_name: name, param_unit: unit, points } = raw as Record<string, unknown>;
  if (typeof name !== "string" || !/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) {
    return reject("default_sweep.param_name musi być identyfikatorem.");
  }
  if (unit !== undefined && unit !== null && (typeof unit !== "string" || !unit.trim())) {
    return reject("default_sweep.param_unit musi być niepustym tekstem.");
  }
  if (!Array.isArray(points) || points.length < 3) {
    return reject("default_sweep.points wymaga co najmniej trzech punktów.");
  }
  const normalized: SweepPointConfig[] = [];
  for (const point of points as unknown[]) {
    const { label, value } = (point ?? {}) as Record<string, unknown>;
    if (typeof label !== "string" || !label.trim() || typeof value !== "number" || !Number.isFinite(value) || value <= 0) {
      return reject("Punkt default_sweep wymaga etykiety i dodatniej wartości.");
    }
    normalized.push({ label: label.trim(), value });
  }
  const steps = normalized.slice(1).map((p, i) => Math.sign(p.value - normalized[i]!.value));
  if (steps[0] === 0 || steps.some((s) => s !== steps[0])) {
    return reject("Punkty default_sweep muszą być ściśle monotoniczne, od najrzadszego do najgęstszego.");
  }
  return { param_name: name, ...(typeof unit === "string" ? { param_unit: unit.trim() } : {}), points: normalized };
}

export interface CampaignSweepRequest {
  readonly sweep_param_name?: string | null;
  readonly sweep_param_unit?: string | null;
  readonly sweep_points?: readonly SweepPointConfig[];
}

/** An explicit operator sweep wins; otherwise the campaign runs the sweep declared in Git. */
export function resolveCampaignSweep(
  manifest: { readonly default_sweep?: ManifestSweep },
  request: CampaignSweepRequest,
): CampaignSweepRequest {
  const sweep = manifest.default_sweep;
  if (!sweep || request.sweep_param_name?.trim() || (request.sweep_points?.length ?? 0) > 0) {
    return {
      sweep_param_name: request.sweep_param_name,
      sweep_param_unit: request.sweep_param_unit,
      sweep_points: request.sweep_points,
    };
  }
  return {
    sweep_param_name: sweep.param_name,
    sweep_param_unit: sweep.param_unit ?? null,
    sweep_points: sweep.points,
  };
}

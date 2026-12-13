import type {
  AttemptTelemetrySummary,
  ScenarioMode,
  UiScope,
  Verdict,
} from "@testlab/contracts";

export interface NumericCloseInput {
  readonly actual: number | readonly number[];
  readonly reference: number | readonly number[];
  readonly atol: number;
  readonly rtol: number;
  readonly actualUnit: string;
  readonly referenceUnit?: string | null;
  readonly expectedUnit: string;
}

export interface NumericCloseResult {
  readonly passed: boolean;
  readonly maxDeviation: number | null;
  readonly allowedTolerance: number | null;
  readonly worstIndex: number | null;
  readonly reason: string | null;
}

export function evaluateNumericClose(input: NumericCloseInput): NumericCloseResult {
  const actualUnit = input.actualUnit.trim();
  const expectedUnit = input.expectedUnit.trim();
  const referenceUnit =
    input.referenceUnit === undefined || input.referenceUnit === null
      ? expectedUnit
      : input.referenceUnit.trim();

  if (!actualUnit || !expectedUnit || !referenceUnit) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "UNIT_MISMATCH",
    };
  }

  if (actualUnit !== expectedUnit || referenceUnit !== expectedUnit || actualUnit !== referenceUnit) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "UNIT_MISMATCH",
    };
  }

  if (
    !Number.isFinite(input.atol) ||
    input.atol < 0 ||
    !Number.isFinite(input.rtol) ||
    input.rtol < 0
  ) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "INVALID_TOLERANCE",
    };
  }

  if (Array.isArray(input.actual) !== Array.isArray(input.reference)) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "SHAPE_MISMATCH",
    };
  }

  const actualValues = Array.isArray(input.actual) ? input.actual : [input.actual];
  const refValues = Array.isArray(input.reference) ? input.reference : [input.reference];

  if (actualValues.length !== refValues.length || actualValues.length === 0) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "SHAPE_MISMATCH",
    };
  }

  let worstIndex: number | null = null;
  let maxExcess = -Infinity;
  let worstDeviation = 0;
  let worstAllowed = 0;
  let allPassed = true;

  for (let i = 0; i < actualValues.length; i += 1) {
    const a = actualValues[i] as number;
    const r = refValues[i] as number;
    if (!Number.isFinite(a) || !Number.isFinite(r)) {
      return {
        passed: false,
        maxDeviation: null,
        allowedTolerance: null,
        worstIndex: i,
        reason: "NON_FINITE_VALUE",
      };
    }

    const deviation = Math.abs(a - r);
    const allowed = input.atol + input.rtol * Math.abs(r);
    const excess = deviation - allowed;
    if (excess > maxExcess) {
      maxExcess = excess;
      worstIndex = i;
      worstDeviation = deviation;
      worstAllowed = allowed;
    }
    if (deviation > allowed) {
      allPassed = false;
    }
  }

  return {
    passed: allPassed,
    maxDeviation: worstDeviation,
    allowedTolerance: worstAllowed,
    worstIndex,
    reason: allPassed ? null : "TOLERANCE_EXCEEDED",
  };
}

export interface AttemptVerdictInput {
  readonly mode: ScenarioMode;
  readonly uiScope: UiScope | null;
  readonly requiredAssertionIds: readonly string[];
  readonly evidence: readonly { readonly assertion_id: string; readonly passed: boolean }[];
  readonly targetExecutionId: string | null;
  readonly telemetryComplete: boolean | null;
}

export interface AttemptVerdictEvaluation {
  readonly verdict: Verdict;
  readonly missingAssertionIds: readonly string[];
  readonly failedAssertionIds: readonly string[];
  readonly reasons: readonly string[];
}

export function evaluateAttemptVerdict(input: AttemptVerdictInput): AttemptVerdictEvaluation {
  const observedByAssertion = new Map<string, boolean>();
  for (const item of input.evidence) {
    const prev = observedByAssertion.get(item.assertion_id);
    observedByAssertion.set(item.assertion_id, prev === undefined ? item.passed : prev && item.passed);
  }

  const missingAssertionIds = input.requiredAssertionIds.filter(
    (id) => !observedByAssertion.has(id),
  );
  const failedAssertionIds = input.requiredAssertionIds.filter(
    (id) => observedByAssertion.get(id) === false,
  );

  const reasons: string[] = [];
  const requiresSolver =
    input.mode === "solver_headless" ||
    (input.mode === "ui" && input.uiScope === "interface_and_solver");

  if (failedAssertionIds.length > 0) {
    reasons.push("ASSERTION_FAILED");
  }
  if (missingAssertionIds.length > 0) {
    reasons.push("MISSING_ASSERTION_EVIDENCE");
  }
  if (requiresSolver && (!input.targetExecutionId || input.targetExecutionId.trim() === "")) {
    reasons.push("MISSING_TARGET_EXECUTION_ID");
  }
  if (requiresSolver && input.telemetryComplete !== true) {
    reasons.push("INCOMPLETE_TELEMETRY");
  }

  let verdict: Verdict = "passed";
  if (failedAssertionIds.length > 0) {
    verdict = "failed";
  } else if (reasons.length > 0) {
    verdict = "incomplete";
  }

  return {
    verdict,
    missingAssertionIds,
    failedAssertionIds,
    reasons,
  };
}

export interface TelemetryProfileSpec {
  readonly version: string;
  readonly requiresGpuMetrics: boolean;
  readonly requiredMetrics: readonly string[];
  readonly optionalMetrics: readonly string[];
  readonly samplePeriodMs: number;
}

export function profileRequiresGpu(requestedProfile: string): boolean {
  const normalized = requestedProfile.trim().toLowerCase();
  return normalized.includes("gpu") || normalized.includes("cuda");
}

export function resolveTelemetryProfile(requestedProfile: string): TelemetryProfileSpec {
  const isGpu = profileRequiresGpu(requestedProfile);
  if (isGpu) {
    return {
      version: "telemetry/v1-gpu",
      requiresGpuMetrics: true,
      requiredMetrics: [
        "solver_duration_ms",
        "cpu_time_s",
        "ram_peak_bytes",
        "gpu_util_pct",
        "vram_peak_bytes",
      ],
      optionalMetrics: ["cpu_avg_pct", "cpu_peak_pct", "gpu_peak_util_pct"],
      samplePeriodMs: 200,
    };
  }
  return {
    version: "telemetry/v1-cpu",
    requiresGpuMetrics: false,
    requiredMetrics: ["solver_duration_ms", "cpu_time_s", "ram_peak_bytes"],
    optionalMetrics: ["cpu_avg_pct", "cpu_peak_pct"],
    samplePeriodMs: 200,
  };
}

export interface TelemetryCompletenessResult {
  readonly complete: boolean;
  readonly missingRequiredMetrics: readonly string[];
  readonly profile: TelemetryProfileSpec;
}

export function evaluateTelemetryCompleteness(
  requestedProfile: string,
  telemetry: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null | undefined,
  solverDurationMs: number | null | undefined,
): TelemetryCompletenessResult {
  const profile = resolveTelemetryProfile(requestedProfile);
  const missing = new Set<string>();

  if (typeof solverDurationMs !== "number" || !Number.isFinite(solverDurationMs) || solverDurationMs < 0) {
    missing.add("solver_duration_ms");
  }

  if (!telemetry) {
    for (const metric of profile.requiredMetrics) {
      if (metric !== "solver_duration_ms") {
        missing.add(metric);
      }
    }
    return {
      complete: false,
      missingRequiredMetrics: Array.from(missing),
      profile,
    };
  }

  for (const reportedMissing of telemetry.missing_required_metrics ?? []) {
    if (typeof reportedMissing === "string" && reportedMissing.trim().length > 0) {
      missing.add(reportedMissing.trim());
    }
  }

  if (typeof telemetry.cpu_time_s !== "number" || !Number.isFinite(telemetry.cpu_time_s)) {
    missing.add("cpu_time_s");
  }
  if (typeof telemetry.ram_peak_bytes !== "number" || !Number.isFinite(telemetry.ram_peak_bytes)) {
    missing.add("ram_peak_bytes");
  }
  if (profile.requiresGpuMetrics) {
    const hasGpuUtil =
      (typeof telemetry.gpu_avg_util_pct === "number" && Number.isFinite(telemetry.gpu_avg_util_pct)) ||
      (typeof telemetry.gpu_peak_util_pct === "number" && Number.isFinite(telemetry.gpu_peak_util_pct));
    if (!hasGpuUtil) {
      missing.add("gpu_util_pct");
    }
    if (typeof telemetry.vram_peak_bytes !== "number" || !Number.isFinite(telemetry.vram_peak_bytes)) {
      missing.add("vram_peak_bytes");
    }
  }

  const complete = telemetry.telemetry_complete === true && missing.size === 0;
  return {
    complete,
    missingRequiredMetrics: Array.from(missing),
    profile,
  };
}

export interface ExtractedNumericField {
  readonly value: number | readonly number[];
  readonly unit: string | null;
}

function isNumericOrArray(raw: unknown): raw is number | readonly number[] {
  if (typeof raw === "number") return true;
  if (Array.isArray(raw) && raw.length > 0 && raw.every((entry) => typeof entry === "number")) {
    return true;
  }
  return false;
}

export function extractNumericPayloadField(
  payload: unknown,
  field: string,
  fallbackUnit?: string | null,
): ExtractedNumericField | null {
  if (!payload || typeof payload !== "object" || Array.isArray(payload)) {
    return null;
  }
  const obj = payload as Record<string, unknown>;
  const rootUnit = typeof obj.unit === "string" && obj.unit.trim().length > 0 ? obj.unit.trim() : null;
  const unitsMap =
    obj.units && typeof obj.units === "object" && !Array.isArray(obj.units)
      ? (obj.units as Record<string, unknown>)
      : null;
  const mappedUnit =
    unitsMap && typeof unitsMap[field] === "string" && String(unitsMap[field]).trim().length > 0
      ? String(unitsMap[field]).trim()
      : null;

  const inspectCandidate = (candidate: unknown): ExtractedNumericField | null => {
    if (isNumericOrArray(candidate)) {
      return {
        value: candidate,
        unit: mappedUnit ?? rootUnit ?? fallbackUnit ?? null,
      };
    }
    if (candidate && typeof candidate === "object" && !Array.isArray(candidate)) {
      const rec = candidate as Record<string, unknown>;
      if (isNumericOrArray(rec.value)) {
        const entryUnit =
          typeof rec.unit === "string" && rec.unit.trim().length > 0 ? rec.unit.trim() : null;
        return {
          value: rec.value,
          unit: entryUnit ?? mappedUnit ?? rootUnit ?? fallbackUnit ?? null,
        };
      }
    }
    return null;
  };

  if (field in obj) {
    const direct = inspectCandidate(obj[field]);
    if (direct) return direct;
  }

  if (obj.fields && typeof obj.fields === "object" && !Array.isArray(obj.fields)) {
    const fieldsObj = obj.fields as Record<string, unknown>;
    if (field in fieldsObj) {
      const nested = inspectCandidate(fieldsObj[field]);
      if (nested) return nested;
    }
  }

  if (obj.values && typeof obj.values === "object" && !Array.isArray(obj.values)) {
    const valuesObj = obj.values as Record<string, unknown>;
    if (field in valuesObj) {
      const nested = inspectCandidate(valuesObj[field]);
      if (nested) return nested;
    }
  }

  return null;
}

export * from "./convergence.js";
export * from "./anisenergy.js";
export * from "./static-demag.js";


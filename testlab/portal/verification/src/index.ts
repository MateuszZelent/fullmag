import type {
  AttemptTelemetrySummary,
  ScenarioMode,
  ToleranceProfileId,
  UiScope,
  Verdict,
} from "@testlab/contracts";

export type NumericNormKind = "abs" | "rel" | "l2" | "linf";

export interface ToleranceProfileDefaults {
  readonly atol: number;
  readonly rtol: number;
  readonly tol: number;
}

export const TOLERANCE_PROFILES: Readonly<Record<ToleranceProfileId, ToleranceProfileDefaults>> = {
  same_disc_fp64_cpu_gpu: { atol: 1e-11, rtol: 1e-11, tol: 1e-11 },
  fdm_fp64_vs_fp32: { atol: 1e-5, rtol: 1e-5, tol: 1e-5 },
  fdm_vs_mumax3_fp32: { atol: 5e-4, rtol: 5e-4, tol: 5e-4 },
  fdm_vs_fem_converged: { atol: 5e-3, rtol: 5e-3, tol: 5e-3 },
};

export interface NumericCloseInput {
  readonly actual: number | readonly number[];
  readonly reference?: number | readonly number[];
  readonly expected?: number | readonly number[];
  readonly atol?: number;
  readonly rtol?: number;
  readonly norm?: NumericNormKind;
  readonly toleranceProfile?: ToleranceProfileId | null;
  readonly tolerance_profile?: ToleranceProfileId | null;
  readonly scaleFloor?: number | null;
  readonly actualUnit?: string;
  readonly referenceUnit?: string | null;
  readonly expectedUnit?: string;
}

export interface NumericCloseResult {
  readonly passed: boolean;
  readonly maxDeviation: number | null;
  readonly allowedTolerance: number | null;
  readonly worstIndex: number | null;
  readonly reason: string | null;
}

export function resolveNumericTolerances(input: {
  readonly atol?: number;
  readonly rtol?: number;
  readonly toleranceProfile?: ToleranceProfileId | null;
  readonly scaleFloor?: number | null;
}): { readonly atol: number; readonly rtol: number; readonly valid: boolean } {
  const profileId = input.toleranceProfile ?? null;
  if (profileId !== null && !(profileId in TOLERANCE_PROFILES)) {
    return { atol: Number.NaN, rtol: Number.NaN, valid: false };
  }
  if (input.atol !== undefined && (!Number.isFinite(input.atol) || input.atol < 0)) {
    return { atol: Number.NaN, rtol: Number.NaN, valid: false };
  }
  if (input.rtol !== undefined && (!Number.isFinite(input.rtol) || input.rtol < 0)) {
    return { atol: Number.NaN, rtol: Number.NaN, valid: false };
  }
  if (
    input.scaleFloor !== undefined &&
    input.scaleFloor !== null &&
    (!Number.isFinite(input.scaleFloor) || input.scaleFloor < 0)
  ) {
    return { atol: Number.NaN, rtol: Number.NaN, valid: false };
  }

  const hasExplicitPositive =
    (input.atol !== undefined && input.atol > 0) || (input.rtol !== undefined && input.rtol > 0);

  if (profileId !== null && !hasExplicitPositive) {
    const prof = TOLERANCE_PROFILES[profileId];
    const scale =
      typeof input.scaleFloor === "number" && input.scaleFloor > 0 ? input.scaleFloor : 1;
    return {
      atol: prof.atol * scale,
      rtol: prof.rtol,
      valid: true,
    };
  }

  if (profileId === null && input.atol === undefined && input.rtol === undefined) {
    return { atol: Number.NaN, rtol: Number.NaN, valid: false };
  }

  return {
    atol: input.atol ?? 0,
    rtol: input.rtol ?? 0,
    valid: true,
  };
}

export function evaluateNumericClose(input: NumericCloseInput): NumericCloseResult {
  const unitsImplicit =
    input.actualUnit === undefined &&
    input.expectedUnit === undefined &&
    input.referenceUnit === undefined;
  const actualUnit = unitsImplicit ? "1" : (input.actualUnit ?? "").trim();
  const expectedUnit = unitsImplicit ? "1" : (input.expectedUnit ?? "").trim();
  const referenceUnit = unitsImplicit
    ? "1"
    : input.referenceUnit === undefined || input.referenceUnit === null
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
    input.norm !== undefined &&
    input.norm !== "abs" &&
    input.norm !== "rel" &&
    input.norm !== "l2" &&
    input.norm !== "linf"
  ) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "INVALID_NORM",
    };
  }
  const norm: NumericNormKind = input.norm ?? "linf";

  const profileId = input.toleranceProfile ?? input.tolerance_profile ?? null;
  const resolvedTol = resolveNumericTolerances({
    atol: input.atol,
    rtol: input.rtol,
    toleranceProfile: profileId,
    scaleFloor: input.scaleFloor,
  });
  if (!resolvedTol.valid) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "INVALID_TOLERANCE",
    };
  }
  const { atol, rtol } = resolvedTol;
  const fScale =
    typeof input.scaleFloor === "number" && Number.isFinite(input.scaleFloor) && input.scaleFloor >= 0
      ? input.scaleFloor
      : 0;

  const rawRef = input.reference !== undefined ? input.reference : input.expected;
  if (rawRef === undefined || Array.isArray(input.actual) !== Array.isArray(rawRef)) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "SHAPE_MISMATCH",
    };
  }

  const actualValues = Array.isArray(input.actual) ? input.actual : [input.actual];
  const refValues = Array.isArray(rawRef) ? rawRef : [rawRef];

  if (actualValues.length !== refValues.length || actualValues.length === 0) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "SHAPE_MISMATCH",
    };
  }

  const absDiffs: number[] = [];
  let maxComponentDiff = -Infinity;
  let maxDiffIndex = 0;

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
    const diff = Math.abs(a - r);
    absDiffs.push(diff);
    if (diff > maxComponentDiff) {
      maxComponentDiff = diff;
      maxDiffIndex = i;
    }
  }

  if (norm === "abs") {
    const passed = maxComponentDiff <= atol;
    return {
      passed,
      maxDeviation: maxComponentDiff,
      allowedTolerance: atol,
      worstIndex: maxDiffIndex,
      reason: passed ? null : "TOLERANCE_EXCEEDED",
    };
  }

  if (norm === "rel") {
    let worstIndex = 0;
    let maxExcess = -Infinity;
    let worstDeviation = 0;
    let worstAllowed = 0;
    let allPassed = true;
    for (let i = 0; i < actualValues.length; i += 1) {
      const deviation = absDiffs[i]!;
      const allowed = rtol * Math.max(Math.abs(refValues[i] as number), fScale);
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

  if (norm === "l2") {
    const diffL2 = Math.hypot(...absDiffs);
    const refL2 = Math.hypot(...(refValues as readonly number[]));
    const allowed = atol + rtol * refL2;
    const passed = diffL2 <= allowed;
    return {
      passed,
      maxDeviation: diffL2,
      allowedTolerance: allowed,
      worstIndex: maxDiffIndex,
      reason: passed ? null : "TOLERANCE_EXCEEDED",
    };
  }

  // norm === "linf"
  let refLinf = 0;
  for (let i = 0; i < refValues.length; i += 1) {
    const absR = Math.abs(refValues[i] as number);
    if (absR > refLinf) {
      refLinf = absR;
    }
  }
  const allowed = atol + rtol * refLinf;
  const passed = maxComponentDiff <= allowed;
  return {
    passed,
    maxDeviation: maxComponentDiff,
    allowedTolerance: allowed,
    worstIndex: maxDiffIndex,
    reason: passed ? null : "TOLERANCE_EXCEEDED",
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
export {
  evaluateConvergenceOrder,
  evaluateField3dClose,
  evaluateHysteresisMetrics,
  evaluatePerfRegression,
  evaluateSeriesClose,
  evaluateSpectrumPeaks,
  evaluateStochasticEnsemble,
  type AssertionOutcome,
  type ConvergenceOrderOutcome,
  type ConvergencePoint,
  type EnsembleArtifact,
  type Field3dComparisonEntry,
  type Field3dComparisonReport,
  type HysteresisArtifact,
  type HysteresisPointEntry,
  type PerfRegressionOptions,
  type SeriesAssertionOutcome,
  type SeriesCurve,
  type SpectrumArtifact,
  type SpectrumDispersionParams,
  type SpectrumModeEntry,
} from "./physics-validators.js";



import type { ScenarioMode, UiScope, Verdict } from "@testlab/contracts";

export interface NumericCloseInput {
  readonly actual: number | readonly number[];
  readonly reference: number | readonly number[];
  readonly atol: number;
  readonly rtol: number;
  readonly actualUnit: string;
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
  if (input.actualUnit !== input.expectedUnit) {
    return {
      passed: false,
      maxDeviation: null,
      allowedTolerance: null,
      worstIndex: null,
      reason: "UNIT_MISMATCH",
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
  if (requiresSolver && input.telemetryComplete === false) {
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

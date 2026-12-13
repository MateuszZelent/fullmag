import type {
  ExecutionStatus,
  FunctionalVerdict,
  RunVerdict,
  VisualHygieneVerdict,
} from "@testlab/contracts";

export interface ComposeUiAttemptVerdictInput {
  readonly executionStatus: ExecutionStatus;
  readonly functionalVerdict: FunctionalVerdict;
  readonly visualHygiene: VisualHygieneVerdict;
  readonly failOnWarning?: boolean;
}

export interface ComposedUiAttemptVerdict {
  readonly verdict: RunVerdict;
  readonly reasonCodes: string[];
}

function mapNonCompletedExecutionStatus(
  executionStatus: Exclude<ExecutionStatus, "completed">,
): {
  readonly verdict: RunVerdict;
  readonly reasonCode: string;
} {
  switch (executionStatus) {
    case "timed_out":
      return { verdict: "timed_out", reasonCode: "EXECUTION_TIMED_OUT" };
    case "infra_error":
      return { verdict: "infra_error", reasonCode: "EXECUTION_INFRA_ERROR" };
    case "crashed":
      return { verdict: "infra_error", reasonCode: "EXECUTION_CRASHED" };
    case "cancelled":
    case "canceled":
      return { verdict: "cancelled", reasonCode: "EXECUTION_CANCELLED" };
    case "unsupported_combination":
      return { verdict: "incomplete", reasonCode: "EXECUTION_UNSUPPORTED_COMBINATION" };
    case "failed":
    default:
      return { verdict: "failed", reasonCode: "EXECUTION_FAILED" };
  }
}

/**
 * Composes the orthogonal v4 UI attempt verdict axes (Spec §4.3.2):
 *   `execution_status` × `functional_verdict` × `visual_hygiene` → overall `RunVerdict`.
 */
export function composeUiAttemptVerdict(
  input: ComposeUiAttemptVerdictInput,
): ComposedUiAttemptVerdict {
  if (input.executionStatus !== "completed") {
    const mapped = mapNonCompletedExecutionStatus(input.executionStatus);
    return {
      verdict: mapped.verdict,
      reasonCodes: [mapped.reasonCode],
    };
  }

  const reasonCodes: string[] = [];

  if (input.functionalVerdict !== "passed") {
    reasonCodes.push(
      input.functionalVerdict === "failed"
        ? "FUNCTIONAL_VERDICT_FAILED"
        : "FUNCTIONAL_VERDICT_INCOMPLETE",
    );
    if (input.visualHygiene === "failed") {
      reasonCodes.push("VISUAL_HYGIENE_FAILED");
    } else if (input.visualHygiene === "warning") {
      reasonCodes.push("VISUAL_HYGIENE_WARNING");
      if (input.failOnWarning === true) {
        reasonCodes.push("VISUAL_HYGIENE_WARNING_ESCALATED");
      }
    }
    return {
      verdict: input.functionalVerdict,
      reasonCodes,
    };
  }

  if (input.visualHygiene === "failed") {
    return {
      verdict: "failed",
      reasonCodes: ["VISUAL_HYGIENE_FAILED"],
    };
  }

  if (input.visualHygiene === "warning") {
    if (input.failOnWarning === true) {
      return {
        verdict: "failed",
        reasonCodes: ["VISUAL_HYGIENE_WARNING", "VISUAL_HYGIENE_WARNING_ESCALATED"],
      };
    }
    return {
      verdict: "passed",
      reasonCodes: ["VISUAL_HYGIENE_WARNING"],
    };
  }

  return {
    verdict: "passed",
    reasonCodes: [],
  };
}

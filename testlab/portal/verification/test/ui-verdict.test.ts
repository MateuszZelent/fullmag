import assert from "node:assert/strict";
import test from "node:test";

import { composeUiAttemptVerdict } from "../dist/index.js";

test("visual_hygiene warning keeps overall verdict passed when failOnWarning is false", () => {
  const out = composeUiAttemptVerdict({
    executionStatus: "completed",
    functionalVerdict: "passed",
    visualHygiene: "warning",
    failOnWarning: false,
  });
  assert.equal(out.verdict, "passed");
  assert.deepEqual(out.reasonCodes, ["VISUAL_HYGIENE_WARNING"]);
});

test("visual_hygiene warning escalates overall verdict to failed when failOnWarning is true", () => {
  const out = composeUiAttemptVerdict({
    executionStatus: "completed",
    functionalVerdict: "passed",
    visualHygiene: "warning",
    failOnWarning: true,
  });
  assert.equal(out.verdict, "failed");
  assert.ok(out.reasonCodes.includes("VISUAL_HYGIENE_WARNING"));
  assert.ok(out.reasonCodes.includes("VISUAL_HYGIENE_WARNING_ESCALATED"));
});

test("visual_hygiene failed forces overall verdict failed even when functionalVerdict is passed", () => {
  const out = composeUiAttemptVerdict({
    executionStatus: "completed",
    functionalVerdict: "passed",
    visualHygiene: "failed",
  });
  assert.equal(out.verdict, "failed");
  assert.ok(out.reasonCodes.includes("VISUAL_HYGIENE_FAILED"));
});

test("clean and not_applicable visual_hygiene produce passed with empty reasonCodes when functionalVerdict passed", () => {
  for (const hygiene of ["clean", "not_applicable"] as const) {
    const out = composeUiAttemptVerdict({
      executionStatus: "completed",
      functionalVerdict: "passed",
      visualHygiene: hygiene,
    });
    assert.equal(out.verdict, "passed");
    assert.deepEqual(out.reasonCodes, []);
  }
});

test("non-passed functionalVerdict determines verdict and records both functional and visual hygiene reason codes", () => {
  const failedFunc = composeUiAttemptVerdict({
    executionStatus: "completed",
    functionalVerdict: "failed",
    visualHygiene: "warning",
  });
  assert.equal(failedFunc.verdict, "failed");
  assert.ok(failedFunc.reasonCodes.includes("FUNCTIONAL_VERDICT_FAILED"));
  assert.ok(failedFunc.reasonCodes.includes("VISUAL_HYGIENE_WARNING"));

  const incompleteFunc = composeUiAttemptVerdict({
    executionStatus: "completed",
    functionalVerdict: "incomplete",
    visualHygiene: "failed",
  });
  assert.equal(incompleteFunc.verdict, "incomplete");
  assert.ok(incompleteFunc.reasonCodes.includes("FUNCTIONAL_VERDICT_INCOMPLETE"));
  assert.ok(incompleteFunc.reasonCodes.includes("VISUAL_HYGIENE_FAILED"));
});

test("non-completed executionStatus short-circuits before functional or visual hygiene verdicts", () => {
  const timedOut = composeUiAttemptVerdict({
    executionStatus: "timed_out",
    functionalVerdict: "passed",
    visualHygiene: "clean",
  });
  assert.equal(timedOut.verdict, "timed_out");
  assert.ok(timedOut.reasonCodes.includes("EXECUTION_TIMED_OUT"));

  const infraErr = composeUiAttemptVerdict({
    executionStatus: "infra_error",
    functionalVerdict: "passed",
    visualHygiene: "clean",
  });
  assert.equal(infraErr.verdict, "infra_error");
  assert.ok(infraErr.reasonCodes.includes("EXECUTION_INFRA_ERROR"));

  const crashed = composeUiAttemptVerdict({
    executionStatus: "crashed",
    functionalVerdict: "passed",
    visualHygiene: "clean",
  });
  assert.equal(crashed.verdict, "infra_error");
  assert.ok(crashed.reasonCodes.includes("EXECUTION_CRASHED"));

  const canceledSingleL = composeUiAttemptVerdict({
    executionStatus: "canceled",
    functionalVerdict: "passed",
    visualHygiene: "clean",
  });
  assert.equal(canceledSingleL.verdict, "cancelled");
  assert.ok(canceledSingleL.reasonCodes.includes("EXECUTION_CANCELLED"));

  const cancelledDoubleL = composeUiAttemptVerdict({
    executionStatus: "cancelled",
    functionalVerdict: "passed",
    visualHygiene: "clean",
  });
  assert.equal(cancelledDoubleL.verdict, "cancelled");
  assert.ok(cancelledDoubleL.reasonCodes.includes("EXECUTION_CANCELLED"));
});

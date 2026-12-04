import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { evaluateAttemptVerdict, evaluateNumericClose } from "../dist/index.js";

describe("evaluateNumericClose", () => {
  it("passes when scalar deviation is within atol + rtol * |reference|", () => {
    const res = evaluateNumericClose({
      actual: 1.0005,
      reference: 1.0,
      atol: 1e-4,
      rtol: 1e-3,
      actualUnit: "1",
      expectedUnit: "1",
    });
    assert.equal(res.passed, true);
    assert.equal(res.reason, null);
  });

  it("fails when scalar deviation exceeds tolerance or contains NaN/Infinity", () => {
    const exceed = evaluateNumericClose({
      actual: 1.05,
      reference: 1.0,
      atol: 1e-4,
      rtol: 1e-3,
      actualUnit: "1",
      expectedUnit: "1",
    });
    assert.equal(exceed.passed, false);

    const nanRes = evaluateNumericClose({
      actual: Number.NaN,
      reference: 1.0,
      atol: 1,
      rtol: 1,
      actualUnit: "1",
      expectedUnit: "1",
    });
    assert.equal(nanRes.passed, false);
    assert.equal(nanRes.reason, "NON_FINITE_VALUE");
  });

  it("identifies the worst exceedance index for array comparisons", () => {
    const res = evaluateNumericClose({
      actual: [1.0, 2.0, 3.5],
      reference: [1.0, 2.0, 3.0],
      atol: 0.01,
      rtol: 0.01,
      actualUnit: "A/m",
      expectedUnit: "A/m",
    });
    assert.equal(res.passed, false);
    assert.equal(res.worstIndex, 2);
  });
});

describe("evaluateAttemptVerdict", () => {
  it("returns incomplete when interface_and_solver lacks target_execution_id", () => {
    const result = evaluateAttemptVerdict({
      mode: "ui",
      uiScope: "interface_and_solver",
      requiredAssertionIds: ["a1", "a2"],
      evidence: [
        { assertion_id: "a1", passed: true },
        { assertion_id: "a2", passed: true },
      ],
      targetExecutionId: null,
      telemetryComplete: true,
    });
    assert.equal(result.verdict, "incomplete");
    assert.equal(result.reasons.includes("MISSING_TARGET_EXECUTION_ID"), true);
  });

  it("returns incomplete when a required assertion is missing", () => {
    const result = evaluateAttemptVerdict({
      mode: "ui",
      uiScope: "interface_only",
      requiredAssertionIds: ["a1", "a2"],
      evidence: [{ assertion_id: "a1", passed: true }],
      targetExecutionId: null,
      telemetryComplete: null,
    });
    assert.equal(result.verdict, "incomplete");
    assert.deepEqual(result.missingAssertionIds, ["a2"]);
  });
});

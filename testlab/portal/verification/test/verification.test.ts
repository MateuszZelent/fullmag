import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  evaluateAttemptVerdict,
  evaluateNumericClose,
  evaluateTelemetryCompleteness,
  extractNumericPayloadField,
  resolveTelemetryProfile,
} from "../dist/index.js";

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

  it("identifies the worst exceedance index for array comparisons and rejects scalar-vs-vector rank mismatch", () => {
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

    const rankMismatch = evaluateNumericClose({
      actual: 1,
      reference: [1],
      atol: 1e-6,
      rtol: 1e-6,
      actualUnit: "1",
      expectedUnit: "1",
    });
    assert.equal(rankMismatch.passed, false);
    assert.equal(rankMismatch.reason, "SHAPE_MISMATCH");

    // Phase 0 regression: 2 T vs 2 A/m with zero tolerance MUST fail on reference unit mismatch.
    const refUnitMismatch = evaluateNumericClose({
      actual: 2,
      reference: 2,
      atol: 0,
      rtol: 0,
      actualUnit: "T",
      referenceUnit: "A/m",
      expectedUnit: "T",
    });
    assert.equal(refUnitMismatch.passed, false);
    assert.equal(refUnitMismatch.reason, "UNIT_MISMATCH");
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

  it("returns incomplete when a required assertion is missing or solver telemetry is null", () => {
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

    const missingSolverTelemetry = evaluateAttemptVerdict({
      mode: "solver_headless",
      uiScope: null,
      requiredAssertionIds: ["a1", "a2"],
      evidence: [
        { assertion_id: "a1", passed: true },
        { assertion_id: "a2", passed: true },
      ],
      targetExecutionId: "exec-123",
      telemetryComplete: null,
    });
    assert.equal(missingSolverTelemetry.verdict, "incomplete");
    assert.ok(missingSolverTelemetry.reasons.includes("INCOMPLETE_TELEMETRY"));
  });
});

describe("Stage 2 telemetry completeness and numeric payload extraction", () => {
  it("requires GPU utilization and VRAM metrics for GPU profiles", () => {
    const gpuProfile = resolveTelemetryProfile("solver-gpu-default");
    assert.equal(gpuProfile.requiresGpuMetrics, true);

    const missingGpu = evaluateTelemetryCompleteness(
      "solver-gpu-default",
      {
        target_execution_id: "exec-gpu-1",
        requested_profile: "solver-gpu-default",
        resolved_profile: "solver-gpu-default",
        telemetry_profile_version: "telemetry/v1-gpu",
        telemetry_complete: true, // worker claims complete, portal must override
        missing_required_metrics: [],
        cpu_time_s: 0.4,
        cpu_avg_pct: 80,
        cpu_peak_pct: 100,
        ram_peak_bytes: 1024 * 1024,
        gpu_device_id: null,
        gpu_driver_version: null,
        gpu_avg_util_pct: null,
        gpu_peak_util_pct: null,
        vram_peak_bytes: null,
        telemetry_jsonl_path: "telemetry.jsonl",
        telemetry_jsonl_sha256: null,
      },
      250,
    );
    assert.equal(missingGpu.complete, false);
    assert.ok(missingGpu.missingRequiredMetrics.includes("gpu_util_pct"));
    assert.ok(missingGpu.missingRequiredMetrics.includes("vram_peak_bytes"));

    const okCpu = evaluateTelemetryCompleteness(
      "solver-cpu-default",
      {
        target_execution_id: "exec-cpu-1",
        requested_profile: "solver-cpu-default",
        resolved_profile: "solver-cpu-default",
        telemetry_profile_version: "telemetry/v1-cpu",
        telemetry_complete: true,
        missing_required_metrics: [],
        cpu_time_s: 0.25,
        cpu_avg_pct: 50,
        cpu_peak_pct: 90,
        ram_peak_bytes: 4096,
        gpu_device_id: null,
        gpu_driver_version: null,
        gpu_avg_util_pct: null,
        gpu_peak_util_pct: null,
        vram_peak_bytes: null,
        telemetry_jsonl_path: "telemetry.jsonl",
        telemetry_jsonl_sha256: null,
      },
      120,
    );
    assert.equal(okCpu.complete, true);
    assert.deepEqual(okCpu.missingRequiredMetrics, []);
  });

  it("extracts scalar and array fields from flat or structured JSON artifacts", () => {
    const flat = extractNumericPayloadField({ unit: "1", scalar_value: 1.25 }, "scalar_value");
    assert.deepEqual(flat, { value: 1.25, unit: "1" });

    const nested = extractNumericPayloadField(
      { fields: { spectrum: { value: [1, 2, 3], unit: "GHz" } } },
      "spectrum",
    );
    assert.deepEqual(nested, { value: [1, 2, 3], unit: "GHz" });

    const missing = extractNumericPayloadField({ scalar_value: "not-a-number" }, "scalar_value");
    assert.equal(missing, null);
  });
});

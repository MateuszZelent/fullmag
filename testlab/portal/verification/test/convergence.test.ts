import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  alignAndCompareSeries,
  computeObservedConvergenceOrder,
  evaluateDraftCriteriaOnMetrics,
  evaluateThreePartVerdict,
  parseFullmagScalarsCsv,
  parseMumaxTableText,
} from "../dist/index.js";

describe("FullMagValid v3 convergence, parsers & 3-part orthogonal verdict", () => {
  it("parses MuMax3 table.txt and Fullmag scalars.csv into canonical SI columns", () => {
    const mx3Table = [
      "# t (s)\tmx ()\tmy ()\tmz ()\tE_exch (J)\tE_demag (J)\tE_zeeman (J)\tE_anis (J)\tE_total (J)",
      "0\t0.995\t0\t0.0995\t1e-20\t0\t-3e-20\t2e-19\t1.8e-19",
      "1e-9\t0.994\t0.01\t0.0996\t1e-20\t0\t-3e-20\t2e-19\t1.8e-19",
    ].join("\n");
    const parsedMx3 = parseMumaxTableText(mx3Table);
    assert.ok(parsedMx3);
    assert.equal(parsedMx3.xKey, "time_s");
    assert.equal(parsedMx3.xValues.length, 2);
    assert.equal(parsedMx3.columns.e_ext?.[0], -3e-20);
    assert.ok(parsedMx3.columns.m_norm && Math.abs(parsedMx3.columns.m_norm[0]! - Math.hypot(0.995, 0.0995)) < 1e-12);

    const fmCsv = [
      "step,time,mx,my,mz,E_ex,E_demag,E_ext,E_drive,E_ani,E_dmi,E_total",
      "0,0,0.995,0,0.0995,1e-20,0,-3e-20,0,2e-19,0,1.8e-19",
      "1,5e-10,0.9945,0.005,0.09955,1e-20,0,-3e-20,0,2e-19,0,1.8e-19",
      "2,1e-9,0.994,0.01,0.0996,1e-20,0,-3e-20,0,2e-19,0,1.8e-19",
    ].join("\n");
    const parsedFm = parseFullmagScalarsCsv(fmCsv);
    assert.ok(parsedFm);
    assert.equal(parsedFm.xValues.length, 3);
    assert.equal(parsedFm.columns.e_anis?.[0], 2e-19);
  });

  it("aligns adaptive timesteps with linear interpolation and computes L_inf, L2, RMS and tolerance budget", () => {
    const baseline = { x: [0, 0.25, 0.5, 0.75, 1.0], y: [0, 0.25, 0.5, 0.75, 1.0] };
    // Candidate sampled on a coarser adaptive grid with small offset +0.002
    const candidate = { x: [0, 0.5, 1.0], y: [0.002, 0.502, 1.002] };
    const cmp = alignAndCompareSeries(baseline, candidate, { atol: 0.01, rtol: 0 });
    assert.ok(cmp);
    assert.equal(cmp.passed, true);
    assert.ok(Math.abs(cmp.maxAbsError - 0.002) < 1e-12);
    assert.equal(cmp.toleranceBudgetPct, 20);
  });

  it("computes observed convergence order p (~2.0) and detects fp32 roundoff plateau", () => {
    const secondOrder = computeObservedConvergenceOrder([
      { paramValue: 40e-15, error: 1.6e-6 },
      { paramValue: 20e-15, error: 4.0e-7 },
      { paramValue: 10e-15, error: 1.0e-7 },
    ]);
    assert.ok(secondOrder.observedOrderP !== null);
    assert.ok(Math.abs(secondOrder.observedOrderP - 2.0) < 0.01);
    assert.equal(secondOrder.plateauDetected, false);

    const fp32Plateau = computeObservedConvergenceOrder([
      { paramValue: 40e-15, error: 9.1e-7 },
      { paramValue: 20e-15, error: 8.7e-7 },
      { paramValue: 10e-15, error: 8.5e-7 },
    ]);
    assert.equal(fp32Plateau.plateauDetected, true);
  });

  it("blocks false-green parity when experiment fidelity diverges or precision/device mismatches", () => {
    // Even if numeric assertions passed (like mx3-anisenergy's |<m>| = 0.5 +/- 0.505!),
    // diverged experiment fidelity MUST block passed verdict.
    const diverged = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
      resolvedSpec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
      fidelityChecks: [
        {
          check_id: "stage2_m0",
          label: "Stage 2 initial mz",
          expected: 0.0995,
          observed: 1.0,
          passed: false,
          severity: "error",
        },
      ],
    });
    assert.equal(diverged.executionStatus, "completed");
    assert.equal(diverged.fidelityStatus, "diverged");
    assert.equal(diverged.physicsVerdict, "blocked_by_fidelity");
    assert.equal(diverged.overallVerdict, "failed");

    // Silent single->double fallback MUST fail with PRECISION_MISMATCH
    const precMismatch = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "single" },
      resolvedSpec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
      fidelityChecks: [],
    });
    assert.equal(precMismatch.executionStatus, "failed");
    assert.equal(precMismatch.overallVerdict, "failed");
    assert.ok(precMismatch.reasons.includes("PRECISION_MISMATCH"));

    // Explicit planner rejection reports unsupported_combination (not passed!)
    const unsupported = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "incomplete",
      requestedSpec: { engine: "fullmag", discretization: "fem", device: "cpu", precision: "single" },
      resolvedSpec: null,
      fidelityChecks: [],
      unsupportedReason: "execution_precision='single' is not executable in FEM CPU path",
    });
    assert.equal(unsupported.executionStatus, "unsupported_combination");
    assert.equal(unsupported.physicsVerdict, "not_evaluated");
    assert.equal(unsupported.overallVerdict, "incomplete");
  });

  it("evaluates draft criteria on stored metrics without re-running solver", () => {
    const evalTight = evaluateDraftCriteriaOnMetrics(
      [
        {
          assertion_id: "a_ratio",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "energy_ratio_R" },
          reference: { field: "energy_ratio_R" },
          expected_value: 0,
          unit: "1",
          atol: 1e-6,
          rtol: 0,
        },
      ],
      { energy_ratio_R: { value: 3.2e-6, unit: "1" } },
      {},
    );
    assert.equal(evalTight.wouldPass, false);
    assert.equal(evalTight.results[0]?.reason, "TOLERANCE_EXCEEDED");

    const evalRelaxed = evaluateDraftCriteriaOnMetrics(
      [
        {
          assertion_id: "a_ratio",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "energy_ratio_R" },
          reference: { field: "energy_ratio_R" },
          expected_value: 0,
          unit: "1",
          atol: 5e-6,
          rtol: 0,
        },
      ],
      { energy_ratio_R: { value: 3.2e-6, unit: "1" } },
      {},
    );
    assert.equal(evalRelaxed.wouldPass, true);
  });

  it("never lets explicitFidelityStatus='verified' override failing error/warning fidelityChecks", () => {
    const overriddenError = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
      resolvedSpec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "double" },
      explicitFidelityStatus: "verified",
      fidelityChecks: [
        {
          check_id: "stage2_alpha",
          label: "Stage 2 damping",
          expected: 0.0,
          observed: 1.0,
          passed: false,
          severity: "error",
        },
      ],
    });
    assert.equal(overriddenError.fidelityStatus, "diverged");
    assert.equal(overriddenError.physicsVerdict, "blocked_by_fidelity");
    assert.equal(overriddenError.overallVerdict, "failed");
    assert.ok(overriddenError.reasons.includes("EXPERIMENT_FIDELITY_DIVERGED"));

    const overriddenWarning = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
      resolvedSpec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
      explicitFidelityStatus: "verified",
      fidelityChecks: [
        {
          check_id: "dt_rounding",
          label: "Timestep rounding warning",
          expected: 1e-14,
          observed: 1.01e-14,
          passed: false,
          severity: "warning",
        },
      ],
    });
    assert.equal(overriddenWarning.fidelityStatus, "warning");
    assert.equal(overriddenWarning.physicsVerdict, "passed");
    assert.equal(overriddenWarning.overallVerdict, "passed");

    const explicitDivergedWins = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
      resolvedSpec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
      explicitFidelityStatus: "diverged",
      fidelityChecks: [
        {
          check_id: "ok_check",
          label: "Passing check",
          expected: 1,
          observed: 1,
          passed: true,
          severity: "error",
        },
      ],
    });
    assert.equal(explicitDivergedWins.fidelityStatus, "diverged");
    assert.equal(explicitDivergedWins.physicsVerdict, "blocked_by_fidelity");
    assert.equal(explicitDivergedWins.overallVerdict, "failed");
  });

  it("blocks passed verdict when requestedSpec is set but resolvedSpec is missing, and checks engine & fem_demag mismatches", () => {
    const missingResolved = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "single" },
      resolvedSpec: null,
      fidelityChecks: [],
    });
    assert.equal(missingResolved.executionStatus, "completed");
    assert.equal(missingResolved.physicsVerdict, "incomplete");
    assert.equal(missingResolved.overallVerdict, "incomplete");
    assert.ok(missingResolved.reasons.includes("MISSING_RESOLVED_SOLVER_SPEC"));

    const engineMismatch = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: { engine: "mumax3", discretization: "fdm", device: "gpu", precision: "single" },
      resolvedSpec: { engine: "fullmag", discretization: "fdm", device: "gpu", precision: "single" },
      fidelityChecks: [],
    });
    assert.equal(engineMismatch.executionStatus, "failed");
    assert.equal(engineMismatch.overallVerdict, "failed");
    assert.ok(engineMismatch.reasons.includes("ENGINE_MISMATCH"));

    const femDemagMismatch = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        fem_demag: "poisson_robin",
      },
      resolvedSpec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        fem_demag: "poisson_dirichlet",
      },
      fidelityChecks: [],
    });
    assert.equal(femDemagMismatch.executionStatus, "failed");
    assert.equal(femDemagMismatch.overallVerdict, "failed");
    assert.ok(femDemagMismatch.reasons.includes("FEM_DEMAG_MISMATCH"));

    const femDemagAutoAllowed = evaluateThreePartVerdict({
      baseExecutionStatus: "completed",
      basePhysicsVerdict: "passed",
      requestedSpec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        fem_demag: "auto",
      },
      resolvedSpec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        fem_demag: "poisson_robin",
      },
      fidelityChecks: [],
    });
    assert.equal(femDemagAutoAllowed.executionStatus, "completed");
    assert.equal(femDemagAutoAllowed.physicsVerdict, "passed");
    assert.equal(femDemagAutoAllowed.overallVerdict, "passed");
  });

  it("computes full-grid norms, worstIndex, and pass/fail in alignAndCompareSeries before downsampling", () => {
    const n = 1000;
    const spikeIdx = 503; // Falls between uniformly downsampled slots when maxPoints = 100
    const x: number[] = [];
    const baseY: number[] = [];
    const candY: number[] = [];
    for (let i = 0; i < n; i += 1) {
      x.push(i * 1e-12);
      const v = Math.sin(i * 0.01);
      baseY.push(v);
      candY.push(i === spikeIdx ? v + 0.25 : v);
    }

    const cmp = alignAndCompareSeries(
      { x, y: baseY },
      { x, y: candY },
      { atol: 1e-3, rtol: 0, maxPoints: 100 },
    );
    assert.ok(cmp);
    assert.equal(cmp.fullPointCount, n);
    assert.equal(cmp.xValues.length, 100);
    assert.equal(cmp.passed, false);
    assert.equal(cmp.worstIndex, spikeIdx);
    assert.ok(Math.abs(cmp.maxAbsError - 0.25) < 1e-12);
    assert.ok(Math.abs(cmp.l2Error - 0.25) < 1e-12);
    assert.ok(Math.abs(cmp.rmsError - 0.25 / Math.sqrt(n)) < 1e-12);
    assert.ok((cmp.toleranceBudgetPct ?? 0) > 100);
    // Chart display also preserves the worst spike
    assert.ok(cmp.deltaValues.some((d) => Math.abs(d - 0.25) < 1e-12));
  });
});

import { describe, expect, it } from "vitest";

import { buildFrequencyResponseSolverDiagnosticsSummary } from "./frequencyDomainResponseSummaries.model";

describe("buildFrequencyResponseSolverDiagnosticsSummary", () => {
  it("reports cuDSS solver algorithm, fallback status, unconverged point warnings, and max relative residual", () => {
    const summary = buildFrequencyResponseSolverDiagnosticsSummary(
      {
        resolved_solver_method: "gpu_sparse_direct",
        fallback_used: true,
        fallback_reason: "ruiz_scaled_retry",
        point_diagnostics: [
          { converged: true },
          { converged: false },
          { converged: true },
        ],
        max_relative_residual_l2_norm: 1.25e-8,
      },
      [
        { residualNorm: 1e-10, residualRelativeL2: 2.5e-7 },
        { residualNorm: 1e-9, residualRelativeL2: 1e-11 },
      ],
    );

    expect(summary.solverAlgorithm).toBe("gpu_sparse_direct");
    expect(summary.fallbackStatus).toBe("fallback used (ruiz_scaled_retry)");
    expect(summary.convergenceStatus).toBe("2/3 converged (1 unconverged)");
    expect(summary.maxRelativeResidual).not.toBe("not available");
    expect(summary.maxRelativeResidual).toContain("2.5");
  });

  it("parses real native solver.v1.json field names and treats gpu_direct_policy_auto_selected_cudss as non-fallback", () => {
    const summary = buildFrequencyResponseSolverDiagnosticsSummary(
      {
        resolved_solver_method: "gpu_sparse_direct",
        direct_solver_package: "cudss",
        validation_fallback_used: false,
        solver_fallback_reason: "gpu_direct_policy_auto_selected_cudss",
        completed_frequency_point_count: 5,
        requested_frequency_point_count: 5,
        max_magnetic_relative_residual_l2: 1.2e-10,
      },
      [],
    );

    expect(summary.solverAlgorithm).toBe("gpu_sparse_direct (cudss)");
    expect(summary.fallbackStatus).toBe("none");
    expect(summary.convergenceStatus).toBe("5/5 converged");
    expect(summary.maxRelativeResidual).toContain("1.2");
  });

  it("defaults cleanly when diagnostics payload is absent", () => {
    const summary = buildFrequencyResponseSolverDiagnosticsSummary(null, []);
    expect(summary).toEqual({
      solverAlgorithm: "not reported",
      fallbackStatus: "not reported",
      convergenceStatus: "not reported",
      maxRelativeResidual: "not available",
    });
  });
});

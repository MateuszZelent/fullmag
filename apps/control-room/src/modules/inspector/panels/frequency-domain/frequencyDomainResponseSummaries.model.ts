import type { FrequencyResponsePoint } from "@/shared/domain/analysis/frequencyDomainChartModels";
import {
  record,
  finiteNumber,
  nonnegativeFiniteNumber,
  stringValue,
  formatNumber,
} from "./frequencyDomainResultFormatting";

export interface FrequencyResponsePointResidualSummary {
  absoluteL2: number | null;
  relativeL2: number | null;
  reported: number | null;
}

export interface FrequencyResponseSolverDiagnosticsSummary {
  solverAlgorithm: string;
  fallbackStatus: string;
  convergenceStatus: string;
  maxRelativeResidual: string;
}

export function countResidualEvidencePoints(
  points: readonly {
    residualAbsoluteL2?: number | null;
    residualNorm: number | null;
    residualRelativeL2?: number | null;
  }[],
): number {
  return points.filter((point) =>
    (typeof point.residualNorm === "number" && Number.isFinite(point.residualNorm)) ||
    nonnegativeFiniteNumber(point.residualAbsoluteL2) != null ||
    nonnegativeFiniteNumber(point.residualRelativeL2) != null,
  ).length;
}

export function buildFrequencyResponsePointResidualSummary(
  payload: unknown,
  point: Pick<
    FrequencyResponsePoint,
    "residualAbsoluteL2" | "residualNorm" | "residualRelativeL2"
  > | null,
): FrequencyResponsePointResidualSummary {
  const resource = record(payload);
  return {
    absoluteL2:
      nonnegativeFiniteNumber(resource?.residual_l2_norm) ??
      nonnegativeFiniteNumber(point?.residualAbsoluteL2),
    relativeL2:
      nonnegativeFiniteNumber(resource?.relative_residual_l2_norm) ??
      nonnegativeFiniteNumber(point?.residualRelativeL2),
    reported:
      finiteNumber(resource?.residual_norm ?? resource?.relative_residual_norm) ??
      finiteNumber(point?.residualNorm),
  };
}

export function buildFrequencyResponseSolverDiagnosticsSummary(
  diagnosticsPayload: unknown,
  points: readonly Pick<
    FrequencyResponsePoint,
    "residualNorm" | "residualRelativeL2"
  >[],
): FrequencyResponseSolverDiagnosticsSummary {
  const diag = record(diagnosticsPayload);
  const solverAlgorithm =
    stringValue(diag?.resolved_solver_method) ??
    stringValue(diag?.solver_algorithm) ??
    stringValue(diag?.solver_method) ??
    stringValue(diag?.linear_solver) ??
    "not reported";

  let fallbackStatus = "not reported";
  if (typeof diag?.fallback_used === "boolean") {
    if (diag.fallback_used) {
      const reason = stringValue(diag.fallback_reason);
      fallbackStatus = reason ? `fallback used (${reason})` : "fallback used";
    } else {
      fallbackStatus = "none";
    }
  } else if (stringValue(diag?.fallback_reason)) {
    fallbackStatus = `fallback used (${stringValue(diag?.fallback_reason)})`;
  }

  let convergedCount: number | null = null;
  let totalCount: number | null = null;
  const diagConverged = finiteNumber(diag?.converged_point_count ?? diag?.converged_count);
  const diagTotal = finiteNumber(diag?.total_point_count ?? diag?.frequency_point_count);
  const diagUnconverged = finiteNumber(diag?.unconverged_point_count ?? diag?.unconverged_count);
  if (diagConverged != null && diagTotal != null && diagTotal >= 0) {
    convergedCount = Math.round(diagConverged);
    totalCount = Math.round(diagTotal);
  } else if (diagUnconverged != null && points.length > 0) {
    totalCount = points.length;
    convergedCount = Math.max(0, points.length - Math.round(diagUnconverged));
  } else if (Array.isArray(diag?.point_diagnostics) && diag.point_diagnostics.length > 0) {
    totalCount = diag.point_diagnostics.length;
    convergedCount = diag.point_diagnostics.filter((entry) => {
      const rec = record(entry);
      return rec?.converged === true;
    }).length;
  }

  let convergenceStatus = "not reported";
  if (convergedCount != null && totalCount != null) {
    const unconverged = Math.max(0, totalCount - convergedCount);
    convergenceStatus =
      unconverged > 0
        ? `${convergedCount}/${totalCount} converged (${unconverged} unconverged)`
        : `${convergedCount}/${totalCount} converged`;
  } else if (typeof diag?.converged === "boolean") {
    convergenceStatus = diag.converged ? "converged" : "unconverged";
  }

  let maxRel = nonnegativeFiniteNumber(
    diag?.max_relative_residual_l2_norm ?? diag?.max_relative_residual,
  );
  for (const pt of points) {
    const rel =
      nonnegativeFiniteNumber(pt.residualRelativeL2) ??
      nonnegativeFiniteNumber(pt.residualNorm);
    if (rel != null) {
      maxRel = maxRel == null ? rel : Math.max(maxRel, rel);
    }
  }

  return {
    solverAlgorithm,
    fallbackStatus,
    convergenceStatus,
    maxRelativeResidual: maxRel == null ? "not available" : formatNumber(maxRel),
  };
}

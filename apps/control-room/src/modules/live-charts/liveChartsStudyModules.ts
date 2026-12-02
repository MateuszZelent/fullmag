import type {
  FrequencyDomainJsonArtifactResource,
  FrequencyDomainManifestResource,
  HysteresisMetricsResource,
  HysteresisPointsResource,
  StageExecutionResource,
} from "@/kernel/api/apiTypes";
import { ANALYSIS_HYSTERESIS_POINTS_PATH } from "@/kernel/api/apiPaths";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import {
  buildFrequencyResponseChartModel,
  frequencyDomainManifestPayload,
} from "@/shared/domain/analysis/frequencyDomainChartModels";

export interface ActiveHysteresisModuleInfo {
  stageId: string;
  label: string;
}

export interface ActiveFmrModuleInfo {
  stageId: string | null;
  label: string;
}

export interface ActiveLiveStudyModules {
  hysteresis: ActiveHysteresisModuleInfo | null;
  fmr: ActiveFmrModuleInfo | null;
}

export const EMPTY_ACTIVE_STUDY_MODULES: ActiveLiveStudyModules = Object.freeze({
  hysteresis: null,
  fmr: null,
});

const FMR_STAGE_KINDS = new Set([
  "frequency_response",
  "fft_response",
  "eigenmodes",
]);

/**
 * Strictly dynamic detection of contextual study modules (Hysteresis M(H) and
 * FMR χ″(f)). Never hardcoded on — tabs appear ONLY when the active Study /
 * StageExecutionResource or published frequency-domain manifest activates them.
 */
export function detectActiveLiveStudyModules(
  stageExecution: StageExecutionResource | null | undefined,
  frequencyManifest: FrequencyDomainManifestResource | null | undefined,
): ActiveLiveStudyModules {
  let hysteresis: ActiveHysteresisModuleInfo | null = null;
  let fmr: ActiveFmrModuleInfo | null = null;

  if (stageExecution && Array.isArray(stageExecution.stages)) {
    const activeStage =
      typeof stageExecution.active_stage_index === "number"
        ? stageExecution.stages.find(
            (stage) => stage.index === stageExecution.active_stage_index,
          )
        : undefined;

    const hystStage =
      (activeStage?.kind === "hysteresis" ? activeStage : undefined) ??
      [...stageExecution.stages]
        .reverse()
        .find(
          (stage) =>
            stage.kind === "hysteresis" &&
            (stage.status === "running" || stage.status === "completed"),
        );

    if (hystStage?.stage_id) {
      hysteresis = {
        stageId: hystStage.stage_id,
        label: hystStage.label?.trim() || "Hysteresis",
      };
    }

    const fmrStage =
      (activeStage?.kind && FMR_STAGE_KINDS.has(activeStage.kind)
        ? activeStage
        : undefined) ??
      [...stageExecution.stages]
        .reverse()
        .find(
          (stage) =>
            Boolean(stage.kind && FMR_STAGE_KINDS.has(stage.kind)) &&
            (stage.status === "running" || stage.status === "completed"),
        );

    if (fmrStage) {
      fmr = {
        stageId: fmrStage.stage_id ?? null,
        label: fmrStage.label?.trim() || "FMR Spectrum",
      };
    }
  }

  if (!fmr && frequencyManifest) {
    const responseStatus = frequencyManifest.response?.status;
    if (
      responseStatus &&
      responseStatus !== "missing" &&
      responseStatus !== "unavailable" &&
      responseStatus !== "not_configured"
    ) {
      fmr = {
        stageId: null,
        label: "FMR Spectrum",
      };
    }
  }

  return { hysteresis, fmr };
}

/**
 * Convert published HysteresisPointsResource into descending / ascending M(H)
 * ChartSeries traces using real physical field [mT] and ⟨m∥⟩ [1] coordinates.
 */
export function buildLiveHysteresisSeries(
  resource: HysteresisPointsResource | null | undefined,
): ChartSeries[] {
  if (!resource || !Array.isArray(resource.points) || resource.points.length === 0) {
    return [];
  }

  const branchGroups = new Map<string, { x: number; y: number; rowIndex: number }[]>();

  resource.points.forEach((pt, idx) => {
    const x = Number(pt.field_value_mT);
    const y = Number(pt.m_parallel);
    if (!Number.isFinite(x) || !Number.isFinite(y)) return;

    const explicitBranch = pt.branch_id?.trim();
    let branchKey = explicitBranch || "sweep";
    if (!explicitBranch && idx > 0) {
      const prev = resource.points[idx - 1];
      if (prev && Number.isFinite(prev.field_value_mT)) {
        branchKey = x <= prev.field_value_mT ? "descending" : "ascending";
      }
    }
    const list = branchGroups.get(branchKey) ?? [];
    list.push({ rowIndex: pt.point_id ?? idx, x, y });
    branchGroups.set(branchKey, list);
  });

  const resourceKey = ANALYSIS_HYSTERESIS_POINTS_PATH.replace(
    "{stage_id}",
    encodeURIComponent(resource.stage_id),
  );

  return [...branchGroups.entries()].map(([branchId, points]) => ({
    columnId: branchId,
    dataRevision: resource.revision,
    id: `hysteresis:${resource.stage_id}:${branchId}`,
    kind: "line" as const,
    label: formatBranchLabel(branchId),
    points,
    quantity: "m_parallel",
    source: {
      kind: "data.table.rows" as const,
      resourceKey,
      tableId: resource.stage_id,
    },
    status: "ready" as const,
    unit: "1",
    xUnit: "mT",
  }));
}

function formatBranchLabel(branchId: string): string {
  const lower = branchId.toLowerCase();
  if (lower.includes("desc") || lower === "down") return "Descending branch";
  if (lower.includes("asc") || lower === "up") return "Ascending branch";
  if (lower === "sweep") return "⟨m∥⟩(μ₀H)";
  return branchId.replaceAll("_", " ");
}

/** Format real finite coercivity & remanence metrics for the Hysteresis header badge. */
export function formatHysteresisMetricsSummary(
  metricsResource: HysteresisMetricsResource | null | undefined,
): string | null {
  const m = metricsResource?.metrics;
  if (!m) return null;
  const parts: string[] = [];
  if (typeof m.H_c === "number" && Number.isFinite(m.H_c)) {
    parts.push(`Hc = ${Number(m.H_c.toPrecision(3))} mT`);
  }
  const mr =
    typeof m.M_r_plus === "number" && Number.isFinite(m.M_r_plus)
      ? m.M_r_plus
      : typeof m.M_r_minus === "number" && Number.isFinite(m.M_r_minus)
        ? Math.abs(m.M_r_minus)
        : null;
  if (mr !== null) {
    parts.push(`Mr = ${Number(mr.toPrecision(3))}`);
  }
  return parts.length > 0 ? parts.join(" · ") : null;
}

/**
 * Convert published FrequencyDomain response sweep into live FMR ChartSeries[]
 * via the canonical frequencyDomainChartModels builder.
 */
export function buildLiveFmrSeries(
  sweepResource: FrequencyDomainJsonArtifactResource | null | undefined,
  manifestResource: FrequencyDomainManifestResource | null | undefined,
): ChartSeries[] {
  if (!sweepResource?.payload) return [];
  const manifestPayload = frequencyDomainManifestPayload(manifestResource);
  const built = buildFrequencyResponseChartModel(sweepResource, manifestPayload);
  return built.series
    .filter((entry) => entry.points.length > 0)
    .map((entry) => ({
      columnId: entry.quantity,
      dataRevision: sweepResource.revision ?? null,
      id: entry.id,
      kind: entry.kind ?? "line",
      label: entry.label,
      points: entry.points,
      quantity: entry.quantity,
      source: entry.source,
      status: "ready" as const,
      unit: entry.unit,
      xUnit: entry.xUnit,
    }));
}

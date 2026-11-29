import {
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
  resolveStageAnalyzeTarget,
  type AnalyzeModuleId,
  type OpenAnalyzeForSourceInput,
} from "@/kernel/analysis";
import type { StudyStageResult } from "@/kernel/api/apiTypes";
import { createCommandContext } from "@/kernel/commands/commandContext";
import type { KernelApi } from "@/kernel/types";

import type { StudyStageModel } from "../StudyInspectorPanelModel";

const STAGE_ANALYZE_MODULE_LABELS: Readonly<Record<string, string>> = {
  "analysis.runs": "Runs & Sweeps",
  "analysis.dispersion": "Dispersion",
  "analysis.resonance": "FMR & Resonance",
  "analysis.eigensolve": "Eigensolve",
  "analysis.hysteresis": "Hysteresis",
  "analysis.postprocess": "Postprocess",
};

const TIME_DOMAIN_LIVE_CHART_STAGES = new Set<string>([
  "run",
  "relax",
  "hysteresis",
  "autosave",
  "table_autosave",
  "time_domain",
]);

export function stageAnalyzeModuleLabel(moduleId: AnalyzeModuleId): string {
  return STAGE_ANALYZE_MODULE_LABELS[moduleId] ?? moduleId.replace(/^analysis\./, "");
}

export function buildSavedStageResultAnalyzeInput(
  result: StudyStageResult,
  stageKind?: string,
  stageConfig?: Readonly<Record<string, unknown>> | null,
): OpenAnalyzeForSourceInput {
  const target = resolveStageAnalyzeTarget(stageKind ?? "run", stageConfig);
  const stageLabel = result.authored_stage_id ?? result.source.step_id;
  const stageResultKey = `${result.source.step_id}:${result.source.case_id}:${result.source.attempt_id}`;
  return {
    source: {
      kind: "saved-run",
      id: `saved-run:${result.source.run_id}:${stageResultKey}`,
      runId: result.source.run_id,
      stageResultId: stageResultKey,
      label: `${stageLabel} · ${result.source.run_id}`,
    },
    moduleId: target.moduleId,
    focus: { stageId: stageLabel },
    viewSurface: "analyze-3d",
    ...(target.rightToolId ? { rightToolId: target.rightToolId } : {}),
  };
}

export function openStageResultInAnalyze(
  kernel: KernelApi | null | undefined,
  result: StudyStageResult,
  stageKind?: string,
  stageConfig?: Readonly<Record<string, unknown>> | null,
): void {
  if (!kernel) return;
  const input = buildSavedStageResultAnalyzeInput(result, stageKind, stageConfig);
  if (kernel.commands?.get?.(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID)) {
    void kernel.commands.execute(
      OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
      createCommandContext("inspector", kernel, { input }),
    );
    return;
  }
  void openAnalyzeForSource(input, {
    analysisContext: kernel.analysisContext,
    layout: kernel.layout,
  });
}

export function buildStageLiveTelemetryAnalyzeAction(
  stageModel: Pick<StudyStageModel, "kind" | "label" | "stageId" | "status">,
  options: {
    readonly runId?: string | null;
    readonly sessionId?: string | null;
    readonly stageConfig?: Readonly<Record<string, unknown>> | null;
  } = {},
): {
  readonly input: OpenAnalyzeForSourceInput;
  readonly isTimeDomain: boolean;
  readonly moduleLabel: string;
} {
  const normalizedKind = stageModel.kind.trim().toLowerCase();
  const target = resolveStageAnalyzeTarget(normalizedKind, options.stageConfig);
  const moduleLabel = stageAnalyzeModuleLabel(target.moduleId);
  const normalizedStatus = stageModel.status.trim().toLowerCase();
  const sourceStatus: "running" | "partial" | "completed" | "failed" =
    normalizedStatus === "completed"
      ? "completed"
      : normalizedStatus === "failed"
        ? "failed"
        : "partial";
  const runId = options.runId?.trim() || "current";
  const sessionId = options.sessionId?.trim() || "current";
  const stageId = stageModel.stageId ?? undefined;
  return {
    input: {
      source: {
        kind: "active-study",
        id: `active-study:${runId}`,
        sessionId,
        runId,
        ...(stageId ? { stageId } : {}),
        status: sourceStatus,
        label: stageModel.label || stageId || "Active Study",
      },
      moduleId: target.moduleId,
      ...(stageId ? { focus: { stageId } } : {}),
      ...(target.rightToolId ? { rightToolId: target.rightToolId } : {}),
      ...(target.viewSurface ? { viewSurface: target.viewSurface } : {}),
      ...(target.splitMode ? { splitMode: target.splitMode } : {}),
    },
    isTimeDomain: TIME_DOMAIN_LIVE_CHART_STAGES.has(normalizedKind),
    moduleLabel,
  };
}

import {
  buildActiveStudySourceId,
  buildSavedStudyStageResultFieldRef,
  derivedDatasetRegistry,
  hasStudyResultProjectsApi,
  loadSavedStudyStageResultIntoCache,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
  resolveStageAnalyzeTarget,
  SAVED_STUDY_MAGNETIZATION_QUANTITY,
  savedStudyStageResultIdentityKey,
  type ActiveResultFieldRef,
  type AnalyzeModuleId,
  type DerivedDatasetRegistry,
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
  "analysis.fft-spectrum": "FFT Spectrum",
  "analysis.time-traces": "Time Traces",
  "analysis.space-time-fft": "Space-Time FFT",
  "analysis.stft": "STFT / Wavelet",
  "analysis.core-tracking": "Core Tracking",
  "analysis.comparison": "Comparison",
  "analysis.analytical-study": "Analytical Study",
  "analysis.postprocess": "FFT Spectrum",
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
  options: {
    readonly activeResultFieldRef?: ActiveResultFieldRef;
  } = {},
): OpenAnalyzeForSourceInput {
  const stageLabel = result.authored_stage_id ?? result.source.step_id;
  const stageResultKey = savedStudyStageResultIdentityKey(result);
  const fieldRef =
    options.activeResultFieldRef ?? buildSavedStudyStageResultFieldRef(result);
  return {
    source: {
      kind: "saved-run",
      id: `saved-run:${result.source.run_id}:${stageResultKey}`,
      runId: result.source.run_id,
      projectId: result.project_id,
      stageResultId: stageResultKey,
      studyStageResult: structuredClone(result),
      discretization: fieldRef.discretization === "fem" ? "fem" : "fdm",
      label: `${stageLabel} · ${result.source.case_id} · ${result.source.run_id}`,
    },
    openIntent: "open-result",
    resultId: stageResultKey,
    // Previewing a saved stage magnetization state always targets Analyze 3D
    // with the selected saved state's published field reference — never a
    // destination stage's eigenmodes/resonance module.
    moduleId: "analysis.fft-spectrum",
    focus: { stageId: stageLabel },
    viewSurface: "analyze-3d",
    activeResultFieldRef: fieldRef,
    availableSpatialQuantities: [SAVED_STUDY_MAGNETIZATION_QUANTITY],
  };
}

export interface OpenStageResultInAnalyzeOptions {
  readonly datasetRegistry?: DerivedDatasetRegistry;
  readonly signal?: AbortSignal;
}

/**
 * Loads the selected saved `StudyStageResult` state descriptor, topology,
 * support, and magnetization, publishes its field reference into Analyze
 * Studio, and enters Analyze 3D showing that exact saved state.
 */
export async function openStageResultInAnalyze(
  kernel: KernelApi | null | undefined,
  result: StudyStageResult,
  options: OpenStageResultInAnalyzeOptions = {},
): Promise<void> {
  if (!kernel) return;
  let activeResultFieldRef: ActiveResultFieldRef | undefined;
  if (hasStudyResultProjectsApi(kernel.api)) {
    try {
      const loaded = await loadSavedStudyStageResultIntoCache(
        kernel.api,
        result,
        {
          datasetRegistry:
            options.datasetRegistry ?? kernel.derivedDatasets ?? derivedDatasetRegistry,
          signal: options.signal,
        },
      );
      activeResultFieldRef = loaded.fieldRef;
    } catch {
      // Fall through with the canonical studyStageResult fieldRef so Analyze 3D
      // opens and surfaces the load error cleanly in SpatialModeViewerPane.
    }
  }
  const input = buildSavedStageResultAnalyzeInput(result, {
    activeResultFieldRef,
  });
  if (kernel.commands?.get?.(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID)) {
    await kernel.commands.execute(
      OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
      createCommandContext("inspector", kernel, { input }),
    );
    return;
  }
  await openAnalyzeForSource(input, {
    analysisContext: kernel.analysisContext,
    api: kernel.api,
    layout: kernel.layout,
  });
}

export function buildStageLiveTelemetryAnalyzeAction(
  stageModel: Pick<StudyStageModel, "kind" | "label" | "stageId" | "status">,
  options: {
    readonly runId?: string | null;
    readonly sessionId?: string | null;
    readonly sessionScopeKey?: string | null;
    readonly apiBaseUrl?: string | null;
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
  const isRawTimeTrajectoryStage =
    normalizedKind === "run" ||
    normalizedKind === "autosave" ||
    normalizedKind === "table_autosave" ||
    normalizedKind === "time_domain";
  return {
    input: {
      source: {
        kind: "active-study",
        id: buildActiveStudySourceId({
          apiBaseUrl: options.apiBaseUrl,
          sessionId,
          sessionScopeKey: options.sessionScopeKey,
          runId,
        }),
        sessionId,
        runId,
        ...(stageId ? { stageId } : {}),
        status: sourceStatus,
        label: stageModel.label || stageId || "Active Study",
      },
      openIntent: isRawTimeTrajectoryStage ? "open-source" : "open-result",
      ...(!isRawTimeTrajectoryStage
        ? { resultId: `${target.moduleId}:${stageId ?? normalizedKind}` }
        : {}),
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

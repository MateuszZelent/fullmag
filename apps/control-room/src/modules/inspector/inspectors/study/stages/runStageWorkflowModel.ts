import type { SceneResource } from "@/kernel/api/apiTypes";

import { regionalFieldDriveSamplingContext } from "../../../panels/RegionalFieldDrivePanelModel";
import type { StudyStageDraft } from "../../../panels/StudyStageAuthoringModel";
import { formatEngineering } from "../../../panels/stages/samplingPresentation";
import {
  resolveStudyWorkflowStateBefore,
  validateStudyWorkflow,
  type EffectiveStudyWorkflowState,
} from "../../../panels/stages/studyWorkflowState";
import type { RunWorkflowDisplayInfo } from "./stageShared";

export function buildRunWorkflowDisplayInfo(params: {
  readonly sceneData: SceneResource | null | undefined;
  readonly selectedStageIndex: number;
  readonly stageDrafts: readonly StudyStageDraft[];
  readonly stageId: string;
}): RunWorkflowDisplayInfo {
  const { sceneData, selectedStageIndex, stageDrafts, stageId } = params;
  const wf: EffectiveStudyWorkflowState = resolveStudyWorkflowStateBefore(
    stageDrafts,
    selectedStageIndex,
  );
  const precedingDrives = stageDrafts
    .slice(0, Math.max(0, selectedStageIndex))
    .filter(
      (c) =>
        c.stageEnabled !== false &&
        c.kind === "add_field_drive" &&
        c.fieldDrive.enabled &&
        (c.fieldDrive.activation.kind === "all_time_evolution" ||
          c.fieldDrive.activation.stage_ids.includes(stageId)),
    );
  const sincCutoffs = precedingDrives
    .filter((c) => c.fieldDrive.waveform.kind === "sinc_pulse")
    .map((c) =>
      c.fieldDrive.waveform.kind === "sinc_pulse"
        ? c.fieldDrive.waveform.cutoff_hz
        : Number.NaN,
    )
    .filter((hz) => Number.isFinite(hz) && hz > 0);
  const sincCutoffHz =
    sincCutoffs.length > 0 ? Math.max(...sincCutoffs) : null;
  const solverDtS = regionalFieldDriveSamplingContext(sceneData ?? null, null).solverDtS;
  const mFieldOutput =
    wf.outputs.find((o) => o.quantity === "m" && o.outputKind === "field") ??
    null;
  const primaryFieldOutput = mFieldOutput ?? wf.outputs[0] ?? null;
  const fieldEveryS =
    primaryFieldOutput?.everySeconds !== null &&
    primaryFieldOutput?.everySeconds !== undefined &&
    Number.isFinite(primaryFieldOutput.everySeconds) &&
    primaryFieldOutput.everySeconds > 0
      ? primaryFieldOutput.everySeconds
      : null;
  const tablePeriodS =
    wf.tableAutosave?.samplePeriodS !== null &&
    wf.tableAutosave?.samplePeriodS !== undefined &&
    Number.isFinite(wf.tableAutosave.samplePeriodS) &&
    wf.tableAutosave.samplePeriodS > 0
      ? wf.tableAutosave.samplePeriodS
      : null;
  const effectiveSampling =
    wf.fftResponse?.analysis === "unsupported"
      ? null
      : wf.fftResponse?.analysis === "finite_k"
        ? mFieldOutput
        : wf.tableAutosave;
  const isFiniteK = wf.fftResponse?.analysis === "finite_k";
  const coupledPeriodS = isFiniteK
    ? (mFieldOutput?.everySeconds &&
        Number.isFinite(mFieldOutput.everySeconds) &&
        mFieldOutput.everySeconds > 0
        ? mFieldOutput.everySeconds
        : null)
    : (tablePeriodS ?? fieldEveryS);
  const coupledClockLabel = isFiniteK
    ? mFieldOutput
      ? `Field m (${mFieldOutput.sourceStageId})`
      : "Field m (not configured)"
    : tablePeriodS
      ? `Table clock (${wf.tableAutosave?.sourceStageId ?? "table"})`
      : fieldEveryS
        ? `Field ${primaryFieldOutput?.quantity ?? "output"} (${primaryFieldOutput?.sourceStageId ?? "autosave"})`
        : null;
  const wfIssues = validateStudyWorkflow(stageDrafts)
    .filter((issue) => issue.index === selectedStageIndex)
    .map((issue) => ({ message: issue.message, severity: issue.severity }));
  const uniqueTableCols = new Set<string>([
    "t",
    "step",
    ...(wf.tableAutosave?.quantities
      .map((q) => q.trim().toLowerCase())
      .filter(Boolean) ?? ["mx", "my", "mz"]),
  ]);

  return {
    activeDriveSummary:
      precedingDrives.length > 0
        ? precedingDrives
            .map((c) => c.fieldDrive.name || c.stageId)
            .join(", ")
        : "No active preceding drive",
    activeFftSummary: wf.fftResponse
      ? wf.fftResponse.readOnly
        ? `Read-only imported ${wf.fftResponse.analysis} (${wf.fftResponse.sourceStageId})`
        : `ON: ${wf.fftResponse.analysis}, ${wf.fftResponse.responseComponent}, ${wf.fftResponse.window} (${wf.fftResponse.sourceStageId})`
      : "OFF",
    activeOutputsSummary:
      wf.outputs.length > 0
        ? wf.outputs
            .map(
              (output) =>
                `${output.quantity} ${
                  output.everySeconds && Number.isFinite(output.everySeconds)
                    ? `every ${formatEngineering(output.everySeconds, "s")}`
                    : "(auto cadence)"
                } (${output.sourceStageId})`,
            )
            .join("; ")
        : "None — scalar table only unless Stage Autosave is enabled",
    coupledClockLabel,
    coupledPeriodS,
    effectiveSampling,
    fieldEveryS,
    sincCutoffHz,
    solverDtLabel: solverDtS
      ? `${formatEngineering(solverDtS, "s")} — configured in Study › Execution`
      : "Configured globally in Study › Execution",
    tableColumnCount: uniqueTableCols.size,
    tablePeriodS,
    tableQuantitiesSummary: wf.tableAutosave?.quantities.join(", ") || "None",
    tableSourceStageId: wf.tableAutosave?.sourceStageId ?? null,
    workflowIssues: wfIssues,
  };
}

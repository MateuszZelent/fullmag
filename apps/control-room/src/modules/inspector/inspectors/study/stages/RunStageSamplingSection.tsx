"use client";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";

import { regionalFieldDriveSamplingContext } from "../../../panels/RegionalFieldDrivePanelModel";
import type { StudyStageDraft } from "../../../panels/StudyStageAuthoringModel";
import { SamplingPlanCard } from "../../../panels/study/ConnectedInspectorSpec";
import { SamplingDiagnostics } from "../../../panels/stages/SamplingDiagnostics";
import { formatEngineering } from "../../../panels/stages/samplingPresentation";
import {
  resolveStudyWorkflowStateBefore,
  validateStudyWorkflow,
  type EffectiveStudyWorkflowState,
} from "../../../panels/stages/studyWorkflowState";
import type { RunWorkflowDisplayInfo } from "./stageShared";

export function resolveRunWorkflowDisplayInfo(
  stageDrafts: readonly StudyStageDraft[],
  selectedStageIndex: number,
  stageId: string,
  sceneData: SceneResource | null,
): RunWorkflowDisplayInfo {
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
  const solverDtS = regionalFieldDriveSamplingContext(sceneData, null).solverDtS;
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

export function resolveSceneActiveNodeCount(
  scene: SceneResource | null,
): number | undefined {
  if (!scene || typeof scene !== "object") return undefined;
  const raw = scene as Record<string, unknown>;
  const tryGrid = (candidate: unknown): number | undefined => {
    if (!candidate || typeof candidate !== "object") return undefined;
    const rec = candidate as Record<string, unknown>;
    for (const key of ["grid_cells", "cells", "size_cells", "dimensions"]) {
      const arr = rec[key];
      if (Array.isArray(arr) && arr.length >= 3) {
        const a = Number(arr[0]);
        const b = Number(arr[1]);
        const c = Number(arr[2]);
        if (
          Number.isFinite(a) &&
          Number.isFinite(b) &&
          Number.isFinite(c) &&
          a > 0 &&
          b > 0 &&
          c > 0
        ) {
          return Math.round(a * b * c);
        }
      }
    }
    const nx = Number(rec.nx);
    const ny = Number(rec.ny);
    const nz = Number(rec.nz ?? 1);
    if (
      Number.isFinite(nx) &&
      Number.isFinite(ny) &&
      Number.isFinite(nz) &&
      nx > 0 &&
      ny > 0 &&
      nz > 0
    ) {
      return Math.round(nx * ny * nz);
    }
    for (const key of ["active_node_count", "node_count", "cell_count"]) {
      const n = Number(rec[key]);
      if (Number.isFinite(n) && n > 0) return Math.round(n);
    }
    return undefined;
  };
  return (
    tryGrid(raw.mesh) ??
    tryGrid(raw.grid) ??
    tryGrid((raw.study as Record<string, unknown> | undefined)?.mesh) ??
    tryGrid((raw.study as Record<string, unknown> | undefined)?.grid)
  );
}

export function RunStageSamplingSection({
  activeNodeCount,
  effectiveSamplePeriodS,
  onAddFieldAutosave,
  onEditTableClock,
  onUntilSecondsChange,
  resolvedWorkflow,
  untilSeconds,
}: {
  readonly activeNodeCount: number | undefined;
  readonly effectiveSamplePeriodS: number | null;
  readonly onAddFieldAutosave?: () => void;
  readonly onEditTableClock?: () => void;
  readonly onUntilSecondsChange: (untilSeconds: number) => void;
  readonly resolvedWorkflow: RunWorkflowDisplayInfo;
  readonly untilSeconds: number;
}) {
  const currentN =
    effectiveSamplePeriodS && effectiveSamplePeriodS > 0 && untilSeconds > 0
      ? Math.max(1, Math.round(untilSeconds / effectiveSamplePeriodS))
      : null;
  const currentDfGHz = untilSeconds > 0 ? 1 / (untilSeconds * 1e9) : null;

  return (
    <div className="grid gap-2">
      <SamplingPlanCard
        activeNodeCount={activeNodeCount}
        durationS={untilSeconds}
        fieldEveryS={resolvedWorkflow.fieldEveryS}
        nyquistClockLabel={resolvedWorkflow.coupledClockLabel}
        nyquistPeriodS={effectiveSamplePeriodS}
        onAddFieldAutosave={onAddFieldAutosave}
        onEditTableClock={onEditTableClock}
        sincCutoffHz={resolvedWorkflow.sincCutoffHz}
        tableColumnCount={resolvedWorkflow.tableColumnCount}
        tablePeriodS={resolvedWorkflow.tablePeriodS}
        tableSourceStageId={resolvedWorkflow.tableSourceStageId}
      />
      <div
        className="grid gap-2 rounded border border-fm-subtle bg-fm-app p-2"
        data-slot="run-stage-spectral-authoring"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="grid gap-0.5">
            <span className="text-fm-2xs font-medium text-fm-secondary">
              Spectral Target Authoring (couples to Duration t_end)
            </span>
            <span className="text-fm-2xs text-fm-muted">
              {resolvedWorkflow.coupledClockLabel
                ? `Coupled clock: ${resolvedWorkflow.coupledClockLabel}`
                : "Coupled clock: none active (set a Table or Field Autosave clock first)"}
            </span>
          </div>
          {effectiveSamplePeriodS ? (
            <div className="flex flex-wrap items-center gap-1">
              {[512, 1024, 2048, 4096].map((nPreset) => (
                <Button
                  key={nPreset}
                  size="sm"
                  type="button"
                  variant={currentN === nPreset ? "primary" : "ghost"}
                  onClick={() =>
                    onUntilSecondsChange(nPreset * effectiveSamplePeriodS)
                  }
                >
                  {`N=${nPreset}`}
                </Button>
              ))}
            </div>
          ) : null}
        </div>
        <div className="grid grid-cols-2 gap-2">
          <label className="grid gap-1 text-fm-2xs text-fm-muted">
            <span>Target samples N</span>
            <NumericDraftInput
              aria-label="Target sample count N"
              className="font-fm-mono text-fm-xs tabular-nums"
              disabled={!effectiveSamplePeriodS}
              integer
              min={4}
              value={currentN}
              onCommit={(n) => {
                if (
                  effectiveSamplePeriodS &&
                  n !== null &&
                  Number.isFinite(n) &&
                  n >= 4
                ) {
                  onUntilSecondsChange(n * effectiveSamplePeriodS);
                }
              }}
            />
          </label>
          <label className="grid gap-1 text-fm-2xs text-fm-muted">
            <span>Target Δf (GHz)</span>
            <NumericDraftInput
              aria-label="Target frequency resolution delta f in GHz"
              className="font-fm-mono text-fm-xs tabular-nums"
              formatValue={(v) => Number(v.toFixed(4)).toString()}
              min={1e-6}
              value={
                currentDfGHz != null && Number.isFinite(currentDfGHz)
                  ? currentDfGHz
                  : null
              }
              onCommit={(dfGHz) => {
                if (dfGHz !== null && Number.isFinite(dfGHz) && dfGHz > 0) {
                  onUntilSecondsChange(1 / (dfGHz * 1e9));
                }
              }}
            />
          </label>
        </div>
      </div>
      <SamplingDiagnostics
        durationS={untilSeconds}
        sampling={resolvedWorkflow.effectiveSampling}
      />
    </div>
  );
}

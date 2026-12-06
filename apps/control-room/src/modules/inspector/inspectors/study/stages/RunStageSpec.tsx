"use client";

import {
  Activity,
  Database,
  FileOutput,
  Play,
  Timer,
  Workflow,
  Zap,
} from "lucide-react";
import { useContext, useMemo, useState } from "react";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import type { StageInitialStateChoice } from "@/kernel/runtime/studyStageInitialState";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";

import type { InspectorPanelProps } from "../../../inspectorTypes";
import {
  inspectorValuesEqual,
  type InspectorFact,
  type InspectorNotice,
  type InspectorSpec,
} from "../../../template";
import {
  regionalFieldDriveSamplingContext,
} from "../../../panels/RegionalFieldDrivePanelModel";
import type { StudyStageModel } from "../../../panels/StudyInspectorPanelModel";
import {
  createDefaultStudyStageDraft,
  readStageTextureAssignments,
  validateStudyStageDraft,
  type StudyStageDraft,
} from "../../../panels/StudyStageAuthoringModel";
import {
  computeSamplingPlanMetrics,
  formatBytesBinary,
  formatFrequencyCompact,
  formatTimeCompact,
  PipelineStrip,
  SamplingPlanCard,
  TIME_UNITS_SI,
  type PipelineStripStep,
} from "../../../panels/study/ConnectedInspectorSpec";
import { useKernelStudyAuthoring } from "../../../panels/study/useConnectedStudyAuthoring";
import { SamplingDiagnostics } from "../../../panels/stages/SamplingDiagnostics";
import { formatEngineering } from "../../../panels/stages/samplingPresentation";
import {
  openStageResultInAnalyze,
  serializeStageEnabled,
  StageAutosaveRadixEditor,
  StageInitialStateRadixControl,
  StageLiveTelemetryPanel,
  StageSpecHost,
  StageTextureOverridesRow,
  StudyStageTelemetryBridge,
} from "../../../panels/stages/StageSharedControls";
import {
  resolveStudyWorkflowStateBefore,
  validateStudyWorkflow,
  type EffectiveStudyWorkflowState,
} from "../../../panels/stages/studyWorkflowState";
import {
  type StageValidationContext,
  stageBreadcrumbs,
  resolveStageMeta,
  DEFAULT_RUN_AUTOSAVE,
  type RunStageDraft,
  type RunWorkflowDisplayInfo,
} from "./stageShared";
export function RunStageInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useContext(KernelContext);
  if (kernel) {
    return <ConnectedRunStageInspectorPanel selection={selection} />;
  }
  return <RunStageInspectorPanelView selection={selection} />;
}

function ConnectedRunStageInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useContext(KernelContext);
  const {
    commitSelectedStageDraft,
    commitStageDraftList,
    executeSelectedStage,
    globalDraft,
    isCanonicalPipeline,
    lastAuthoringError,
    pipelineStripSteps,
    runtimeStatus,
    sceneData,
    sceneRevision,
    selectedStageDraft,
    selectedStageIndex,
    stageDrafts,
  } = useKernelStudyAuthoring(selection);

  const hydratedBaseline = useMemo<RunStageDraft>(() => {
    const d: Partial<StudyStageDraft> =
      selectedStageDraft?.kind === "run" ? selectedStageDraft : {};
    const stageId =
      d.stageId ||
      (selection.ref?.type === "study-stage" && selection.ref.stageId
        ? selection.ref.stageId
        : `run_${selectedStageIndex + 1}`);
    return {
      stageId,
      stageEnabled: d.stageEnabled ?? true,
      untilSeconds: Number(d.untilSeconds) || 1e-9,
      legacyRunFixedTimestep: d.legacyRunFixedTimestep ?? "",
      stageAutosave: d.stageAutosave ?? DEFAULT_RUN_AUTOSAVE,
      stageMagnetizationAssignments: d.stageMagnetizationAssignments,
    };
  }, [selectedStageDraft, selectedStageIndex, selection.ref]);

  const workflowInfo = useMemo<RunWorkflowDisplayInfo>(() => {
    const wf: EffectiveStudyWorkflowState = resolveStudyWorkflowStateBefore(
      stageDrafts,
      selectedStageIndex,
    );
    const stageId = hydratedBaseline.stageId;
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
  }, [hydratedBaseline.stageId, sceneData, selectedStageIndex, stageDrafts]);

  const validationContext = useMemo<StageValidationContext>(
    () => ({
      activeLane: runtimeStatus?.capabilities.active_lane,
      algorithmsAvailable: runtimeStatus?.capabilities.algorithms_available,
      backend: globalDraft.requestedBackend,
      demagEnabled: globalDraft.demagEnabled,
      device: globalDraft.requestedDevice,
      mode: globalDraft.requestedMode,
      precision: globalDraft.requestedPrecision,
    }),
    [
      globalDraft.demagEnabled,
      globalDraft.requestedBackend,
      globalDraft.requestedDevice,
      globalDraft.requestedMode,
      globalDraft.requestedPrecision,
      runtimeStatus?.capabilities.active_lane,
      runtimeStatus?.capabilities.algorithms_available,
    ],
  );

  const handleEditTableClock = () => {
    const tableStep = workflowInfo.tableSourceStageId
      ? pipelineStripSteps.find((s) => s.id === workflowInfo.tableSourceStageId)
      : undefined;
    if (tableStep?.selection && kernel) {
      kernel.selection.set(tableStep.selection, "inspector");
      return;
    }
    if (!isCanonicalPipeline) {
      const insertAt = Math.max(0, Math.min(selectedStageIndex, stageDrafts.length));
      const newTable = createDefaultStudyStageDraft("table_autosave", insertAt);
      const next = [...stageDrafts];
      next.splice(insertAt, 0, newTable);
      void commitStageDraftList(next).then((ok) => {
        if (ok && kernel) {
          kernel.selection.set(
            {
              kind: "study.stage.table_autosave",
              label: `table autosave ${insertAt + 1}`,
              nodeId: `model:study:stages:stage:${newTable.stageId}`,
              objectId: null,
              ref: {
                kind: "study.stage.action",
                nodeId: `model:study:stages:stage:${newTable.stageId}`,
                stageId: newTable.stageId,
                stageIndex: insertAt,
                type: "study-stage",
              },
            },
            "inspector",
          );
        }
      });
      return;
    }
    kernel?.selection.set(
      {
        kind: "study.stages",
        label: "Stages",
        nodeId: "model:study:stages",
        objectId: null,
        ref: { kind: "study.stages", nodeId: "model:study:stages", type: "study" },
      },
      "inspector",
    );
  };

  const handleAddFieldAutosave = () => {
    if (!isCanonicalPipeline) {
      const insertAt = Math.max(0, Math.min(selectedStageIndex, stageDrafts.length));
      const newAutosave = createDefaultStudyStageDraft("autosave", insertAt);
      const next = [...stageDrafts];
      next.splice(insertAt, 0, newAutosave);
      void commitStageDraftList(next).then((ok) => {
        if (ok && kernel) {
          kernel.selection.set(
            {
              kind: "study.stage.autosave",
              label: `autosave ${insertAt + 1}`,
              nodeId: `model:study:stages:stage:${newAutosave.stageId}`,
              objectId: null,
              ref: {
                kind: "study.stage.action",
                nodeId: `model:study:stages:stage:${newAutosave.stageId}`,
                stageId: newAutosave.stageId,
                stageIndex: insertAt,
                type: "study-stage",
              },
            },
            "inspector",
          );
        }
      });
      return;
    }
    kernel?.selection.set(
      {
        kind: "study.stages",
        label: "Stages",
        nodeId: "model:study:stages",
        objectId: null,
        ref: { kind: "study.stages", nodeId: "model:study:stages", type: "study" },
      },
      "inspector",
    );
  };

  return (
    <StudyStageTelemetryBridge selection={selection}>
      {(selectedStageModel) => (
        <RunStageInspectorPanelView
          hydratedBaseline={hydratedBaseline}
          lastAuthoringError={lastAuthoringError}
          onAddFieldAutosave={handleAddFieldAutosave}
          onEditTableClock={handleEditTableClock}
          pipelineNodeId={selectedStageDraft?.pipelineNodeId}
          pipelineStripSteps={pipelineStripSteps}
          sceneData={sceneData}
          sceneRevision={sceneRevision}
          selection={selection}
          stageModel={selectedStageModel}
          validationContext={validationContext}
          workflowInfo={workflowInfo}
          onCommitStage={(draft) =>
            commitSelectedStageDraft(
              (base) => ({
                ...base,
                kind: "run",
                stageId: draft.stageId,
                stageEnabled: serializeStageEnabled(draft.stageEnabled, base),
                untilSeconds: String(draft.untilSeconds),
                legacyRunFixedTimestep: draft.legacyRunFixedTimestep,
                stageAutosave: draft.stageAutosave,
                stageMagnetizationAssignments: draft.stageMagnetizationAssignments,
              }),
              "run",
            )
          }
          onRunStage={(stageId, initialChoice) =>
            executeSelectedStage(stageId, initialChoice, "run")
          }
        />
      )}
    </StudyStageTelemetryBridge>
  );
}

function resolveSceneActiveNodeCount(scene: SceneResource | null): number | undefined {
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
        if (Number.isFinite(a) && Number.isFinite(b) && Number.isFinite(c) && a > 0 && b > 0 && c > 0) {
          return Math.round(a * b * c);
        }
      }
    }
    const nx = Number(rec.nx);
    const ny = Number(rec.ny);
    const nz = Number(rec.nz ?? 1);
    if (Number.isFinite(nx) && Number.isFinite(ny) && Number.isFinite(nz) && nx > 0 && ny > 0 && nz > 0) {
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

function RunStageInspectorPanelView({
  hydratedBaseline,
  lastAuthoringError = null,
  onAddFieldAutosave,
  onCommitStage,
  onEditTableClock,
  onRunStage,
  pipelineNodeId,
  pipelineStripSteps,
  sceneData = null,
  sceneRevision = null,
  selection,
  stageModel = null,
  validationContext,
  workflowInfo,
}: InspectorPanelProps & {
  hydratedBaseline?: RunStageDraft;
  lastAuthoringError?: string | null;
  onAddFieldAutosave?: () => void;
  onCommitStage?: (draft: RunStageDraft) => Promise<boolean>;
  onEditTableClock?: () => void;
  onRunStage?: (stageId: string, initialChoice?: StageInitialStateChoice) => Promise<void>;
  pipelineNodeId?: string;
  pipelineStripSteps?: readonly PipelineStripStep[];
  sceneData?: SceneResource | null;
  sceneRevision?: number | null;
  stageModel?: StudyStageModel | null;
  validationContext?: StageValidationContext;
  workflowInfo?: RunWorkflowDisplayInfo;
}) {
  const kernel = useContext(KernelContext);
  const [initialChoice, setInitialChoice] = useState<StageInitialStateChoice>({
    kind: "default_for_target",
  });
  const { index, stageId: fallbackId } = resolveStageMeta(selection, "run");
  const stageId = hydratedBaseline?.stageId ?? fallbackId;
  const titleLabel = `Run ${index + 1}`;

  const fallbackBaseline = useMemo<RunStageDraft>(
    () => ({
      stageId,
      stageEnabled: true,
      untilSeconds: 10e-9,
      legacyRunFixedTimestep: "",
      stageAutosave: DEFAULT_RUN_AUTOSAVE,
      stageMagnetizationAssignments: undefined,
    }),
    [stageId],
  );
  const baseline = hydratedBaseline ?? fallbackBaseline;

  const fallbackWorkflowInfo = useMemo<RunWorkflowDisplayInfo>(
    () => ({
      activeDriveSummary: "No active preceding drive",
      activeFftSummary: "OFF",
      activeOutputsSummary: "None — scalar table only unless Stage Autosave is enabled",
      coupledClockLabel: "Table clock (tbl_clock)",
      coupledPeriodS: 500e-15,
      effectiveSampling: {
        autoSampling: null,
        quantities: ["t", "step", "mx", "my", "mz"],
        samplePeriodS: 500e-15,
        samplingMode: "explicit",
        sourceDriveIds: [],
        sourceStageId: "tbl_clock",
      },
      fieldEveryS: null,
      sincCutoffHz: null,
      solverDtLabel: "Configured globally in Study › Execution",
      tableColumnCount: 5,
      tablePeriodS: 500e-15,
      tableQuantitiesSummary: "t, step, mx, my, mz",
      tableSourceStageId: "tbl_clock",
      workflowIssues: [],
    }),
    [],
  );
  const resolvedWorkflow = workflowInfo ?? fallbackWorkflowInfo;
  const activeNodeCount = useMemo(() => resolveSceneActiveNodeCount(sceneData), [sceneData]);
  const effectiveSamplePeriodS =
    resolvedWorkflow.coupledPeriodS && resolvedWorkflow.coupledPeriodS > 0
      ? resolvedWorkflow.coupledPeriodS
      : null;

  const resolvedSteps = useMemo<readonly PipelineStripStep[]>(
    () =>
      pipelineStripSteps && pipelineStripSteps.length > 0
        ? pipelineStripSteps
        : [
            { id: "relax_1", index: 0, kind: "study.stage.relax", label: "Relax", status: "completed" },
            { id: stageId, index, kind: "study.stage.run", label: "Run", status: "ready" },
          ],
    [index, pipelineStripSteps, stageId],
  );

  const spec = useMemo<InspectorSpec<RunStageDraft>>(
    () => ({
      id: "study.stage.run",
      header: {
        breadcrumbs: stageBreadcrumbs(titleLabel),
        canFitView: true,
        primaryHeaderAction: {
          label: "Run up to here",
          icon: Play,
          onRun: async (ctx) => {
            if (!inspectorValuesEqual(ctx.draft, ctx.baseline) && onCommitStage) {
              const saved = await onCommitStage(ctx.draft);
              if (saved === false) return;
            }
            if (onRunStage) {
              await onRunStage(ctx.draft.stageId, initialChoice);
            } else {
              ctx.notify("Time evolution run queued", ctx.draft.stageId);
            }
          },
        },
      },
      identity: {
        domain: "study",
        icon: Play,
        title: () => titleLabel,
        kindLabel: "Time evolution stage",
        entityId: stageId,
        statePill: (d) =>
          !pipelineNodeId && d.legacyRunFixedTimestep.trim()
            ? { tone: "err", label: "Legacy fix_dt" }
            : d.stageEnabled
              ? { tone: "ok", label: "Ready" }
              : { tone: "neutral", label: "Skipped" },
      },
      facts: (d): readonly InspectorFact[] => {
        const metrics = computeSamplingPlanMetrics({
          durationS: d.untilSeconds,
          tablePeriodS: resolvedWorkflow.tablePeriodS,
          tableColumnCount: resolvedWorkflow.tableColumnCount,
          fieldEveryS: resolvedWorkflow.fieldEveryS,
          nyquistPeriodS: effectiveSamplePeriodS,
          activeNodeCount,
        });
        return [
          { id: "dur", label: "Duration", value: formatTimeCompact(d.untilSeconds) },
          { id: "solver", label: "Solver", value: "Study global" },
          {
            id: "nyq",
            label: "Nyquist f_Nyq",
            value: metrics.nyquistHz ? formatFrequencyCompact(metrics.nyquistHz) : null,
          },
          {
            id: "zarr",
            label: "Est. Zarr",
            value: formatBytesBinary(metrics.totalZarrBytes),
          },
        ];
      },
      modeTabs: [
        { id: "setup", label: "Setup" },
        { id: "telemetry", label: "Telemetry", commitModeOverride: "readOnly" },
      ],
      notices: (d): readonly InspectorNotice<RunStageDraft>[] => {
        const list: InspectorNotice<RunStageDraft>[] = [];
        if (lastAuthoringError) {
          list.push({
            id: "authoring-error",
            tone: "err",
            text: lastAuthoringError,
          });
        }
        if (!pipelineNodeId && d.legacyRunFixedTimestep.trim()) {
          list.push({
            id: "legacy-fix-dt",
            tone: "err",
            text: `Legacy Run-local fixed_timestep (${d.legacyRunFixedTimestep} s) must be moved to the global Study Execution solver settings before saving.`,
            quickFix: {
              label: "Clear legacy fix_dt",
              onApply: (ctx) => ctx.setField("legacyRunFixedTimestep", ""),
            },
          });
        }
        const metrics = computeSamplingPlanMetrics({
          durationS: d.untilSeconds,
          tablePeriodS: resolvedWorkflow.tablePeriodS,
          tableColumnCount: resolvedWorkflow.tableColumnCount,
          fieldEveryS: resolvedWorkflow.fieldEveryS,
          nyquistPeriodS: effectiveSamplePeriodS,
          activeNodeCount,
        });
        const hasWorkflowNyquistIssue = resolvedWorkflow.workflowIssues.some(
          (issue) => issue.message.toLowerCase().includes("nyquist"),
        );
        if (
          !hasWorkflowNyquistIssue &&
          metrics.nyquistHz !== null &&
          resolvedWorkflow.sincCutoffHz !== null &&
          resolvedWorkflow.sincCutoffHz > metrics.nyquistHz
        ) {
          list.push({
            id: "aliasing-risk",
            tone: "err",
            text: `Aliasing risk: sinc cutoff ${formatFrequencyCompact(resolvedWorkflow.sincCutoffHz)} exceeds Nyquist frequency ${formatFrequencyCompact(metrics.nyquistHz)}.`,
          });
        }
        if (metrics.totalZarrBytes > 4 * 1024 ** 3) {
          list.push({
            id: "zarr-budget",
            tone: "warn",
            text: `Estimated Zarr output (${formatBytesBinary(metrics.totalZarrBytes)}) exceeds 4 GiB.`,
          });
        }
        for (let i = 0; i < resolvedWorkflow.workflowIssues.length; i += 1) {
          const issue = resolvedWorkflow.workflowIssues[i]!;
          if (!list.some((existing) => existing.text === issue.message)) {
            list.push({
              id: `workflow-issue-${i}`,
              tone: issue.severity === "error" ? "err" : "warn",
              text: issue.message,
            });
          }
        }
        const stageDraft: StudyStageDraft = {
          ...createDefaultStudyStageDraft("run", index),
          stageId: d.stageId,
          stageEnabled: d.stageEnabled,
          untilSeconds: String(d.untilSeconds),
          legacyRunFixedTimestep: d.legacyRunFixedTimestep,
          stageAutosave: d.stageAutosave,
          stageMagnetizationAssignments: d.stageMagnetizationAssignments,
          ...(pipelineNodeId ? { pipelineNodeId } : {}),
        };
        const issues = validateStudyStageDraft(stageDraft, validationContext);
        for (let i = 0; i < issues.length; i += 1) {
          const issue = issues[i]!;
          if (
            issue.message.includes("fixed_timestep") &&
            list.some((existing) => existing.id === "legacy-fix-dt")
          ) {
            continue;
          }
          if (!list.some((existing) => existing.text === issue.message)) {
            list.push({
              id: `run-validation-${i}`,
              tone: issue.severity === "error" ? "err" : "warn",
              text: issue.message,
            });
          }
        }
        return list;
      },
      sections: [
        {
          id: "pipeline",
          title: "Pipeline",
          icon: Workflow,
          modeTabId: "setup",
          defaultOpen: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <PipelineStrip
                  currentIndex={index}
                  steps={resolvedSteps}
                  onSelectStep={(step) => {
                    if (step.selection) ctx.selectNode(step.selection);
                  }}
                />
              ),
            },
            {
              key: "stageId",
              label: "Stage ID",
              type: "text",
              mono: true,
              disabledReason: () =>
                pipelineNodeId
                  ? "Canonical pipeline stage IDs are managed by the pipeline graph."
                  : null,
              validate: (val) => (!val.trim() ? "Stage ID is required." : null),
            },
            {
              key: "stageEnabled",
              label: "Include in study",
              type: "switch",
            },
          ],
        },
        {
          id: "time-integrator",
          title: "Time & Integrator",
          icon: Timer,
          modeTabId: "setup",
          defaultOpen: true,
          rows: [
            {
              key: "untilSeconds",
              label: "Duration",
              symbol: (
                <>
                  t<sub>end</sub>
                </>
              ),
              type: "quantity",
              units: TIME_UNITS_SI,
              defaultDisplayUnit: "ns",
              min: 0,
              minExclusive: true,
              scrub: "log",
            },
            {
              label: "Solver & timestep",
              type: "readonly",
              format: () => resolvedWorkflow.solverDtLabel,
            },
            {
              type: "custom",
              label: "Legacy fixed_timestep",
              wide: true,
              showWhen: (d) =>
                !pipelineNodeId && Boolean(d.legacyRunFixedTimestep.trim()),
              render: (ctx) => (
                <div className="flex items-center justify-between gap-2 rounded border border-fm-border-subtle p-2 text-xs">
                  <span className="font-mono">
                    {`fixed_timestep = ${ctx.draft.legacyRunFixedTimestep} s`}
                  </span>
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => ctx.setField("legacyRunFixedTimestep", "")}
                  >
                    Clear legacy fix_dt
                  </Button>
                </div>
              ),
            },
          ],
          footer: (ctx) => (
            <Button
              size="sm"
              type="button"
              variant="secondary"
              onClick={() =>
                ctx.selectNode({
                  kind: "study.execution",
                  label: "Execution",
                  nodeId: "model:study:execution",
                  objectId: null,
                  ref: {
                    kind: "study.execution",
                    nodeId: "model:study:execution",
                    type: "study",
                  },
                })
              }
            >
              Configure in Study Execution
            </Button>
          ),
        },
        {
          id: "sampling-plan",
          title: "Field & Table Sampling Plan",
          icon: FileOutput,
          modeTabId: "setup",
          defaultOpen: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: (ctx) => {
                const currentN =
                  effectiveSamplePeriodS && effectiveSamplePeriodS > 0 && ctx.draft.untilSeconds > 0
                    ? Math.max(1, Math.round(ctx.draft.untilSeconds / effectiveSamplePeriodS))
                    : null;
                const currentDfGHz =
                  ctx.draft.untilSeconds > 0 ? 1 / (ctx.draft.untilSeconds * 1e9) : null;
                return (
                  <div className="grid gap-2">
                    <SamplingPlanCard
                      activeNodeCount={activeNodeCount}
                      durationS={ctx.draft.untilSeconds}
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
                                  ctx.setField("untilSeconds", nPreset * effectiveSamplePeriodS)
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
                                ctx.setField("untilSeconds", n * effectiveSamplePeriodS);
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
                                ctx.setField("untilSeconds", 1 / (dfGHz * 1e9));
                              }
                            }}
                          />
                        </label>
                      </div>
                    </div>
                    <SamplingDiagnostics
                      durationS={ctx.draft.untilSeconds}
                      sampling={resolvedWorkflow.effectiveSampling}
                    />
                  </div>
                );
              },
            },
          ],
        },
        {
          id: "stage-autosave",
          title: "Stage Autosave",
          icon: Database,
          modeTabId: "setup",
          defaultOpen: false,
          rows: [
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <StageAutosaveRadixEditor
                  draft={ctx.draft.stageAutosave}
                  owner="run"
                  onChange={(stageAutosave) =>
                    ctx.setField("stageAutosave", stageAutosave)
                  }
                />
              ),
            },
          ],
        },
        {
          id: "active-drives",
          title: "Active Drives, FFT & Initial State",
          icon: Zap,
          modeTabId: "setup",
          defaultOpen: false,
          rows: [
            {
              label: "Active field drives",
              type: "readonly",
              format: () => resolvedWorkflow.activeDriveSummary,
            },
            {
              label: "Table quantities",
              type: "readonly",
              mono: true,
              format: () => resolvedWorkflow.tableQuantitiesSummary,
            },
            {
              label: "Autosave outputs",
              type: "readonly",
              format: () => resolvedWorkflow.activeOutputsSummary,
            },
            {
              label: "FFT response state",
              type: "readonly",
              format: () => resolvedWorkflow.activeFftSummary,
            },
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <StageInitialStateRadixControl
                  choice={initialChoice}
                  hasAuthoredReset={Boolean(
                    readStageTextureAssignments(
                      ctx.draft.stageMagnetizationAssignments,
                    )?.length,
                  )}
                  onPreviewResult={
                    kernel
                      ? (result) => {
                          void openStageResultInAnalyze(kernel, result);
                        }
                      : undefined
                  }
                  sceneRevision={sceneRevision}
                  stageId={ctx.draft.stageId}
                  onChange={setInitialChoice}
                />
              ),
            },
            ...(sceneData
              ? [
                  {
                    type: "custom" as const,
                    wide: true,
                    render: (ctx: {
                      draft: RunStageDraft;
                      setField: <K extends keyof RunStageDraft>(
                        k: K,
                        v: RunStageDraft[K],
                      ) => void;
                    }) => (
                      <StageTextureOverridesRow
                        scene={sceneData}
                        value={ctx.draft.stageMagnetizationAssignments}
                        onChange={(next) =>
                          ctx.setField("stageMagnetizationAssignments", next)
                        }
                      />
                    ),
                  },
                ]
              : []),
          ],
        },
        {
          id: "live-telemetry",
          title: "Live Progress & Trajectories",
          icon: Activity,
          modeTabId: "telemetry",
          defaultOpen: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: () => (
                <StageLiveTelemetryPanel
                  emptyDescription="Start the study or run up to this stage to stream ⟨m_x⟩, ⟨m_y⟩, ⟨m_z⟩ trajectories."
                  stageModel={stageModel}
                />
              ),
            },
          ],
        },
      ],
      commitBar: {
        mode: "staged",
        onApply: async (draft) => {
          if (onCommitStage) {
            return onCommitStage(draft);
          }
          return true;
        },
      },
    }),
    [
      activeNodeCount,
      effectiveSamplePeriodS,
      index,
      initialChoice,
      kernel,
      lastAuthoringError,
      onAddFieldAutosave,
      onCommitStage,
      onEditTableClock,
      onRunStage,
      pipelineNodeId,
      resolvedSteps,
      resolvedWorkflow,
      sceneData,
      sceneRevision,
      stageId,
      stageModel,
      titleLabel,
      validationContext,
    ],
  );

  return <StageSpecHost baseline={baseline} selection={selection} spec={spec} />;
}

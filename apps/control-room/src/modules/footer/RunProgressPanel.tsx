"use client";

import {
  AlertTriangle,
  ArrowUpRight,
  ArrowUpToLine,
  Ban,
  Check,
  ChevronRight,
  Circle,
  Copy,
  Layers,
  ListChecks,
  Pause,
  RotateCcw,
  SkipForward,
  X,
} from "lucide-react";
import {
  type ReactNode,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import type { StageExecutionResource } from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { useMeshBuildCurrent } from "@/kernel/resources/geometryLifecycleResources";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";
import {
  useCommandQueueResource,
  useCurrentRunResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useSimulationPreparation } from "@/kernel/resources/useSimulationPreparation";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";
import { Progress } from "@/shared/ui/Progress";

import { MeshJobsPanel } from "./MeshJobsPanel";
import { useProblemsProjection } from "./useProblemsProjection";
import {
  buildRunProgressModel,
  estimateRemainingMs,
  filterRunActivityRows,
  formatClockTime,
  formatRunDuration,
  isActivityScrolledToTop,
  runStepElapsedMs,
  serializeRunActivityRows,
  serializeRunProgressSummary,
  type RunActivityRow,
  type RunActivityToneFilter,
  type RunProgressModel,
  type RunStepRow,
  type RunStepState,
} from "./runProgressModel";

const LIVE_PHASES = new Set<RunProgressModel["phase"]>(["preparing", "running"]);

type OperationsViewMode = "mesh" | "run";
type MeshIndicatorState = "active" | "failed" | "idle";

export function RunProgressPanel({
  sessionSolverState,
  stageExecution,
}: {
  sessionSolverState: string | null;
  stageExecution: Pick<ResourceResult<StageExecutionResource | null>, "data" | "error" | "status">;
}) {
  const kernel = useContext(KernelContext);
  const commandQueue = useCommandQueueResource();
  const currentRun = useCurrentRunResource();
  const meshBuild = useMeshBuildCurrent();
  const preparation = useSimulationPreparation();
  const problemsProjection = useProblemsProjection({ includeResourceGaps: false });

  const model = buildRunProgressModel({
    commandQueue: commandQueue.data,
    currentRun: currentRun.data,
    meshBuild: meshBuild.data,
    preparation: preparation.data,
    resources: [
      { error: commandQueue.error, label: "Commands", status: commandQueue.status },
      { error: currentRun.error, label: "Current run", status: currentRun.status },
      { error: meshBuild.error, label: "Mesh build", status: meshBuild.status },
      { error: preparation.error, label: "Preparation", status: preparation.status },
      { error: stageExecution.error, label: "Stage execution", status: stageExecution.status },
    ],
    sessionSolverState,
    stageExecution: stageExecution.data,
  });

  const meshIndicatorState: MeshIndicatorState = meshBuild.data?.last_build_error
    ? "failed"
    : meshBuild.data?.active_build
      ? "active"
      : "idle";

  const handleOpenProblems = kernel
    ? () => {
        kernel.bus.emit("footer:tab-requested", {
          reason: model.failure ? "operations-failure" : "operations-attention",
          tab: "problems",
        });
      }
    : undefined;

  return (
    <RunProgressView
      meshIndicatorState={meshIndicatorState}
      model={model}
      onOpenProblems={handleOpenProblems}
      problemCount={problemsProjection.rows.length}
    />
  );
}

function subscribeSecondClock(onTick: () => void): () => void {
  const timer = window.setInterval(onTick, 1000);
  return () => window.clearInterval(timer);
}

function subscribeNothing(): () => void {
  return () => {};
}

function readSecondClock(): number {
  return Math.floor(Date.now() / 1000) * 1000;
}

function readNoClock(): null {
  return null;
}

/**
 * Wall clock in whole seconds, ticking only while something is running; idle
 * panels never redraw. The server snapshot is null so hydration matches SSR.
 */
function useLiveClock(live: boolean): number | null {
  return useSyncExternalStore<number | null>(
    live ? subscribeSecondClock : subscribeNothing,
    live ? readSecondClock : readNoClock,
    readNoClock,
  );
}

function phaseBadgeTone(
  phase: RunProgressModel["phase"],
): "accent" | "danger" | "neutral" | "success" | "warning" {
  switch (phase) {
    case "preparing":
    case "running":
      return "accent";
    case "completed":
      return "success";
    case "failed":
      return "danger";
    case "paused":
    case "cancelled":
      return "warning";
    default:
      return "neutral";
  }
}

export function RunProgressView({
  initialView = "run",
  meshIndicatorState = "idle",
  model,
  onOpenProblems,
  problemCount,
  renderMeshPanel,
}: {
  initialView?: OperationsViewMode;
  meshIndicatorState?: MeshIndicatorState;
  model: RunProgressModel;
  onOpenProblems?: () => void;
  problemCount?: number;
  renderMeshPanel?: () => ReactNode;
}) {
  const live = LIVE_PHASES.has(model.phase);
  const nowMs = useLiveClock(live);
  const [activeView, setActiveView] = useState<OperationsViewMode>(initialView);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [announcement, setAnnouncement] = useState<string>("");
  const [copiedSummary, setCopiedSummary] = useState(false);
  const announceTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (announceTimerRef.current !== null) {
        window.clearTimeout(announceTimerRef.current);
      }
    };
  }, []);

  const announce = (message: string, markSummaryCopied = false) => {
    setAnnouncement(message);
    if (markSummaryCopied) setCopiedSummary(true);
    if (announceTimerRef.current !== null) {
      window.clearTimeout(announceTimerRef.current);
    }
    announceTimerRef.current = window.setTimeout(() => {
      setAnnouncement("");
      setCopiedSummary(false);
    }, 2200);
  };

  const runEnd = model.endedAtMs ?? (live ? nowMs : null);
  const runElapsed =
    model.startedAtMs === null || runEnd === null
      ? null
      : Math.max(0, runEnd - model.startedAtMs);
  const focusStep = model.steps.find((step) => step.state === "active" && step.kind !== "mesh");
  const focusRemaining = focusStep
    ? estimateRemainingMs(focusStep.percent, runStepElapsedMs(focusStep, nowMs))
    : null;

  const attentionCount = useMemo(
    () =>
      model.activity.filter((row) => row.tone === "danger" || row.tone === "warning").length,
    [model.activity],
  );
  const resolvedProblemCount = problemCount ?? attentionCount;
  const hasProblemsSignal =
    Boolean(model.failure) || resolvedProblemCount > 0 || meshIndicatorState === "failed";

  const hasSteps = model.steps.length > 0;
  const hasActivity = model.activity.length > 0;
  const empty = !hasSteps && !hasActivity;
  const layoutMode = hasSteps && hasActivity
    ? "split"
    : hasSteps
      ? "steps-only"
      : "activity-only";

  const handleCopySummary = async () => {
    try {
      await copyTextToClipboard(serializeRunProgressSummary(model, nowMs));
      announce("Run summary copied to clipboard.", true);
    } catch {
      announce("Could not copy run summary.");
    }
  };

  return (
    <div
      className="fm-footer-pane fm-run-progress"
      data-footer-panel="operations"
      data-phase={model.phase}
      data-view={activeView}
    >
      <div
        role="toolbar"
        aria-label="Operations summary and controls"
        className="fm-footer-toolbar fm-run-progress__summary"
      >
        {activeView === "run" ? (
          <>
            <span
              className="fm-footer-badge fm-run-progress__headline"
              data-phase={model.phase}
              data-tone={phaseBadgeTone(model.phase)}
              role="status"
            >
              <StepGlyph state={phaseGlyph(model.phase)} />
              <span>{model.headline}</span>
            </span>

            {model.focus ? (
              <span
                className="fm-run-progress__focus"
                tabIndex={0}
                title={model.focus}
              >
                {model.focus}
              </span>
            ) : null}

            {model.overallPercent !== null ? (
              <span className="fm-run-progress__overall">
                <Progress
                  value={model.overallPercent}
                  aria-label="Overall run progress"
                  className="fm-run-progress__overall-bar"
                  data-run-phase={model.phase}
                />
                <span className="fm-run-progress__overall-value">{model.overallPercent}%</span>
              </span>
            ) : null}

            {runElapsed !== null || focusRemaining !== null ? (
              <dl className="fm-run-progress__clock">
                {runElapsed !== null ? (
                  <div>
                    <dt>Elapsed</dt>
                    <dd>{formatRunDuration(runElapsed)}</dd>
                  </div>
                ) : null}
                {focusRemaining !== null ? (
                  <div title="Linear estimate for the active step from its published progress">
                    <dt>Left</dt>
                    <dd>~{formatRunDuration(focusRemaining)}</dd>
                  </div>
                ) : null}
              </dl>
            ) : null}
          </>
        ) : null}

        <div className="fm-run-progress__toolbar-actions">
          <div
            role="group"
            aria-label="Operations view"
            className="fm-footer-toolbar__group"
          >
            <button
              type="button"
              className="fm-footer-chip fm-run-progress__view-chip"
              aria-pressed={activeView === "run"}
              onClick={() => setActiveView("run")}
            >
              <ListChecks size={12} aria-hidden="true" />
              <span>Run</span>
            </button>
            <button
              type="button"
              className="fm-footer-chip fm-run-progress__view-chip fm-run-progress__mesh-toggle"
              aria-pressed={activeView === "mesh"}
              data-mesh-indicator={meshIndicatorState}
              onClick={() => setActiveView("mesh")}
            >
              <Layers size={12} aria-hidden="true" />
              <span>Mesh builds</span>
              {meshIndicatorState !== "idle" ? (
                <span
                  className="fm-run-progress__view-dot"
                  data-tone={meshIndicatorState === "failed" ? "danger" : "accent"}
                  aria-hidden="true"
                />
              ) : null}
            </button>
          </div>

          <span
            className="fm-footer-toolbar__sep"
            role="separator"
            aria-orientation="vertical"
          />

          {hasProblemsSignal && onOpenProblems ? (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="fm-run-progress__problems-jump"
              onClick={onOpenProblems}
            >
              <AlertTriangle size={12} aria-hidden="true" />
              <span>Problems</span>
              {resolvedProblemCount > 0 ? (
                <span className="fm-run-progress__problems-count">{resolvedProblemCount}</span>
              ) : null}
              <ArrowUpRight size={11} aria-hidden="true" />
            </Button>
          ) : null}

          <Button
            aria-label="Copy summary"
            type="button"
            size="sm"
            variant="ghost"
            className="fm-run-progress__copy-summary"
            disabled={empty}
            onClick={() => void handleCopySummary()}
          >
            {copiedSummary ? (
              <Check size={12} aria-hidden="true" />
            ) : (
              <Copy size={12} aria-hidden="true" />
            )}
            <span>Copy summary</span>
          </Button>
        </div>
      </div>

      {activeView === "run" && hasSteps ? (
        <RunRibbon steps={model.steps} nowMs={nowMs} />
      ) : null}

      {activeView === "run" && model.failure ? (
        <div className="fm-run-progress__failure" role="alert">
          <AlertTriangle size={14} aria-hidden="true" />
          <span className="fm-run-progress__failure-text">{model.failure}</span>
          {onOpenProblems ? (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="fm-run-progress__failure-action"
              onClick={onOpenProblems}
            >
              <span>Inspect in Problems</span>
              <ArrowUpRight size={12} aria-hidden="true" />
            </Button>
          ) : null}
        </div>
      ) : null}

      {activeView === "run" && model.gaps.length > 0 ? (
        <div className="fm-run-progress__gaps" role="status">
          <AlertTriangle size={12} aria-hidden="true" />
          {model.gaps.map((gap) => (
            <span key={gap}>{gap}</span>
          ))}
        </div>
      ) : null}

      <div className="fm-run-progress__body" data-layout={activeView === "mesh" ? "mesh" : empty ? "empty" : layoutMode}>
        {activeView === "mesh" ? (
          <div className="fm-run-progress__mesh-pane" id="fm-run-progress-mesh-details">
            {renderMeshPanel ? renderMeshPanel() : <MeshJobsPanel onOpenProblems={onOpenProblems} />}
          </div>
        ) : empty ? (
          <div className="fm-footer-empty-strip fm-run-progress__empty-card" role="status">
            <div className="fm-run-progress__empty-copy">
              <ListChecks size={15} aria-hidden="true" className="fm-run-progress__empty-icon" />
              <p className="fm-run-progress__empty">
                No run in this session yet. Press Compute or run a script; preparation, study
                stages, progress, timings, and errors will be tracked here.
              </p>
            </div>
            <Button
              type="button"
              size="sm"
              variant="secondary"
              onClick={() => setActiveView("mesh")}
            >
              <Layers size={12} aria-hidden="true" />
              <span>Mesh builds</span>
            </Button>
          </div>
        ) : (
          <div className="fm-run-progress__workspace" data-layout={layoutMode}>
            {hasSteps ? (
              <section
                className="fm-footer-card fm-run-progress__steps-card"
                data-category="operations"
                aria-label="Run steps"
              >
                <header className="fm-footer-card__header">
                  <span className="fm-footer-card__title">
                    <span className="fm-footer-card__dot" aria-hidden="true" />
                    <span>Run pipeline</span>
                  </span>
                  <span className="fm-footer-card__meta">
                    {model.totalStages > 0
                      ? `${model.completedStages}/${model.totalStages} stages`
                      : `${model.steps.length} steps`}
                  </span>
                </header>
                <StepTable
                  steps={model.steps}
                  nowMs={nowMs}
                  isExpanded={(step) => expanded[step.id] ?? defaultExpanded(step)}
                  onToggle={(step) =>
                    setExpanded((current) => ({
                      ...current,
                      [step.id]: !(current[step.id] ?? defaultExpanded(step)),
                    }))
                  }
                />
              </section>
            ) : (
              <div className="fm-footer-tray fm-run-progress__collapsed-tray" role="status">
                <span>Run pipeline</span>
                <span className="fm-run-progress__collapsed-meta">No stages published yet</span>
              </div>
            )}

            {hasActivity ? (
              <ActivityLog rows={model.activity} onAnnounce={announce} />
            ) : (
              <div className="fm-footer-tray fm-run-progress__collapsed-tray" role="status">
                <span>Activity</span>
                <span className="fm-run-progress__collapsed-meta">
                  0 entries · commands and preparation logs appear here
                </span>
              </div>
            )}
          </div>
        )}
      </div>

      <span className="fm-footer-live-region" role="status" aria-live="polite">
        {announcement}
      </span>
    </div>
  );
}

function defaultExpanded(step: RunStepRow): boolean {
  return step.children.length > 0 && (step.state === "active" || step.state === "failed");
}

function phaseGlyph(phase: RunProgressModel["phase"]): RunStepState {
  switch (phase) {
    case "preparing":
    case "running":
      return "active";
    case "idle":
      return "pending";
    default:
      return phase;
  }
}

const STATE_LABELS: Record<RunStepState, string> = {
  active: "Running",
  cancelled: "Stopped",
  completed: "Done",
  failed: "Failed",
  paused: "Paused",
  pending: "Waiting",
  skipped: "Skipped",
};

function StepGlyph({ state }: { state: RunStepState }) {
  const icon = (() => {
    switch (state) {
      case "completed":
        return <Check size={11} strokeWidth={3} />;
      case "failed":
        return <X size={11} strokeWidth={3} />;
      case "paused":
        return <Pause size={10} strokeWidth={3} />;
      case "cancelled":
        return <Ban size={10} strokeWidth={2.5} />;
      case "skipped":
        return <SkipForward size={10} strokeWidth={2.5} />;
      case "active":
        return null;
      default:
        return <Circle size={6} strokeWidth={0} fill="currentColor" />;
    }
  })();
  return (
    <span className="fm-run-progress__glyph" data-state={state} aria-hidden="true">
      {icon}
    </span>
  );
}

/**
 * The run at a glance: one segment per top-level step, sized by the time it
 * has taken so far (square-root scaled so a long stage does not erase short
 * ones). Waiting steps keep a minimum width so the remaining work stays visible.
 */
function RunRibbon({ steps, nowMs }: { steps: readonly RunStepRow[]; nowMs: number | null }) {
  const summary = steps
    .map((step) => `${stepName(step)} ${STATE_LABELS[step.state].toLowerCase()}`)
    .join(", ");
  return (
    <ol className="fm-run-progress__ribbon" aria-label={`Run steps: ${summary}`}>
      {steps.map((step) => {
        const elapsed = runStepElapsedMs(step, nowMs);
        const weight = elapsed === null ? 1 : Math.max(1, Math.sqrt(elapsed / 1000));
        const fill =
          step.state === "completed" || step.state === "skipped"
            ? 100
            : step.percent ?? (step.state === "failed" || step.state === "cancelled" ? 100 : 0);
        return (
          <li
            key={step.id}
            className="fm-run-progress__segment"
            data-state={step.state}
            style={{ flexGrow: weight }}
            title={[
              stepName(step),
              STATE_LABELS[step.state],
              step.percent !== null && step.state === "active"
                ? `${Math.round(step.percent)}%`
                : null,
              elapsed !== null ? formatRunDuration(elapsed) : null,
            ]
              .filter(Boolean)
              .join("\n")}
          >
            <span className="fm-run-progress__segment-fill" style={{ width: `${fill}%` }} />
            <span className="fm-run-progress__segment-label">{stepName(step)}</span>
          </li>
        );
      })}
    </ol>
  );
}

function stepName(step: RunStepRow): string {
  return step.ordinal !== null ? `${step.ordinal}. ${step.title}` : step.title;
}

function StepTable({
  isExpanded,
  nowMs,
  onToggle,
  steps,
}: {
  isExpanded: (step: RunStepRow) => boolean;
  nowMs: number | null;
  onToggle: (step: RunStepRow) => void;
  steps: readonly RunStepRow[];
}) {
  return (
    <div
      className="fm-footer-scroll fm-run-progress__steps-scroll"
      tabIndex={0}
      role="region"
      aria-label="Run steps table"
    >
      <table className="fm-run-progress__steps" aria-label="Run steps">
        <thead>
          <tr>
            <th scope="col">Step</th>
            <th scope="col">Progress</th>
            <th scope="col" className="fm-run-progress__result">Result</th>
            <th scope="col" className="fm-run-progress__col-time">Time</th>
            <th scope="col" className="fm-run-progress__col-start">Started</th>
          </tr>
        </thead>
        <tbody>
          {steps.flatMap((step) => {
            const open = isExpanded(step);
            return [
              <StepRow
                key={step.id}
                step={step}
                nowMs={nowMs}
                expanded={step.children.length > 0 ? open : undefined}
                onToggle={() => onToggle(step)}
              />,
              ...(open
                ? step.children.map((child) => (
                    <StepRow key={child.id} step={child} nowMs={nowMs} nested />
                  ))
                : []),
            ];
          })}
        </tbody>
      </table>
    </div>
  );
}

function StepRow({
  expanded,
  nested = false,
  nowMs,
  onToggle,
  step,
}: {
  expanded?: boolean;
  nested?: boolean;
  nowMs: number | null;
  onToggle?: () => void;
  step: RunStepRow;
}) {
  const elapsed = runStepElapsedMs(step, nowMs);
  const showBar = step.state !== "pending" && step.state !== "skipped";
  return (
    <tr
      className="fm-run-progress__row"
      data-kind={step.kind}
      data-state={step.state}
      data-step-id={step.id}
    >
      <th scope="row" className="fm-run-progress__step">
        <span className="fm-run-progress__step-line">
          {expanded !== undefined ? (
            <button
              type="button"
              className="fm-run-progress__disclosure"
              aria-expanded={expanded}
              aria-label={`${expanded ? "Hide" : "Show"} ${step.title} steps`}
              onClick={onToggle}
            >
              <ChevronRight size={12} aria-hidden="true" />
            </button>
          ) : (
            <span className="fm-run-progress__disclosure-space" aria-hidden="true" />
          )}
          <StepGlyph state={step.state} />
          {step.ordinal !== null ? (
            <span className="fm-run-progress__ordinal">{step.ordinal}</span>
          ) : null}
          <span className="fm-run-progress__step-title" title={step.title}>
            {step.title}
          </span>
          <span className="fm-visually-hidden">{STATE_LABELS[step.state]}</span>
          {step.subtitle ? (
            <span className="fm-run-progress__step-subtitle" title={step.subtitle}>
              {step.subtitle}
            </span>
          ) : null}
        </span>
        {step.message && !nested ? (
          <span className="fm-run-progress__message" data-tone={step.messageTone}>
            {step.message}
          </span>
        ) : null}
      </th>
      <td className="fm-run-progress__progress">
        {showBar ? (
          <span className="fm-run-progress__bar-line">
            <Progress
              value={step.percent ?? (step.state === "completed" ? 100 : null)}
              aria-label={`${step.title} progress`}
              className="fm-run-progress__bar"
              data-step-state={step.state}
              data-indeterminate={
                step.percent === null && step.state === "active" ? "true" : undefined
              }
            />
            <span className="fm-run-progress__percent">
              {step.percent !== null
                ? `${Math.round(step.percent)}%`
                : step.state === "active"
                  ? "…"
                  : ""}
            </span>
          </span>
        ) : (
          <span className="fm-run-progress__waiting">{STATE_LABELS[step.state]}</span>
        )}
        {step.progressLabel && step.state === "active" ? (
          <span className="fm-run-progress__progress-label">{step.progressLabel}</span>
        ) : null}
      </td>
      <td className="fm-run-progress__result">
        {step.metric ? (
          <span className="fm-run-progress__metric">
            <span className="fm-run-progress__metric-label">{step.metric.label}</span>
            <span className="fm-run-progress__metric-value">{step.metric.value}</span>
            {step.metric.target ? (
              <span className="fm-run-progress__metric-target">
                target {step.metric.target}
              </span>
            ) : null}
          </span>
        ) : null}
        {step.message && nested ? (
          <span className="fm-run-progress__message" data-tone={step.messageTone}>
            {step.message}
          </span>
        ) : null}
        {!step.metric && !(step.message && nested) && step.progressLabel && step.state !== "active" ? (
          <span className="fm-run-progress__progress-label">{step.progressLabel}</span>
        ) : null}
      </td>
      <td className="fm-run-progress__time fm-run-progress__col-time">
        {elapsed !== null ? formatRunDuration(elapsed) : ""}
      </td>
      <td className="fm-run-progress__time fm-run-progress__col-start">
        {formatClockTime(step.startedAtMs)}
      </td>
    </tr>
  );
}

function ActivityLog({
  onAnnounce,
  rows,
}: {
  onAnnounce: (message: string) => void;
  rows: readonly RunActivityRow[];
}) {
  const [toneFilter, setToneFilter] = useState<RunActivityToneFilter>("all");
  const [query, setQuery] = useState("");
  const [followLatest, setFollowLatest] = useState(true);
  const [copied, setCopied] = useState(false);
  const listRef = useRef<HTMLDivElement | null>(null);
  const copyResetRef = useRef<number | null>(null);

  const visibleRows = useMemo(
    () => filterRunActivityRows(rows, { query, tone: toneFilter }),
    [query, rows, toneFilter],
  );
  const errorCount = useMemo(
    () => rows.filter((row) => row.tone === "danger").length,
    [rows],
  );
  const warningCount = useMemo(
    () => rows.filter((row) => row.tone === "warning").length,
    [rows],
  );
  const attentionCount = errorCount + warningCount;

  useEffect(() => {
    const element = listRef.current;
    if (!element || !followLatest) return;
    element.scrollTop = 0;
  }, [followLatest, visibleRows]);

  useEffect(() => {
    return () => {
      if (copyResetRef.current !== null) {
        window.clearTimeout(copyResetRef.current);
      }
    };
  }, []);

  const handleCopyActivity = async () => {
    try {
      await copyTextToClipboard(serializeRunActivityRows(visibleRows));
      setCopied(true);
      onAnnounce(`Copied ${visibleRows.length} activity entries.`);
      if (copyResetRef.current !== null) window.clearTimeout(copyResetRef.current);
      copyResetRef.current = window.setTimeout(() => setCopied(false), 2000);
    } catch {
      onAnnounce("Could not copy activity log.");
    }
  };

  const toggleFollow = () => {
    const next = !followLatest;
    setFollowLatest(next);
    if (next && listRef.current) {
      listRef.current.scrollTop = 0;
    }
  };

  const hasFilters = toneFilter !== "all" || query.trim().length > 0;

  return (
    <section
      className="fm-footer-card fm-run-progress__activity"
      aria-label="Run activity"
    >
      <header className="fm-footer-card__header fm-run-progress__activity-header">
        <span className="fm-footer-card__title">
          <span>Activity</span>
          <span className="fm-run-progress__activity-count">
            {hasFilters ? `${visibleRows.length}/${rows.length}` : rows.length}
          </span>
          {attentionCount > 0 ? (
            <span className="fm-footer-badge" data-tone={errorCount > 0 ? "danger" : "warning"}>
              <AlertTriangle size={10} aria-hidden="true" />
              <span>{attentionCount}</span>
            </span>
          ) : null}
        </span>

        <div
          role="group"
          aria-label="Activity filters"
          className="fm-run-progress__activity-filters"
        >
          <div className="fm-run-progress__activity-chips">
            <button
              type="button"
              className="fm-footer-chip fm-run-progress__activity-chip"
              aria-pressed={toneFilter === "all"}
              onClick={() => setToneFilter("all")}
            >
              All
            </button>
            {errorCount > 0 || toneFilter === "danger" ? (
              <button
                type="button"
                className="fm-footer-chip fm-run-progress__activity-chip"
                data-tone="danger"
                aria-pressed={toneFilter === "danger"}
                onClick={() => setToneFilter("danger")}
              >
                Errors ({errorCount})
              </button>
            ) : null}
            {warningCount > 0 || toneFilter === "warning" ? (
              <button
                type="button"
                className="fm-footer-chip fm-run-progress__activity-chip"
                data-tone="warning"
                aria-pressed={toneFilter === "warning"}
                onClick={() => setToneFilter("warning")}
              >
                Warnings ({warningCount})
              </button>
            ) : null}
          </div>
          <input
            type="search"
            aria-label="Filter run activity"
            className="fm-footer-search fm-run-progress__activity-search"
            placeholder="Search activity…"
            value={query}
            onChange={(event) => setQuery(event.currentTarget.value)}
          />
        </div>

        <div className="fm-run-progress__activity-tools">
          <button
            type="button"
            className="fm-footer-chip fm-run-progress__activity-chip"
            aria-pressed={followLatest}
            title={followLatest ? "Auto-scroll pinned to latest entries" : "Auto-scroll paused — click to jump to latest"}
            onClick={toggleFollow}
          >
            {followLatest ? (
              <ArrowUpToLine size={11} aria-hidden="true" />
            ) : (
              <Pause size={11} aria-hidden="true" />
            )}
            <span>{followLatest ? "Follow" : "Paused"}</span>
          </button>

          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="fm-run-progress__activity-copy"
            disabled={visibleRows.length === 0}
            aria-label="Copy visible activity log"
            onClick={() => void handleCopyActivity()}
          >
            {copied ? (
              <Check size={12} aria-hidden="true" />
            ) : (
              <Copy size={12} aria-hidden="true" />
            )}
            <span>Copy</span>
          </Button>
        </div>
      </header>

      {visibleRows.length > 0 ? (
        <div
          ref={listRef}
          tabIndex={0}
          role="region"
          aria-label="Run activity entries"
          className="fm-footer-scroll fm-run-progress__activity-scroll"
          onScroll={(event) =>
            setFollowLatest(isActivityScrolledToTop(event.currentTarget))
          }
        >
          <ol className="fm-run-progress__activity-list">
            {visibleRows.map((row) => (
              <li
                key={row.id}
                className="fm-run-progress__event"
                data-tone={row.tone}
                data-operation-id={row.operationId ?? undefined}
              >
                <time className="fm-run-progress__event-time">
                  {formatClockTime(row.atMs)}
                </time>
                <span className="fm-run-progress__event-body">
                  <span className="fm-run-progress__event-head">
                    <span className="fm-run-progress__event-source">{row.source}</span>
                    <span
                      className={
                        row.source === "Command"
                          ? "fm-run-progress__event-text fm-run-progress__event-text--command"
                          : "fm-run-progress__event-text"
                      }
                    >
                      {row.text}
                    </span>
                    {row.status ? (
                      <span className="fm-run-progress__event-status">{row.status}</span>
                    ) : null}
                    {row.durationMs !== null ? (
                      <span className="fm-run-progress__event-duration">
                        {formatRunDuration(row.durationMs)}
                      </span>
                    ) : null}
                  </span>
                  {row.detail ? (
                    <span className="fm-run-progress__event-detail">{row.detail}</span>
                  ) : null}
                </span>
              </li>
            ))}
          </ol>
        </div>
      ) : (
        <div className="fm-footer-empty-strip fm-run-progress__activity-empty-strip" role="status">
          <span>No activity matches the current filter.</span>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => {
              setToneFilter("all");
              setQuery("");
            }}
          >
            <RotateCcw size={11} aria-hidden="true" />
            <span>Reset</span>
          </Button>
        </div>
      )}
    </section>
  );
}

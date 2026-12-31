"use client";

import type { CSSProperties, KeyboardEvent, PointerEvent, ReactNode } from "react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, Clipboard, Radio, Sigma } from "lucide-react";

import type { CurrentRunResource, RunPerformanceResource, ScalarWindowResource, StageExecutionResource } from "@/kernel/api/apiTypes";
import type { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";
import {
  useCurrentRunResource,
  useFrequencyDomainResponseProgressResource,
  useFrequencyDomainResponseSweepResource,
  useObjectMetricsResource,
  useRunPerformanceResource,
  useScalarWindowResource,
  useSolverStatusResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useRuntimeUserSolvePhase } from "@/kernel/runtime/useRuntimeUserSolvePhase";
import { useSelectionSelector } from "@/kernel/selection/useSelection";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { formatTorquePairFromTesla, formatTorqueT } from "@/shared/domain/physics/torqueUnits";
import { Progress } from "@/shared/ui/Progress";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/shared/ui/Tooltip";

import { AuthoredAntennaTelemetry } from "./AuthoredAntennaTelemetry";
import {
  formatAntennaFieldEta,
  useAntennaFieldEta,
  type AntennaFieldEta,
} from "./antennaFieldEta";

import { type FooterTelemetryStatus, resolveFooterSolverStatus, resolveFooterAntennaStage, resolveFooterEigensolveStage, resolvePrimaryTelemetryObjectId, resolveFooterMagneticModelPresent } from "./FooterTelemetry.model";
import { readAntennaProgress, buildFooterTelemetryModel, type FooterLiveScalarSample, type FooterAntennaProgress, isFrequencyResponseStageKind, type FooterFrequencyDomainProgress, type FooterTelemetryGroup, type FooterTelemetryMetric } from "./FooterTelemetry.presentation";
import { resolveFooterPerformanceProgressFraction } from "./footerPerformanceProgress";
import { resolveFooterStageSelection, resolveFooterStepCounters, type FooterStageSelection, type FooterStepCounters } from "./footerStepCounters";

const FOOTER_SCALAR_COLUMNS = ["step", "time", "dt", "pseudo_time_s", "mx", "my", "mz", "e_total"] as const;
const FOOTER_HISTORY_COLUMNS = ["step", "time", "pseudo_time_s", "e_total", "max_torque_T"] as const;
const HISTORY_LIMIT = 120;
const FOOTER_INTEGER_FORMAT = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });

type TelemetryClipboard = {
  copiedKey: string | null;
  announcement: string;
  copyValue: (key: string, text: string, label: string) => void;
};

function useTelemetryClipboard(): TelemetryClipboard {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => () => {
    if (timerRef.current) clearTimeout(timerRef.current);
  }, []);

  const copyValue = useCallback((key: string, text: string, label: string) => {
    void copyTextToClipboard(text).then(() => {
      setCopiedKey(key);
      setAnnouncement(`Copied ${label}: ${text}`);
      if (timerRef.current) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(() => {
        setCopiedKey(null);
      }, 1_800);
    }).catch(() => {
      setAnnouncement(`Could not copy ${label}`);
    });
  }, []);

  return { copiedKey, announcement, copyValue };
}

export function FooterTelemetry({
  bus,
  status,
  stageExecution,
  statusHost = null,
  view,
}: {
  bus: EventBus<KernelEventMap>;
  status: FooterTelemetryStatus | null;
  stageExecution: Pick<ResourceResult<StageExecutionResource | null>, "data" | "status">;
  /** Dock header slot for the run status; falls back to an in-panel strip. */
  statusHost?: HTMLElement | null;
  view: "overview" | "antenna" | "eigensolve";
}) {
  const clipboard = useTelemetryClipboard();
  const solverStatus = useSolverStatusResource({
    enabled: Boolean(status) && (view === "overview" || view === "eigensolve"),
  });
  const solverStatusForRun = resolveFooterSolverStatus(status, solverStatus.data);
  const currentSolverIntegrator = solverStatusForRun?.integrator?.trim() || null;
  const observedStageIndex = status?.run?.stage_index;
  const currentStageIndex = typeof observedStageIndex === "number" && Number.isSafeInteger(observedStageIndex)
    ? observedStageIndex
    : null;
  const [lastKnownIntegrator, setLastKnownIntegrator] = useState<{
    runId: string;
    stageIndex: number | null;
    value: string;
  } | null>(null);
  const currentRunId = status?.run?.run_id ?? null;
  if (currentRunId && currentSolverIntegrator &&
      (lastKnownIntegrator?.runId !== currentRunId ||
        lastKnownIntegrator.stageIndex !== currentStageIndex ||
        lastKnownIntegrator.value !== currentSolverIntegrator)) {
    setLastKnownIntegrator({
      runId: currentRunId,
      stageIndex: currentStageIndex,
      value: currentSolverIntegrator,
    });
  }
  const runtimeIntegrator = currentSolverIntegrator ??
    (lastKnownIntegrator && lastKnownIntegrator.runId === currentRunId &&
      lastKnownIntegrator.stageIndex === currentStageIndex
      ? lastKnownIntegrator.value
      : null);
  const antennaStage = resolveFooterAntennaStage(status, stageExecution.data);
  const eigensolveStage = resolveFooterEigensolveStage(status, stageExecution.data);
  const antennaNumerical = antennaStage ? readAntennaProgress(antennaStage.record) : null;
  const stageClockKey =
    view === "antenna"
      ? !antennaNumerical
        ? antennaStage?.clockKey ?? null
        : null
      : view === "eigensolve"
        ? eigensolveStage?.clockKey ?? null
        : null;
  const stageNowMs = useAntennaStageClock(stageClockKey);
  const antennaEta = useAntennaFieldEta(
    view === "antenna" && antennaStage?.active && antennaNumerical?.phase === "evaluating_field"
      ? {
          identity: antennaStage.identityKey,
          completed: antennaNumerical.completed_targets,
          total: antennaNumerical.total_targets,
          elapsedSeconds: antennaNumerical.elapsed_seconds,
        } : null,
  );
  const generalTelemetryEnabled = Boolean(status) && view === "overview" && !antennaStage;
  const performance = useRunPerformanceResource({
    enabled: generalTelemetryEnabled && Boolean(status?.run?.run_id),
  });
  const liveSample = useFooterLiveScalarSample(bus);
  const runId = status?.run?.run_id ?? null;
  const sessionEpoch = status?.sessionEpoch ?? null;
  const historyWindow = useScalarWindowResource({
    columns: FOOTER_HISTORY_COLUMNS,
    enabled: generalTelemetryEnabled && runId !== null,
    limit: HISTORY_LIMIT,
    tail: true,
  });
  const acceptedHistory = useMemo(
    () => resolveAcceptedFooterHistory(historyWindow.data, runId, sessionEpoch),
    [historyWindow.data, runId, sessionEpoch],
  );
  const scalarWindow = useScalarWindowResource({
    columns: FOOTER_SCALAR_COLUMNS,
    enabled: generalTelemetryEnabled,
    limit: 1,
    tail: true,
  });
  const scene = useSceneResource();
  const selectedObjectId = useSelectionSelector(
    (selection) => selection.objectId,
  );
  const objectId = useMemo(
    () => resolvePrimaryTelemetryObjectId(scene.data, selectedObjectId),
    [scene.data, selectedObjectId],
  );
  const objectMetrics = useObjectMetricsResource(generalTelemetryEnabled ? objectId : null);
  // Frequency-response artifacts exist only for studies with such a stage;
  // polling them elsewhere only produces 404s.
  const loadsFrequencyResponse =
    (generalTelemetryEnabled || (Boolean(status) && view === "eigensolve")) &&
    studyHasFrequencyResponseStage(solverStatusForRun?.stage_kind, stageExecution.data);
  const responseProgress = useFrequencyDomainResponseProgressResource({
    enabled: loadsFrequencyResponse,
  });
  const responseSweep = useFrequencyDomainResponseSweepResource({
    enabled: loadsFrequencyResponse,
  });
  const currentRun = useCurrentRunResource({ enabled: generalTelemetryEnabled });
  const currentRunForStatus = resolveFooterCurrentRun(status, currentRun.data);
  const userSolvePhase = useRuntimeUserSolvePhase(
    generalTelemetryEnabled && status ? {
      detailedRuntimeState: solverStatusForRun?.runtime_state,
      runStatus: currentRunForStatus?.status,
      runStatusReason: currentRunForStatus?.status_reason,
      sessionSolverState: status.solver.state,
    } : null,
  );
  // 204/null from `/simulation/stages/execution` means this runtime does not
  // publish stage execution; it is not an error and not a missing identity.
  const stageExecutionUnpublished =
    stageExecution.data === null &&
    (stageExecution.status === "ready" || stageExecution.status === "idle");
  const stageSelection = resolveFooterStageSelection(status, stageExecution.data);
  const stageHandoff = Boolean(
    stageSelection?.execution && stageSelection.runActive && stageSelection.activeStageIndex === null,
  );
  const stageProgress = resolveFooterStageProgress(
    stageSelection, status, stageHandoff ? null : performance.data,
    stageHandoff ? null : scalarWindow.data?.series,
  );
  const stepCounters = resolveFooterStepCounters(
    status, stageExecution.data, performance.data, scalarWindow.data, performance.status, stageSelection,
  );
  const telemetry = buildFooterTelemetryModel(
    status,
    objectId && objectMetrics.data?.object_id === objectId ? objectMetrics.data : null,
    solverStatusForRun,
    stageHandoff ? null : liveSample,
    stageExecution.data,
    responseProgress.data,
    responseSweep.data,
    stageHandoff ? null : scalarWindow.data,
    {
      magneticModelPresent: resolveFooterMagneticModelPresent(scene),
      performance: stageHandoff ? null : performance.data,
      performanceStatus: performance.status,
      performanceRefreshFailed: Boolean(performance.error || performance.refreshError),
      currentRunStatus: currentRunForStatus?.status,
      acceptedScalarWindow: scalarWindow.data,
      scalarHistory: historyWindow.data,
      runtimeIntegrator,
      nowMs: stageNowMs,
      stageExecutionUnpublished,
      stageHandoff,
      stageProgressAvailable: stageProgress?.percent !== null && stageProgress !== null,
      stageReference: stageProgress?.active && stageProgress.stageIndex !== null
        ? { stageIndex: stageProgress.stageIndex, stageId: stageProgress.stageId }
        : null,
      telemetryView: view,
      userSolvePhase,
    },
  );
  const stepCounterMetrics = useMemo<FooterTelemetryMetric[]>(() => {
    if (!status || view !== "overview") return [];
    const attempt = stepCounters.activeAttemptId
      ? ` · ${stepCounters.activeStepSource === "sample" ? "sample" : "solver"} attempt ${stepCounters.activeAttemptId}`
      : "";
    const stageContext = stepCounters.activeStageIndex === null
      ? stepCounters.handoff
        ? `Between stages ${stepCounters.handoff.fromStageIndex + 1} and ${stepCounters.handoff.toStageIndex + 1}`
        : "No active stage step counter"
      : `Stage ${stepCounters.activeStageIndex + 1}${attempt}`;
    const missingStages = stepCounters.missingStageIndexes.length > 0
      ? `Missing stage counters: ${stepCounters.missingStageIndexes.map((index) => index + 1).join(", ")}`
      : "";
    const runValue = stepCounters.runSteps === null
      ? "—"
      : `${stepCounters.runStepsExact ? "" : "≥"}${FOOTER_INTEGER_FORMAT.format(stepCounters.runSteps)}`;
    return [
      {
        detail: stepCounters.activeStepSource === "solver"
          ? "Current stage-local step from the matching run, stage, and solver attempt."
          : stepCounters.activeStepSource === "sample"
            ? "Current stage-local step from the accepted scalar observation and its attempt identity."
            : "No current stage-local step is verified.",
        icon: <span aria-hidden="true">#</span>,
        id: "stage-steps",
        label: "Stage steps",
        subdetail: stageContext,
        unit: "steps",
        value: stepCounters.stageSteps === null
          ? "—"
          : FOOTER_INTEGER_FORMAT.format(stepCounters.stageSteps),
      },
      {
        detail: stepCounters.runStepsExact
          ? "Sum of published completed-stage counts and the current stage-local count."
          : missingStages || "Known subtotal only; one or more stage counters are unavailable.",
        icon: <span aria-hidden="true">#</span>,
        id: "run-steps",
        label: "Run steps",
        subdetail: missingStages || (stepCounters.handoff
          ? `Stage handoff · ${stepCounters.handoff.fromStageIndex + 1} → ${stepCounters.handoff.toStageIndex + 1}`
          : stepCounters.runStepsExact ? "Complete published count" : "Incomplete published count"),
        unit: "steps",
        value: runValue,
      },
    ];
  }, [status, stepCounters, view]);
  const displayMetrics = useMemo(
    () => [...telemetry.metrics, ...stepCounterMetrics],
    [stepCounterMetrics, telemetry.metrics],
  );
  const legacyHistory = useTelemetryHistory(
    acceptedHistory ? null : runId,
    acceptedHistory ? null : telemetry.metrics.find((metric) => metric.id === "time")?.numeric ?? null,
    telemetry.metrics.find((metric) => metric.id === "energy-total")?.numeric ?? null,
    telemetry.metrics.find((metric) => metric.id === "max-torque")?.numeric ?? null,
  );
  const history = acceptedHistory ?? legacyHistory;

  if (view === "antenna" && !antennaStage) {
    return (
      <AuthoredAntennaTelemetry
        scene={scene.data}
        sceneStatus={scene.status}
        hasRun={status ? Boolean(status.run?.run_id) : null}
      />
    );
  }
  if (view === "eigensolve" && !eigensolveStage) {
    return (
      <div className="fm-footer-telemetry fm-footer-telemetry--empty-shell" role="region" aria-label="Eigensolve telemetry">
        <div className="fm-footer-telemetry__empty">
          <div className="fm-footer-telemetry__empty-head">
            <span className="fm-footer-telemetry__pill" data-tone="neutral">
              <Sigma size={11} aria-hidden="true" />
              Eigensolve
            </span>
            <strong>No eigensolve stage in the current execution</strong>
          </div>
          <span>Run a Study containing an Eigenmodes or Frequency Response stage to inspect modal solver counters, residuals, and publication.</span>
        </div>
      </div>
    );
  }
  if (view === "overview" && antennaStage) {
    return (
      <div className="fm-footer-telemetry fm-footer-telemetry--empty-shell" role="region" aria-label="Simulation telemetry">
        <div className="fm-footer-telemetry__empty">
          <div className="fm-footer-telemetry__empty-head">
            <span className="fm-footer-telemetry__pill" data-tone="accent">
              <Radio size={11} aria-hidden="true" />
              Antenna active
            </span>
            <strong>{telemetry.statusTitle}</strong>
          </div>
          <span>Open the Antenna tab for field samples, phase and result publication.</span>
        </div>
      </div>
    );
  }

  const statusSummary = (
    <TelemetryStatusSummary
      detail={telemetry.statusDetail}
      online={telemetry.onlineTitle}
      onlineDetail={telemetry.onlineDetail}
      state={telemetry.statusState}
      title={telemetry.statusTitle}
    />
  );
  const isAntennaView = view === "antenna" && Boolean(antennaStage);
  const isEigensolveView = view === "eigensolve" && Boolean(eigensolveStage);
  // Active Antenna and Eigensolve views embed their progress strip inside Card 1
  // to preserve single-row dock height; Overview keeps its contextual strip.
  const progressStrip = !isAntennaView && !isEigensolveView
    ? telemetry.frequencyDomainProgress ? (
        <FrequencyDomainProgressStrip progress={telemetry.frequencyDomainProgress} />
      ) : telemetry.stageProgressNotice ? (
        <span
          className="fm-footer-telemetry__notice"
          data-state="unpublished"
          title="The runtime returned no stage execution projection (HTTP 204). Run status remains authoritative."
        >
          {telemetry.stageProgressNotice}
        </span>
      ) : null
    : null;

  return (
    <div
      className="fm-footer-telemetry"
      role="region"
      aria-label={
        view === "antenna"
          ? "Antenna telemetry"
          : view === "eigensolve"
            ? "Eigensolve telemetry"
            : "Simulation telemetry"
      }
    >
      {statusHost ? createPortal(statusSummary, statusHost) : null}
      {!statusHost || progressStrip ? (
        <div className="fm-footer-telemetry__strip">
          {statusHost ? null : statusSummary}
          {progressStrip}
        </div>
      ) : null}

      <TooltipProvider delayDuration={250} skipDelayDuration={120}>
        <div className="fm-footer-telemetry__metrics">
          {isAntennaView ? (
            <AntennaTelemetryBoard
              clipboard={clipboard}
              eta={antennaEta}
              metrics={telemetry.metrics}
              progress={telemetry.antennaProgress}
              statusDetail={telemetry.statusDetail}
              statusState={telemetry.statusState}
            />
          ) : isEigensolveView ? (
            <EigensolveTelemetryBoard
              clipboard={clipboard}
              frequencyDomainProgress={telemetry.frequencyDomainProgress}
              metrics={telemetry.metrics}
              statusDetail={telemetry.statusDetail}
              statusState={telemetry.statusState}
            />
          ) : (
            <TelemetryBoard
              clipboard={clipboard}
              history={history}
              metrics={displayMetrics}
              stage={stageProgress}
              stepCounters={stepCounters}
            />
          )}
        </div>
      </TooltipProvider>

      <span className="fm-footer-telemetry__live-region" role="status" aria-live="polite">
        {clipboard.announcement}
      </span>
    </div>
  );
}

/** Status reads as plain words; the "System Status:" prefix only repeats the context. */
function compactStatusTitle(title: string): string {
  return title.replace(/^System Status:\s*/i, "");
}

function TelemetryStatusSummary({
  detail,
  online,
  onlineDetail,
  state,
  title,
}: {
  detail: string;
  online: string;
  onlineDetail: string;
  state: string;
  title: string;
}) {
  const label = compactStatusTitle(title);
  return (
    <span
      className="fm-footer-telemetry__status"
      data-state={state}
      role="status"
      title={`${label}: ${detail}\n${online}: ${onlineDetail}`}
    >
      <span className="fm-footer-telemetry__strip-dot" data-state={state} aria-hidden="true" />
      <span className="fm-footer-telemetry__status-title">{label}</span>
      <span className="fm-footer-telemetry__status-online">{online}</span>
    </span>
  );
}

function useFooterLiveScalarSample(
  bus: EventBus<KernelEventMap>,
): FooterLiveScalarSample | null {
  const [sample, setSample] = useState<FooterLiveScalarSample | null>(null);

  useEffect(
    () => bus.subscribe("telemetry:scalar-sample", (next) => setSample(next)),
    [bus],
  );

  return sample;
}

function useAntennaStageClock(identity: string | null): number | null {
  const [clock, setClock] = useState<{ identity: string; nowMs: number } | null>(null);
  useEffect(() => {
    if (!identity) return;
    const timer = globalThis.setInterval(() => {
      setClock({ identity, nowMs: Date.now() });
    }, 1_000);
    return () => globalThis.clearInterval(timer);
  }, [identity]);
  return clock?.identity === identity ? clock.nowMs : null;
}

function AntennaFieldProgressStrip({ progress, eta }: {
  progress: FooterAntennaProgress;
  eta: AntennaFieldEta;
}) {
  return (
    <div className="fm-footer-telemetry__antenna-progress" data-active={progress.active}>
      <span className="fm-footer-telemetry__antenna-progress-label">Field samples</span>
      <Progress
        value={progress.percent}
        aria-label="Antenna field sampling"
        aria-valuetext={progress.percent === null ? "Progress not reported" : progress.samples}
      />
      <span className="fm-footer-telemetry__antenna-progress-count">
        {progress.percent === null ? "Progress not reported" : progress.samples}
      </span>
      {progress.percent === 100 ? (
        <span className="fm-footer-telemetry__antenna-eta">Field sampling complete</span>
      ) : eta.state === "ready" || eta.state === "estimating" ? (
        <span
          className="fm-footer-telemetry__antenna-eta"
          title="Approximate remaining field evaluation time from recent completed points and elapsed pulses. Point cost varies; validation and publication are excluded."
        >
          {eta.state === "ready"
            ? "Estimated field time left " + formatAntennaFieldEta(eta.seconds)
            : "Estimating field time…"}
        </span>
      ) : null}
    </div>
  );
}

function studyHasFrequencyResponseStage(
  solverStageKind: string | null | undefined,
  stageExecution: StageExecutionResource | null | undefined,
): boolean {
  return (
    isFrequencyResponseStageKind(solverStageKind) ||
    isFrequencyResponseStageKind(stageExecution?.active_stage_kind) ||
    (stageExecution?.stages ?? []).some((stage) =>
      isFrequencyResponseStageKind(stage.kind),
    )
  );
}

function FrequencyDomainProgressStrip({
  progress,
}: {
  progress: FooterFrequencyDomainProgress;
}) {
  const barWidth = progress.percent ?? 100;
  const modesChip = progress.modesLabel
    ? progress.modesLabel.includes("/")
      ? `${progress.modesLabel} modes`
      : progress.modesLabel.endsWith("requested")
        ? `${progress.modesLabel.replace(/ requested$/, "")} modes requested`
        : `${progress.modesLabel} modes`
    : null;
  // A single-point sweep reports the same current frequency and range.
  const chips = Array.from(new Set([
    progress.solutionLabel ?? progress.pointLabel,
    progress.subwindowLabel && progress.subwindowLabel !== progress.pointLabel
      ? progress.subwindowLabel
      : null,
    modesChip,
    progress.frequencyLabel && progress.frequencyLabel !== "pending"
      ? progress.frequencyLabel
      : null,
    progress.modeLabel ?? progress.rangeLabel,
  ].filter((label): label is string => Boolean(label))));
  const ariaValueText =
    progress.percent === null
      ? `${progress.phaseLabel ?? progress.title} (${progress.percentLabel})`
      : `${progress.phaseLabel ?? progress.title}: ${progress.percentLabel}`;

  return (
    <div className="fm-footer-telemetry__freq-strip" title={progress.detail}>
      <span className="fm-footer-telemetry__freq-strip-title">{progress.title}</span>
      {chips.map((chip, index) => (
        <span
          key={chip}
          className="fm-footer-telemetry__freq-strip-chip"
          data-secondary={index > 0 ? "true" : undefined}
          tabIndex={0}
          aria-label={chip}
          title={chip}
        >
          {chip}
        </span>
      ))}
      <div
        aria-label={progress.title}
        aria-valuemax={100}
        aria-valuemin={0}
        aria-valuenow={progress.percent ?? undefined}
        aria-valuetext={ariaValueText}
        role="progressbar"
        className={
          progress.percent === null
            ? "fm-footer-telemetry__freq-strip-track fm-footer-telemetry__freq-strip-track--indeterminate"
            : "fm-footer-telemetry__freq-strip-track"
        }
      >
        <span
          className="fm-footer-telemetry__freq-strip-bar"
          style={{ width: `${barWidth}%` }}
        />
      </div>
      <span className="fm-footer-telemetry__freq-strip-percent">{progress.percentLabel}</span>
    </div>
  );
}

function resolveFooterCurrentRun(
  status: FooterTelemetryStatus | null | undefined,
  currentRun: CurrentRunResource | null | undefined,
): CurrentRunResource | null {
  if (
    !status?.run?.run_id ||
    !currentRun ||
    currentRun.session_id !== status.sessionId ||
    currentRun.run_id !== status.run.run_id
  ) {
    return null;
  }
  return currentRun;
}

const FOOTER_TELEMETRY_GROUP_LABELS: Record<FooterTelemetryGroup, string> = {
  runtime: "Runtime",
  solver: "Solver",
  magnetization: "Magnetization",
  energy: "Energy",
};

/** Compact display value for Energy breakdown rows without ever chopping the exponent. */
export function formatCompactEnergyValue(
  value: string,
  numeric: number | null | undefined,
): string {
  if (typeof numeric !== "number" || !Number.isFinite(numeric)) return value;
  if (numeric === 0) return "0";
  const abs = Math.abs(numeric);
  if (abs >= 1e-2 && abs < 1e4) return value;
  return numeric.toExponential(4).replace("e+", "e");
}

/** Compact torque display for headers and chart scale bounds. */
export function formatCompactTorqueValue(valueT: number): string {
  if (!Number.isFinite(valueT)) return "—";
  if (valueT === 0) return "0 T";
  return `${valueT.toExponential(3).replace("e+", "e")} T`;
}

/** Compact scale bound display for sparklines. */
function formatSparkBound(value: number, unit?: string): string {
  if (!Number.isFinite(value)) return "—";
  if (value === 0) return unit ? `0 ${unit}` : "0";
  const abs = Math.abs(value);
  const formatted = abs >= 1e-2 && abs < 1e4
    ? Number(value.toPrecision(4)).toString()
    : value.toExponential(2).replace("e+", "e");
  return unit ? `${formatted} ${unit}` : formatted;
}

/** Full-precision string for tooltips and click-to-copy. */
export function formatFullPrecisionValue(
  value: string,
  numeric: number | null | undefined,
  unit?: string,
): string {
  if (typeof numeric === "number" && Number.isFinite(numeric)) {
    if (numeric === 0) return unit ? `0 ${unit}` : "0";
    const abs = Math.abs(numeric);
    const precise = abs >= 1e-3 && abs < 1e6
      ? Number(numeric.toPrecision(10)).toString()
      : numeric.toExponential(8).replace(/\.?0+(e[+-]\d+)$/, "$1");
    return unit ? `${precise} ${unit}` : precise;
  }
  return unit ? `${value} ${unit}` : value;
}

/** Normalizes signed negative zero (e.g. "-0.000000") for crisp display. */
function normalizeSignedZeroDisplay(value: string): string {
  return /^-0(?:\.0+)?$/.test(value) ? value.slice(1) : value;
}

type DisplayFooterMetric = FooterTelemetryMetric & {
  unpublished?: boolean;
};

/**
 * Deduplicates redundant single-stage step counters and collapses dual
 * unpublished rate rows while preserving multi-stage, handoff, and distinct
 * solver-vs-sample clock readings.
 */
export function selectRunCardMetrics(
  byId: ReadonlyMap<string, FooterTelemetryMetric>,
  stage: FooterStageProgress | null,
  stepCounters: FooterStepCounters,
): DisplayFooterMetric[] {
  const hasValue = (metric: FooterTelemetryMetric | undefined): boolean =>
    Boolean(metric && metric.value !== "—");
  const mergeSubdetail = (...parts: Array<string | null | undefined>): string => {
    const unique: string[] = [];
    for (const part of parts) {
      const clean = part?.trim();
      if (clean && !unique.includes(clean)) unique.push(clean);
    }
    return unique.join(" · ");
  };

  const isMultiStage = Boolean(
    (stage && stage.total !== null && stage.total > 1) ||
    stepCounters.handoff !== null ||
    stepCounters.missingStageIndexes.length > 0,
  );

  const stageStepsM = byId.get("stage-steps");
  const runStepsM = byId.get("run-steps");
  const solverStepM = byId.get("solver-progress");
  const sampleStepM = byId.get("step");
  const rows: DisplayFooterMetric[] = [];

  if (isMultiStage) {
    const duplicateSample = Boolean(
      sampleStepM &&
      sampleStepM.label === "Step" &&
      (sampleStepM.value === stageStepsM?.value ||
        sampleStepM.value === runStepsM?.value ||
        (!hasValue(sampleStepM) && (stageStepsM || runStepsM))),
    );
    if (stageStepsM) {
      const sameSolver = Boolean(solverStepM && solverStepM.value === stageStepsM.value);
      rows.push({
        ...stageStepsM,
        subdetail: mergeSubdetail(
          stageStepsM.subdetail,
          sameSolver ? solverStepM?.subdetail : null,
          duplicateSample && sampleStepM?.value === stageStepsM.value ? sampleStepM.subdetail : null,
        ),
      });
    }
    if (runStepsM) {
      rows.push({
        ...runStepsM,
        subdetail: mergeSubdetail(
          runStepsM.subdetail,
          duplicateSample && sampleStepM?.value !== stageStepsM?.value ? sampleStepM?.subdetail : null,
        ),
      });
    }
    if (solverStepM && solverStepM.value !== stageStepsM?.value) {
      rows.push(solverStepM);
    }
    if (sampleStepM && !duplicateSample) {
      rows.push(sampleStepM);
    }
  } else {
    const distinctStageAndRun =
      Boolean(stageStepsM && runStepsM) &&
      hasValue(stageStepsM) &&
      hasValue(runStepsM) &&
      stageStepsM!.value !== runStepsM!.value;
    if (distinctStageAndRun && stageStepsM && runStepsM) {
      rows.push(stageStepsM, runStepsM);
      if (solverStepM && solverStepM.value !== stageStepsM.value) rows.push(solverStepM);
      if (sampleStepM && (sampleStepM.label === "Sample step" ||
          (sampleStepM.value !== stageStepsM.value && sampleStepM.value !== runStepsM.value))) {
        rows.push(sampleStepM);
      }
    } else {
      const primary =
        (stageStepsM && hasValue(stageStepsM) ? stageStepsM : null) ??
        (runStepsM && hasValue(runStepsM) ? runStepsM : null) ??
        (solverStepM && hasValue(solverStepM) ? solverStepM : null) ??
        (sampleStepM && hasValue(sampleStepM) ? sampleStepM : null) ??
        sampleStepM ??
        stageStepsM ??
        runStepsM;
      const distinctSample = Boolean(
        primary &&
        sampleStepM &&
        sampleStepM.label === "Sample step" &&
        hasValue(sampleStepM) &&
        sampleStepM.value !== primary.value,
      );
      if (primary) {
        const label = distinctSample
          ? (solverStepM || stepCounters.activeStepSource === "solver" ? "Solver step" : "Steps")
          : "Steps";
        rows.push({
          ...primary,
          id: distinctSample ? primary.id : "steps",
          label,
          detail: stage?.total === 1 && hasValue(stageStepsM) && hasValue(runStepsM)
            ? `Single-stage run (stage and run totals match). ${primary.detail}`
            : primary.detail,
          subdetail: mergeSubdetail(
            stageStepsM?.subdetail,
            solverStepM?.subdetail,
            !distinctSample ? sampleStepM?.subdetail : null,
          ),
        });
      }
      if (distinctSample && sampleStepM) {
        rows.push(sampleStepM);
      }
    }
  }

  const dt = byId.get("dt");
  if (dt) rows.push(dt);
  const simTime = byId.get("sim-time");
  if (simTime) rows.push(simTime);
  const activeRuntime = byId.get("active-runtime");
  if (activeRuntime) rows.push(activeRuntime);

  const stageRate = byId.get("stage-rate");
  const endToEndRate = byId.get("rate");
  const hasStageRate = hasValue(stageRate);
  const hasEndToEndRate = hasValue(endToEndRate);
  if (stageRate && hasStageRate && endToEndRate && hasEndToEndRate) {
    rows.push(stageRate, endToEndRate);
  } else if (stageRate && hasStageRate) {
    rows.push(stageRate);
  } else if (endToEndRate && hasEndToEndRate) {
    rows.push(endToEndRate);
  } else if (stageRate || endToEndRate) {
    const rateFallback = stageRate ?? endToEndRate!;
    rows.push({
      detail: "Step throughput rate — neither stage nor end-to-end rate is published yet.",
      icon: rateFallback.icon,
      id: "rate",
      label: "Rate",
      subdetail: mergeSubdetail(stageRate?.subdetail, endToEndRate?.subdetail),
      unit: "steps/s",
      value: "—",
      unpublished: true,
    });
  }

  const solver = byId.get("active-solver");
  if (solver) rows.push(solver);
  return rows;
}

/**
 * One readout: label and value with full-precision hover/focus tooltip and
 * click-to-copy. Action button uses no `aria-pressed` (one-shot copy).
 */
function TelemetryMetric({
  ariaLabel,
  clipboard,
  copyKey,
  copyText,
  detail,
  displayValue,
  fullPrecision,
  group,
  label,
  subdetail,
  unit,
  unpublished,
  value,
  visual,
}: {
  ariaLabel?: string;
  clipboard: TelemetryClipboard;
  copyKey: string;
  copyText?: string;
  detail: string;
  displayValue?: string;
  fullPrecision?: string;
  group: FooterTelemetryGroup;
  label: ReactNode;
  subdetail: string;
  unit?: string;
  unpublished?: boolean;
  value: string;
  visual?: ReactNode;
}) {
  const shown = displayValue ?? value;
  const reading = `${shown}${unit ? ` ${unit}` : ""}`;
  const precise = fullPrecision ?? `${value}${unit ? ` ${unit}` : ""}`;
  const canCopy = value !== "—" && value !== "Not reported" && value !== "Progress not reported";
  const textToCopy = copyText ?? precise;
  const isCopied = clipboard.copiedKey === copyKey;
  const plainLabel = ariaLabel ?? String(label);

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          className="fm-footer-telemetry__metric"
          data-copyable={canCopy ? "true" : "false"}
          data-copied={isCopied ? "true" : undefined}
          data-group={group}
          data-unpublished={unpublished ? "true" : undefined}
          aria-label={canCopy ? `${plainLabel}: ${precise}. Copy value` : `${plainLabel}: ${reading}`}
          onClick={() => {
            if (canCopy) clipboard.copyValue(copyKey, textToCopy, plainLabel);
          }}
        >
          <span className="fm-footer-telemetry__metric-label">{label}</span>
          {visual}
          <span className="fm-footer-telemetry__metric-value">
            <span className="fm-footer-telemetry__metric-number">{shown}</span>
            {unit ? <span className="fm-footer-telemetry__metric-unit">{unit}</span> : null}
            {isCopied ? (
              <Check className="fm-footer-telemetry__metric-copied" size={11} aria-hidden="true" />
            ) : null}
          </span>
        </button>
      </TooltipTrigger>
      <TooltipContent
        className="fm-footer-telemetry__tooltip"
        data-group={group}
        side="top"
        align="start"
      >
        <span className="fm-footer-telemetry__tooltip-head">
          <span className="fm-footer-telemetry__tooltip-label">{label}</span>
          <span className="fm-footer-telemetry__tooltip-group">{FOOTER_TELEMETRY_GROUP_LABELS[group]}</span>
        </span>
        <span className="fm-footer-telemetry__tooltip-value">{precise}</span>
        <span className="fm-footer-telemetry__tooltip-detail">{detail}</span>
        {subdetail ? <span className="fm-footer-telemetry__tooltip-detail">{subdetail}</span> : null}
        {canCopy ? (
          <span className="fm-footer-telemetry__tooltip-hint">
            {isCopied ? "Copied to clipboard" : "Click to copy full precision"}
          </span>
        ) : null}
      </TooltipContent>
    </Tooltip>
  );
}

/* -- Telemetry board --
 * Run: simulated time hero with active stage progress and deduplicated counters.
 * Magnetization: diverging bars for <m_i>, magnitude gauge for |<m>|, copyable vector.
 * Energy: card-width-aware breakdown + total energy sparkline, zero truncation.
 * Convergence: live max torque readout + interactive log-scale sparkline with bounds. */

type FooterStageProgress = {
  active: boolean;
  badgeLabel: string;
  handoffLabel: string | null;
  index: number | null;
  label: string | null;
  percent: number | null;
  runActive: boolean;
  stageId: string | null;
  stageIndex: number | null;
  total: number | null;
};

function resolveFooterStageProgress(
  selection: FooterStageSelection | null,
  status: FooterTelemetryStatus | null,
  performance?: RunPerformanceResource | null,
  scalarSeries?: ScalarWindowResource["series"] | null,
): FooterStageProgress | null {
  if (!selection || (selection.terminal && selection.activeStageIndex === null)) return null;
  const total = selection.totalStages;
  const run = status?.run;
  if (!run?.run_id || total === null) return null;

  if (selection.activeStageIndex !== null) {
    const record = selection.activeStage;
    const stageIndex = selection.activeStageIndex;
    const stageId = selection.activeStageId;
    const performanceFraction = resolveFooterPerformanceProgressFraction(
      run.run_id, performance, { stageIndex, stageId }, scalarSeries,
    );
    const recordPercent = typeof record?.progress_percent === "number" &&
        Number.isFinite(record.progress_percent)
      ? Math.min(100, Math.max(0, record.progress_percent))
      : null;
    const percent = recordPercent ?? (performanceFraction === null ? null : performanceFraction * 100);
    if (selection.terminal && selection.execution === null && percent === null) return null;
    return {
      active: true,
      badgeLabel: `Stage ${stageIndex + 1}/${total}`,
      handoffLabel: null,
      index: stageIndex + 1,
      label: record?.progress_label ?? record?.label ?? record?.kind ?? (run.stage_label.trim() || null),
      percent,
      runActive: selection.runActive,
      stageId,
      stageIndex,
      total,
    };
  }

  if (selection.handoff) {
    const from = selection.handoff.fromStageIndex + 1;
    const to = selection.handoff.toStageIndex + 1;
    return {
      active: false,
      badgeLabel: `Stage ${from} → ${to}`,
      handoffLabel: `Between stages ${from} and ${to}`,
      index: null,
      label: null,
      percent: null,
      runActive: true,
      stageId: null,
      stageIndex: null,
      total,
    };
  }

  if (selection.runActive && selection.execution) {
    return {
      active: false,
      badgeLabel: "Run active",
      handoffLabel: "Current stage is not published",
      index: null,
      label: null,
      percent: null,
      runActive: true,
      stageId: null,
      stageIndex: null,
      total,
    };
  }
  return null;
}

type TelemetryHistoryPoint = {
  value: number;
  step: number | null;
  time: number | null;
};

type TelemetryHistory = {
  energy: readonly number[];
  torque: readonly number[];
  energyPoints: readonly TelemetryHistoryPoint[];
  torquePoints: readonly TelemetryHistoryPoint[];
};

const EMPTY_HISTORY: TelemetryHistory = {
  energy: [],
  torque: [],
  energyPoints: [],
  torquePoints: [],
};

function resolveAcceptedFooterHistory(
  window: ScalarWindowResource | null | undefined,
  runId: string | null,
  sessionEpoch: string | null,
): TelemetryHistory | null {
  if (!runId || !sessionEpoch || window?.series?.run_id !== runId) return null;

  const stepColumn = window.columns.indexOf("step");
  const timeColumn = window.columns.indexOf("time");
  const energyColumn = window.columns.indexOf("e_total");
  const torqueColumn = window.columns.indexOf("max_torque_T");
  if (stepColumn < 0 || window.rows.length !== window.observation_frames.length) return EMPTY_HISTORY;

  const energy: number[] = [];
  const torque: number[] = [];
  const energyPoints: TelemetryHistoryPoint[] = [];
  const torquePoints: TelemetryHistoryPoint[] = [];
  for (const [index, row] of window.rows.entries()) {
    const frame = window.observation_frames[index];
    const step = row[stepColumn];
    if (frame.session_epoch !== sessionEpoch || frame.source_step !== step || !Number.isSafeInteger(step) || step < 0) {
      continue;
    }
    const rawTime = timeColumn >= 0 ? row[timeColumn] : null;
    const time = typeof rawTime === "number" && Number.isFinite(rawTime) ? rawTime : null;
    const total = energyColumn >= 0 ? row[energyColumn] : Number.NaN;
    const maxTorque = torqueColumn >= 0 ? row[torqueColumn] : Number.NaN;
    if (Number.isFinite(total)) {
      energy.push(total);
      energyPoints.push({ value: total, step, time });
    }
    if (Number.isFinite(maxTorque)) {
      torque.push(maxTorque);
      torquePoints.push({ value: maxTorque, step, time });
    }
  }
  return { energy, torque, energyPoints, torquePoints };
}

/** Keeps the readings observed in the current run, one point per new sim time. */
function appendTelemetryHistory(
  series: readonly number[],
  value: number | null,
): readonly number[] {
  return value === null ? series : [...series, value].slice(-HISTORY_LIMIT);
}

function appendTelemetryHistoryPoints(
  series: readonly TelemetryHistoryPoint[],
  value: number | null,
  time: number | null,
): readonly TelemetryHistoryPoint[] {
  return value === null ? series : [...series, { value, step: null, time }].slice(-HISTORY_LIMIT);
}

function useTelemetryHistory(
  runId: string | null,
  simTime: number | null,
  energy: number | null,
  torque: number | null,
): TelemetryHistory {
  const [state, setState] = useState<{ runId: string | null; time: number | null; history: TelemetryHistory }>(
    { runId: null, time: null, history: EMPTY_HISTORY },
  );
  // Derived during render: a new run resets the series, a new sim time appends.
  const base = state.runId === runId ? state : { runId, time: null, history: EMPTY_HISTORY };
  if (base !== state || (simTime !== null && simTime !== base.time)) {
    setState(simTime === null || simTime === base.time ? base : {
      runId,
      time: simTime,
      history: {
        energy: appendTelemetryHistory(base.history.energy, energy),
        torque: appendTelemetryHistory(base.history.torque, torque),
        energyPoints: appendTelemetryHistoryPoints(base.history.energyPoints, energy, simTime),
        torquePoints: appendTelemetryHistoryPoints(base.history.torquePoints, torque, simTime),
      },
    });
  }
  return state.runId === runId ? state.history : EMPTY_HISTORY;
}

function TelemetrySparkline({
  label,
  log = false,
  onInspectChange,
  onSelectPoint,
  pointsMeta,
  showBounds = false,
  unit,
  values,
}: {
  label: string;
  log?: boolean;
  onInspectChange?: (sample: TelemetryHistoryPoint | null) => void;
  onSelectPoint?: (sample: TelemetryHistoryPoint) => void;
  pointsMeta?: readonly TelemetryHistoryPoint[];
  showBounds?: boolean;
  unit?: string;
  values: readonly number[];
}) {
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);
  const points: number[] = [];
  const rawSamples: TelemetryHistoryPoint[] = [];
  for (let index = 0; index < values.length; index += 1) {
    const value = values[index]!;
    if (!Number.isFinite(value)) continue;
    const meta = pointsMeta?.[index] ?? { value, step: null, time: null };
    if (log) {
      if (value > 0) {
        points.push(Math.log10(value));
        rawSamples.push(meta);
      }
    } else {
      points.push(value);
      rawSamples.push(meta);
    }
  }
  if (points.length < 2) {
    // The chart keeps its frame before the run publishes samples; no data is invented.
    return (
      <span className="fm-footer-telemetry__spark-frame" data-empty="true">
        <svg aria-hidden="true" className="fm-footer-telemetry__spark" preserveAspectRatio="none" viewBox="0 0 100 30">
          <path className="fm-footer-telemetry__spark-grid" d="M0,8 L100,8 M0,16 L100,16 M0,24 L100,24" vectorEffect="non-scaling-stroke" />
          <path className="fm-footer-telemetry__spark-baseline" d="M0,28 L100,28" vectorEffect="non-scaling-stroke" />
        </svg>
        <span className="fm-footer-telemetry__spark-empty">{label}: no samples yet</span>
      </span>
    );
  }
  let min = points[0]!;
  let max = points[0]!;
  let rawMin = rawSamples[0]!.value;
  let rawMax = rawSamples[0]!.value;
  for (let index = 1; index < points.length; index += 1) {
    const value = points[index]!;
    if (value < min) min = value;
    if (value > max) max = value;
    const raw = rawSamples[index]!.value;
    if (raw < rawMin) rawMin = raw;
    if (raw > rawMax) rawMax = raw;
  }
  const span = max - min || 1;
  const coords = points.map((value, index) => ({
    x: (index / (points.length - 1)) * 100,
    y: 28 - ((value - min) / span) * 26,
  }));
  const path = coords
    .map((point, index) => `${index ? "L" : "M"}${point.x.toFixed(2)},${point.y.toFixed(2)}`)
    .join(" ");

  const activeIndex = hoverIndex !== null && hoverIndex < points.length ? hoverIndex : null;
  const activeSample = activeIndex !== null ? rawSamples[activeIndex]! : null;
  const displayCoord = activeIndex !== null ? coords[activeIndex]! : coords[coords.length - 1]!;
  const latestSample = rawSamples[rawSamples.length - 1]!;

  const updateInspection = (nextIndex: number | null) => {
    setHoverIndex(nextIndex);
    onInspectChange?.(nextIndex !== null ? rawSamples[nextIndex] ?? null : null);
  };

  const handlePointerMove = (event: PointerEvent<HTMLSpanElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const ratio = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width));
    const nearest = Math.round(ratio * (points.length - 1));
    updateInspection(nearest);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLSpanElement>) => {
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      const base = activeIndex ?? points.length - 1;
      updateInspection(Math.max(0, base - 1));
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      const base = activeIndex ?? 0;
      updateInspection(Math.min(points.length - 1, base + 1));
    } else if (event.key === "Home") {
      event.preventDefault();
      updateInspection(0);
    } else if (event.key === "End") {
      event.preventDefault();
      updateInspection(points.length - 1);
    } else if (event.key === "Escape") {
      updateInspection(null);
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      onSelectPoint?.(activeSample ?? latestSample);
    }
  };

  const maxLabel = formatSparkBound(rawMax, unit);
  const minLabel = formatSparkBound(rawMin, unit);
  const activeReading = activeSample
    ? `${activeSample.step !== null ? `#${FOOTER_INTEGER_FORMAT.format(activeSample.step)} · ` : ""}${formatSparkBound(activeSample.value, unit)}`
    : null;

  return (
    <span
      className="fm-footer-telemetry__spark-frame"
      data-inspecting={activeIndex !== null ? "true" : undefined}
      role="group"
      tabIndex={0}
      aria-label={`${label}: ${points.length} samples, min ${minLabel}, max ${maxLabel}, latest ${formatSparkBound(latestSample.value, unit)}. Use left and right arrow keys to inspect samples, Enter to copy.`}
      onPointerMove={handlePointerMove}
      onPointerLeave={() => updateInspection(null)}
      onBlur={() => updateInspection(null)}
      onKeyDown={handleKeyDown}
      onClick={() => onSelectPoint?.(activeSample ?? latestSample)}
    >
      <svg aria-label={label} className="fm-footer-telemetry__spark" preserveAspectRatio="none" role="img" viewBox="0 0 100 30">
        <path className="fm-footer-telemetry__spark-grid" d="M0,8 L100,8 M0,16 L100,16 M0,24 L100,24" vectorEffect="non-scaling-stroke" />
        <path className="fm-footer-telemetry__spark-area" d={`${path} L100,30 L0,30 Z`} />
        <path className="fm-footer-telemetry__spark-line" d={path} vectorEffect="non-scaling-stroke" />
        {activeIndex !== null ? (
          <line
            className="fm-footer-telemetry__spark-crosshair"
            x1={displayCoord.x.toFixed(2)}
            x2={displayCoord.x.toFixed(2)}
            y1="1"
            y2="29"
            vectorEffect="non-scaling-stroke"
          />
        ) : null}
      </svg>
      <span
        className="fm-footer-telemetry__spark-dot"
        data-active={activeIndex !== null ? "true" : undefined}
        aria-hidden="true"
        style={{
          left: `${displayCoord.x.toFixed(2)}%`,
          top: `${((displayCoord.y / 30) * 100).toFixed(2)}%`,
        }}
      />
      {showBounds ? (
        <span className="fm-footer-telemetry__spark-bounds" aria-hidden="true">
          <span className="fm-footer-telemetry__spark-bound">{maxLabel}</span>
          <span className="fm-footer-telemetry__spark-bound">{minLabel}</span>
        </span>
      ) : null}
      {activeReading ? (
        <span
          className="fm-footer-telemetry__spark-readout"
          data-align={displayCoord.x > 65 ? "end" : "start"}
          aria-hidden="true"
        >
          {activeReading}
        </span>
      ) : null}
    </span>
  );
}

function DivergingBar({ value }: { value: number | null | undefined }) {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    return <span className="fm-footer-telemetry__diverge" aria-hidden="true" />;
  }
  const width = Math.min(1, Math.abs(value)) * 50;
  return (
    <span className="fm-footer-telemetry__diverge" aria-hidden="true">
      <span
        className="fm-footer-telemetry__diverge-fill"
        style={{ left: value >= 0 ? "50%" : `${50 - width}%`, width: `${width}%` }}
      />
    </span>
  );
}

function MagnitudeBar({ value }: { value: number | null | undefined }) {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    return <span className="fm-footer-telemetry__magnitude" aria-hidden="true" />;
  }
  const width = Math.min(1, Math.max(0, value)) * 100;
  return (
    <span className="fm-footer-telemetry__magnitude" aria-hidden="true">
      <span
        className="fm-footer-telemetry__magnitude-fill"
        style={{ width: `${width}%` }}
      />
    </span>
  );
}

type BoardCard = "run" | "magnetization" | "energy" | "convergence";

/** Telemetry overview cards and the metrics each one shows, in reading order. */
const BOARD_CARDS: ReadonlyArray<{ id: BoardCard; title: string; group: FooterTelemetryGroup; metricIds: readonly string[] }> = [
  { id: "run", title: "Run", group: "runtime", metricIds: ["stage-steps", "run-steps", "solver-progress", "step", "dt", "rate", "stage-rate", "active-solver", "sim-time", "active-runtime"] },
  { id: "magnetization", title: "Magnetization", group: "magnetization", metricIds: ["avg-mx", "avg-my", "avg-mz", "avg-m"] },
  { id: "energy", title: "Energy", group: "energy", metricIds: ["energy-exchange", "energy-demag", "energy-zeeman", "energy-anisotropy", "energy-dmi"] },
  { id: "convergence", title: "Convergence", group: "solver", metricIds: ["solver-error", "solver-max-error"] },
];

const AXIS_SYMBOLS: Record<string, ReactNode> = {
  "avg-mx": <>⟨m<sub>x</sub>⟩</>,
  "avg-my": <>⟨m<sub>y</sub>⟩</>,
  "avg-mz": <>⟨m<sub>z</sub>⟩</>,
  "avg-m": <>|⟨m⟩|</>,
};

function renderTelemetryMetricRow(
  metric: DisplayFooterMetric,
  group: FooterTelemetryGroup,
  clipboard: TelemetryClipboard,
) {
  const isEnergyBreakdown = group === "energy" && metric.id !== "energy-total";
  const isMagnetization = group === "magnetization";
  const displayValue = isEnergyBreakdown
    ? formatCompactEnergyValue(metric.value, metric.numeric)
    : isMagnetization
      ? normalizeSignedZeroDisplay(metric.value)
      : metric.value;
  const fullPrecision = formatFullPrecisionValue(metric.value, metric.numeric, metric.unit);
  const visual = metric.id === "avg-m"
    ? <MagnitudeBar value={metric.numeric} />
    : AXIS_SYMBOLS[metric.id]
      ? <DivergingBar value={metric.numeric} />
      : undefined;

  return (
    <TelemetryMetric
      key={metric.id}
      ariaLabel={metric.label}
      clipboard={clipboard}
      copyKey={`metric:${metric.id}`}
      detail={metric.detail}
      displayValue={displayValue}
      fullPrecision={fullPrecision}
      group={group}
      label={AXIS_SYMBOLS[metric.id] ? <span className="fm-footer-telemetry__symbol">{AXIS_SYMBOLS[metric.id]}</span> : metric.label}
      subdetail={metric.subdetail}
      unit={metric.unit}
      unpublished={metric.unpublished}
      value={metric.value}
      visual={visual}
    />
  );
}

function CardCopyButton({
  ariaLabel,
  clipboard,
  copyKey,
  copyLabel,
  copyText,
  tooltip,
}: {
  ariaLabel: string;
  clipboard: TelemetryClipboard;
  copyKey: string;
  copyLabel: string;
  copyText: string;
  tooltip: string;
}) {
  const isCopied = clipboard.copiedKey === copyKey;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          className="fm-footer-telemetry__icon-btn"
          data-copied={isCopied ? "true" : undefined}
          aria-label={ariaLabel}
          onClick={() => clipboard.copyValue(copyKey, copyText, copyLabel)}
        >
          {isCopied ? <Check size={12} aria-hidden="true" /> : <Clipboard size={12} aria-hidden="true" />}
        </button>
      </TooltipTrigger>
      <TooltipContent className="fm-footer-telemetry__tooltip" side="top" align="end">
        <span className="fm-footer-telemetry__tooltip-detail">
          {isCopied ? "Copied to clipboard" : tooltip}
        </span>
      </TooltipContent>
    </Tooltip>
  );
}

function TelemetryBoard({
  clipboard,
  history,
  metrics,
  stage,
  stepCounters,
}: {
  clipboard: TelemetryClipboard;
  history: TelemetryHistory;
  metrics: readonly FooterTelemetryMetric[];
  stage: FooterStageProgress | null;
  stepCounters: FooterStepCounters;
}) {
  const [inspectedTorque, setInspectedTorque] = useState<TelemetryHistoryPoint | null>(null);
  const [inspectedEnergy, setInspectedEnergy] = useState<TelemetryHistoryPoint | null>(null);

  const byId = new Map(metrics.map((metric) => [metric.id, metric]));
  const time = byId.get("time");
  const total = byId.get("energy-total");
  const torque = byId.get("max-torque");

  // Resolve live max torque: prefer direct status/live reading, fall back to latest
  // finite sample in the accepted scalar history so the header never shows "—"
  // while the convergence chart is populated.
  const latestHistoryTorque = useMemo(() => {
    for (let index = history.torque.length - 1; index >= 0; index -= 1) {
      const value = history.torque[index]!;
      if (Number.isFinite(value)) return value;
    }
    return null;
  }, [history.torque]);
  const liveTorqueNumeric =
    typeof torque?.numeric === "number" && Number.isFinite(torque.numeric)
      ? torque.numeric
      : latestHistoryTorque;
  const liveTorqueFromHistory =
    !(typeof torque?.numeric === "number" && Number.isFinite(torque.numeric)) &&
    latestHistoryTorque !== null;
  const activeHeaderTorque = inspectedTorque?.value ?? liveTorqueNumeric;

  const mx = byId.get("avg-mx");
  const my = byId.get("avg-my");
  const mz = byId.get("avg-mz");
  const mMag = byId.get("avg-m");
  const magnetizationVectorCopy =
    typeof mx?.numeric === "number" &&
    typeof my?.numeric === "number" &&
    typeof mz?.numeric === "number"
      ? [
          `mx=${formatFullPrecisionValue(mx.value, mx.numeric)}`,
          `my=${formatFullPrecisionValue(my.value, my.numeric)}`,
          `mz=${formatFullPrecisionValue(mz.value, mz.numeric)}`,
          ...(typeof mMag?.numeric === "number"
            ? [`|m|=${formatFullPrecisionValue(mMag.value, mMag.numeric)}`]
            : []),
        ].join(", ")
      : null;

  const energyIds = ["energy-exchange", "energy-demag", "energy-zeeman", "energy-anisotropy", "energy-dmi"] as const;
  const energyCopyLines = [
    ...(total && total.value !== "—"
      ? [`Total=${formatFullPrecisionValue(total.value, total.numeric, "J")}`]
      : []),
    ...energyIds.flatMap((id) => {
      const item = byId.get(id);
      return item && item.value !== "—"
        ? [`${item.label}=${formatFullPrecisionValue(item.value, item.numeric, "J")}`]
        : [];
    }),
  ];
  const energyCopyText = energyCopyLines.length > 0 ? energyCopyLines.join(", ") : null;

  const visibleCards = BOARD_CARDS.filter((card) => {
    if (card.id === "run") return true;
    if (card.id === "magnetization") return card.metricIds.some((id) => byId.has(id));
    if (card.id === "energy") return Boolean(total) || card.metricIds.some((id) => byId.has(id));
    if (card.id === "convergence") {
      return Boolean(torque) || history.torque.length > 0 || card.metricIds.some((id) => byId.has(id));
    }
    return true;
  });

  return (
    <div
      role="group"
      className="fm-footer-telemetry__metrics-grid"
      data-card-count={String(visibleCards.length)}
      aria-label="Simulation metrics"
    >
      {visibleCards.map((card) => {
        const rows: DisplayFooterMetric[] = card.id === "run"
          ? selectRunCardMetrics(byId, stage, stepCounters)
          : card.metricIds.flatMap((id) => {
              const metric = byId.get(id);
              return metric ? [metric] : [];
            });
        const cardStyle = {
          "--fm-telemetry-rows": Math.max(rows.length, 1),
        } as CSSProperties;

        const heroTimeCopyText = time && time.value !== "—"
          ? time.numeric !== null && time.numeric !== undefined
            ? `${time.value}${time.unit ? ` ${time.unit}` : ""} (${formatFullPrecisionValue(time.value, time.numeric, "s")})`
            : `${time.value}${time.unit ? ` ${time.unit}` : ""}`
          : null;

        const displayedEnergyTotal = inspectedEnergy
          ? formatCompactEnergyValue(formatFullPrecisionValue("—", inspectedEnergy.value), inspectedEnergy.value)
          : total?.numeric === 0
            ? "0"
            : total?.value ?? "—";
        const energyTotalFullPrecision = inspectedEnergy
          ? formatFullPrecisionValue("—", inspectedEnergy.value, "J")
          : total && total.value !== "—"
            ? formatFullPrecisionValue(total.value, total.numeric, "J")
            : null;

        return (
          <section
            aria-label={`${card.title} metrics`}
            className="fm-footer-telemetry__group"
            data-card={card.id}
            data-group={card.group}
            key={card.id}
            style={cardStyle}
          >
            <header className="fm-footer-telemetry__group-head">
              <h3 className="fm-footer-telemetry__group-title">{card.title}</h3>
              {card.id === "run" ? (
                <span className="fm-footer-telemetry__stage-badge" data-idle={stage?.active ? undefined : "true"}>
                  {stage?.badgeLabel ?? "No active run"}
                </span>
              ) : null}
              {card.id === "magnetization" ? (
                <span className="fm-footer-telemetry__group-actions">
                  <span className="fm-footer-telemetry__group-aside fm-footer-telemetry__group-aside--hint">mean over magnets</span>
                  {magnetizationVectorCopy ? (
                    <CardCopyButton
                      ariaLabel="Copy full-precision magnetization vector"
                      clipboard={clipboard}
                      copyKey="card:magnetization-vector"
                      copyLabel="Magnetization vector"
                      copyText={magnetizationVectorCopy}
                      tooltip={`Copy ⟨m⟩ vector (${magnetizationVectorCopy})`}
                    />
                  ) : null}
                </span>
              ) : null}
              {card.id === "energy" ? (
                <span className="fm-footer-telemetry__group-actions">
                  <span className="fm-footer-telemetry__group-aside">total, J</span>
                  {energyCopyText ? (
                    <CardCopyButton
                      ariaLabel="Copy full-precision energy breakdown"
                      clipboard={clipboard}
                      copyKey="card:energy-breakdown"
                      copyLabel="Energy breakdown"
                      copyText={energyCopyText}
                      tooltip="Copy full-precision energy terms"
                    />
                  ) : null}
                </span>
              ) : null}
              {card.id === "convergence" ? (
                activeHeaderTorque !== null ? (
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <button
                        type="button"
                        className="fm-footer-telemetry__group-aside fm-footer-telemetry__group-aside--value fm-footer-telemetry__copy-pill"
                        data-copied={clipboard.copiedKey === "card:max-torque" ? "true" : undefined}
                        data-inspecting={inspectedTorque ? "true" : undefined}
                        aria-label={`Max torque: ${formatTorqueT(activeHeaderTorque)}. Copy value`}
                        onClick={() =>
                          clipboard.copyValue(
                            "card:max-torque",
                            formatFullPrecisionValue(formatTorqueT(activeHeaderTorque), activeHeaderTorque, "T"),
                            "Max torque",
                          )
                        }
                      >
                        <span>{formatCompactTorqueValue(activeHeaderTorque)}</span>
                        {clipboard.copiedKey === "card:max-torque" ? (
                          <Check size={11} aria-hidden="true" />
                        ) : null}
                      </button>
                    </TooltipTrigger>
                    <TooltipContent className="fm-footer-telemetry__tooltip" data-group="solver" side="top" align="end">
                      <span className="fm-footer-telemetry__tooltip-head">
                        <span className="fm-footer-telemetry__tooltip-label">
                          {inspectedTorque
                            ? `Sample${inspectedTorque.step !== null ? ` #${FOOTER_INTEGER_FORMAT.format(inspectedTorque.step)}` : ""}`
                            : "Max Torque"}
                        </span>
                        <span className="fm-footer-telemetry__tooltip-group">Convergence</span>
                      </span>
                      <span className="fm-footer-telemetry__tooltip-value">
                        {formatTorquePairFromTesla(activeHeaderTorque)}
                      </span>
                      <span className="fm-footer-telemetry__tooltip-detail">
                        {liveTorqueFromHistory ? "Latest accepted scalar history sample" : torque?.detail ?? "Peak torque load"}
                      </span>
                      {torque?.subdetail ? (
                        <span className="fm-footer-telemetry__tooltip-detail">{torque.subdetail}</span>
                      ) : null}
                      <span className="fm-footer-telemetry__tooltip-hint">
                        {clipboard.copiedKey === "card:max-torque" ? "Copied to clipboard" : "Click to copy full precision"}
                      </span>
                    </TooltipContent>
                  </Tooltip>
                ) : (
                  <span className="fm-footer-telemetry__group-aside" title={torque?.detail}>—</span>
                )
              ) : null}
            </header>

            {card.id === "run" && time ? (
              <Tooltip>
                <TooltipTrigger asChild>
                  <button
                    type="button"
                    className="fm-footer-telemetry__hero"
                    data-copyable={heroTimeCopyText ? "true" : "false"}
                    data-copied={clipboard.copiedKey === "card:hero-time" ? "true" : undefined}
                    aria-label={heroTimeCopyText ? `${time.label}: ${heroTimeCopyText}. Copy value` : `${time.label}: ${time.value}`}
                    onClick={() => {
                      if (heroTimeCopyText) {
                        clipboard.copyValue("card:hero-time", heroTimeCopyText, time.label);
                      }
                    }}
                  >
                    <span className="fm-footer-telemetry__hero-value">{time.value}</span>
                    <span className="fm-footer-telemetry__hero-unit">
                      {time.unit ? `${time.unit} ` : ""}{time.label.toLowerCase()}
                    </span>
                    {clipboard.copiedKey === "card:hero-time" ? (
                      <Check className="fm-footer-telemetry__metric-copied" size={12} aria-hidden="true" />
                    ) : null}
                  </button>
                </TooltipTrigger>
                <TooltipContent className="fm-footer-telemetry__tooltip" data-group="runtime" side="top" align="start">
                  <span className="fm-footer-telemetry__tooltip-head">
                    <span className="fm-footer-telemetry__tooltip-label">{time.label}</span>
                    <span className="fm-footer-telemetry__tooltip-group">Runtime</span>
                  </span>
                  <span className="fm-footer-telemetry__tooltip-value">
                    {heroTimeCopyText ?? time.value}
                  </span>
                  <span className="fm-footer-telemetry__tooltip-detail">{time.detail}</span>
                  {time.subdetail ? (
                    <span className="fm-footer-telemetry__tooltip-detail">{time.subdetail}</span>
                  ) : null}
                  {heroTimeCopyText ? (
                    <span className="fm-footer-telemetry__tooltip-hint">
                      {clipboard.copiedKey === "card:hero-time" ? "Copied to clipboard" : "Click to copy"}
                    </span>
                  ) : null}
                </TooltipContent>
              </Tooltip>
            ) : null}

            {card.id === "run" ? (
              <div className="fm-footer-telemetry__stage-progress" data-idle={stage?.percent == null ? "true" : undefined}>
                {stage?.active ? (
                  <>
                    <Progress
                      aria-label={`Stage ${stage.index} of ${stage.total} progress`}
                      className="fm-footer-telemetry__stage-bar"
                      value={stage.percent}
                    />
                    <span className="fm-footer-telemetry__stage-label">
                      {stage.percent !== null
                        ? `${stage.label ? `${stage.label} · ` : ""}${Math.round(stage.percent)}%`
                        : `${stage.label ?? "Active stage"} · progress not published`}
                    </span>
                  </>
                ) : (
                  <span className="fm-footer-telemetry__stage-label">
                    {stage?.handoffLabel ?? (stage?.runActive ? "Stage transition in progress" : "Starts when Compute runs")}
                  </span>
                )}
              </div>
            ) : null}

            {card.id === "energy" ? (
              <div className="fm-footer-telemetry__energy">
                <div className="fm-footer-telemetry__energy-total">
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <button
                        type="button"
                        className="fm-footer-telemetry__energy-value-btn"
                        data-copyable={energyTotalFullPrecision ? "true" : "false"}
                        data-copied={clipboard.copiedKey === "card:energy-total" ? "true" : undefined}
                        aria-label={energyTotalFullPrecision ? `Total energy: ${energyTotalFullPrecision}. Copy value` : "Total energy: unavailable"}
                        onClick={() => {
                          if (energyTotalFullPrecision) {
                            clipboard.copyValue("card:energy-total", energyTotalFullPrecision, "Total energy");
                          }
                        }}
                      >
                        <span className="fm-footer-telemetry__energy-value">{displayedEnergyTotal}</span>
                        {displayedEnergyTotal !== "—" ? (
                          <span className="fm-footer-telemetry__metric-unit">J</span>
                        ) : null}
                        {clipboard.copiedKey === "card:energy-total" ? (
                          <Check className="fm-footer-telemetry__metric-copied" size={11} aria-hidden="true" />
                        ) : null}
                      </button>
                    </TooltipTrigger>
                    <TooltipContent className="fm-footer-telemetry__tooltip" data-group="energy" side="top" align="start">
                      <span className="fm-footer-telemetry__tooltip-head">
                        <span className="fm-footer-telemetry__tooltip-label">
                          {inspectedEnergy
                            ? `Total energy${inspectedEnergy.step !== null ? ` · #${FOOTER_INTEGER_FORMAT.format(inspectedEnergy.step)}` : ""}`
                            : "Total energy"}
                        </span>
                        <span className="fm-footer-telemetry__tooltip-group">Energy</span>
                      </span>
                      <span className="fm-footer-telemetry__tooltip-value">
                        {energyTotalFullPrecision ?? "—"}
                      </span>
                      {total?.subdetail ? (
                        <span className="fm-footer-telemetry__tooltip-detail">{total.subdetail}</span>
                      ) : null}
                      {energyTotalFullPrecision ? (
                        <span className="fm-footer-telemetry__tooltip-hint">
                          {clipboard.copiedKey === "card:energy-total" ? "Copied to clipboard" : "Click to copy full precision"}
                        </span>
                      ) : null}
                    </TooltipContent>
                  </Tooltip>
                  <TelemetrySparkline
                    label="Total energy"
                    pointsMeta={history.energyPoints}
                    showBounds
                    unit="J"
                    values={history.energy}
                    onInspectChange={setInspectedEnergy}
                    onSelectPoint={(sample) =>
                      clipboard.copyValue(
                        "spark:energy",
                        formatFullPrecisionValue("—", sample.value, "J"),
                        "Total energy sample",
                      )
                    }
                  />
                  <span className="fm-footer-telemetry__caption">E<sub>total</sub>, this run</span>
                </div>
                <div className="fm-footer-telemetry__rows fm-footer-telemetry__energy-rows">
                  {rows.map((metric) => renderTelemetryMetricRow(metric, card.group, clipboard))}
                </div>
              </div>
            ) : card.id === "convergence" ? (
              <>
                <TelemetrySparkline
                  label="Max torque"
                  log
                  pointsMeta={history.torquePoints}
                  showBounds
                  unit="T"
                  values={history.torque}
                  onInspectChange={setInspectedTorque}
                  onSelectPoint={(sample) =>
                    clipboard.copyValue(
                      "spark:torque",
                      formatFullPrecisionValue(formatTorqueT(sample.value), sample.value, "T"),
                      "Max torque sample",
                    )
                  }
                />
                <span className="fm-footer-telemetry__caption fm-footer-telemetry__caption--split">
                  <span>max |m × H<sub>eff</sub>|</span>
                  <span>log scale, this run</span>
                </span>
                {rows.length > 0 ? (
                  <div className="fm-footer-telemetry__rows">
                    {rows.map((metric) => renderTelemetryMetricRow(metric, card.group, clipboard))}
                  </div>
                ) : null}
              </>
            ) : (
              <div className="fm-footer-telemetry__rows" data-columns={card.id === "run" && rows.length > 5 ? 2 : 1}>
                {rows.map((metric) => renderTelemetryMetricRow(metric, card.group, clipboard))}
              </div>
            )}
          </section>
        );
      })}
    </div>
  );
}

function statusPillTone(state: string): "neutral" | "accent" | "success" | "warning" | "danger" {
  const normalized = state.trim().toLowerCase();
  if (normalized === "running" || normalized === "active") return "accent";
  if (normalized === "completed") return "success";
  if (normalized === "failed" || normalized === "error") return "danger";
  if (normalized === "paused" || normalized === "cancelled" || normalized === "canceled") return "warning";
  return "neutral";
}

function AntennaTelemetryBoard({
  clipboard,
  eta,
  metrics,
  progress,
  statusDetail,
  statusState,
}: {
  clipboard: TelemetryClipboard;
  eta: AntennaFieldEta;
  metrics: readonly FooterTelemetryMetric[];
  progress: FooterAntennaProgress | null;
  statusDetail: string;
  statusState: string;
}) {
  const byId = new Map(metrics.map((metric) => [metric.id, metric]));
  const stateM = byId.get("antenna-state");
  const phaseM = byId.get("antenna-phase");
  const targetsM = byId.get("antenna-targets");
  const sourceM = byId.get("antenna-source");
  const elapsedM = byId.get("antenna-elapsed");
  const resultsM = byId.get("antenna-results");
  const summaryCopy = metrics.map((metric) => `${metric.label}: ${metric.value}`).join(" · ");

  return (
    <div
      role="group"
      className="fm-footer-telemetry__metrics-grid fm-footer-telemetry__metrics-grid--compact"
      data-card-count="3"
      aria-label="Antenna simulation metrics"
    >
      <section
        aria-label="Antenna solve metrics"
        className="fm-footer-telemetry__group"
        data-card="antenna-solve"
        data-group="runtime"
        style={{ "--fm-telemetry-rows": 2 } as CSSProperties}
      >
        <header className="fm-footer-telemetry__group-head">
          <h3 className="fm-footer-telemetry__group-title">Antenna solve</h3>
          <span className="fm-footer-telemetry__pill" data-tone={statusPillTone(statusState)}>
            <Radio size={11} aria-hidden="true" />
            {stateM?.value ?? statusState}
          </span>
        </header>
        <div className="fm-footer-telemetry__subview-hero" title={phaseM?.detail}>
          {phaseM?.value ?? "Progress not reported"}
        </div>
        {progress ? <AntennaFieldProgressStrip progress={progress} eta={eta} /> : null}
        <div className="fm-footer-telemetry__rows">
          {stateM ? renderTelemetryMetricRow(stateM, "runtime", clipboard) : null}
          {phaseM ? renderTelemetryMetricRow(phaseM, "runtime", clipboard) : null}
        </div>
      </section>

      <section
        aria-label="Field workload metrics"
        className="fm-footer-telemetry__group"
        data-card="antenna-workload"
        data-group="solver"
        style={{ "--fm-telemetry-rows": 3 } as CSSProperties}
      >
        <header className="fm-footer-telemetry__group-head">
          <h3 className="fm-footer-telemetry__group-title">Field workload</h3>
          <CardCopyButton
            ariaLabel="Copy antenna telemetry summary"
            clipboard={clipboard}
            copyKey="card:antenna-summary"
            copyLabel="Antenna summary"
            copyText={summaryCopy}
            tooltip="Copy antenna telemetry summary"
          />
        </header>
        <div className="fm-footer-telemetry__rows">
          {targetsM ? renderTelemetryMetricRow(targetsM, "solver", clipboard) : null}
          {sourceM ? renderTelemetryMetricRow(sourceM, "solver", clipboard) : null}
          {elapsedM ? renderTelemetryMetricRow(elapsedM, "solver", clipboard) : null}
        </div>
      </section>

      <section
        aria-label="Publication metrics"
        className="fm-footer-telemetry__group"
        data-card="antenna-publication"
        data-group="energy"
        style={{ "--fm-telemetry-rows": 2 } as CSSProperties}
      >
        <header className="fm-footer-telemetry__group-head">
          <h3 className="fm-footer-telemetry__group-title">Publication</h3>
        </header>
        <div className="fm-footer-telemetry__rows">
          {resultsM ? renderTelemetryMetricRow(resultsM, "energy", clipboard) : null}
        </div>
        {statusDetail ? (
          <p className="fm-footer-telemetry__subview-note">{statusDetail}</p>
        ) : null}
      </section>
    </div>
  );
}

function EigensolveTelemetryBoard({
  clipboard,
  frequencyDomainProgress,
  metrics,
  statusDetail,
  statusState,
}: {
  clipboard: TelemetryClipboard;
  frequencyDomainProgress: FooterFrequencyDomainProgress | null;
  metrics: readonly FooterTelemetryMetric[];
  statusDetail: string;
  statusState: string;
}) {
  const byId = new Map(metrics.map((metric) => [metric.id, metric]));
  const stateM = byId.get("eigensolve-state");
  const stageM = byId.get("eigensolve-stage");
  const phaseM = byId.get("eigensolve-phase");
  const modesM = byId.get("eigensolve-modes");
  const workloadM = byId.get("eigensolve-workload");
  const progressM = byId.get("eigensolve-progress");
  const solverM = byId.get("eigensolve-solver");
  const residualM = byId.get("eigensolve-residual");
  const elapsedM = byId.get("eigensolve-elapsed");
  const resultsM = byId.get("eigensolve-results");
  const summaryCopy = metrics
    .filter((metric) => metric.id !== "eigensolve-stage")
    .map((metric) => `${metric.label}: ${metric.value}`)
    .join(" · ");

  return (
    <div
      role="group"
      className="fm-footer-telemetry__metrics-grid fm-footer-telemetry__metrics-grid--compact"
      data-card-count="3"
      aria-label="Eigensolve simulation metrics"
    >
      <section
        aria-label="Modal solve progress"
        className="fm-footer-telemetry__group"
        data-card="eigensolve-progress"
        data-group="runtime"
        style={{ "--fm-telemetry-rows": 2 } as CSSProperties}
      >
        <header className="fm-footer-telemetry__group-head">
          <h3 className="fm-footer-telemetry__group-title">{stageM?.value ?? "Eigensolve"}</h3>
          <span className="fm-footer-telemetry__pill" data-tone={statusPillTone(statusState)}>
            <Sigma size={11} aria-hidden="true" />
            {stateM?.value ?? statusState}
          </span>
        </header>
        <div
          className="fm-footer-telemetry__subview-hero"
          title={phaseM?.detail ?? progressM?.detail}
        >
          {phaseM?.value ?? progressM?.value ?? "—"}
        </div>
        {frequencyDomainProgress ? (
          <FrequencyDomainProgressStrip progress={frequencyDomainProgress} />
        ) : null}
        <div className="fm-footer-telemetry__rows">
          {modesM ? renderTelemetryMetricRow(modesM, "runtime", clipboard) : null}
          {workloadM ? renderTelemetryMetricRow(workloadM, "runtime", clipboard) : null}
        </div>
      </section>

      <section
        aria-label="Modal solver metrics"
        className="fm-footer-telemetry__group"
        data-card="eigensolve-solver"
        data-group="solver"
        style={{ "--fm-telemetry-rows": 3 } as CSSProperties}
      >
        <header className="fm-footer-telemetry__group-head">
          <h3 className="fm-footer-telemetry__group-title">Solver &amp; convergence</h3>
          <CardCopyButton
            ariaLabel="Copy eigensolve telemetry summary"
            clipboard={clipboard}
            copyKey="card:eigensolve-summary"
            copyLabel="Eigensolve summary"
            copyText={summaryCopy}
            tooltip="Copy eigensolve telemetry summary"
          />
        </header>
        <div className="fm-footer-telemetry__rows">
          {solverM ? renderTelemetryMetricRow(solverM, "solver", clipboard) : null}
          {progressM ? renderTelemetryMetricRow(progressM, "solver", clipboard) : null}
          {residualM ? renderTelemetryMetricRow(residualM, "solver", clipboard) : null}
        </div>
      </section>

      <section
        aria-label="Timing and publication metrics"
        className="fm-footer-telemetry__group"
        data-card="eigensolve-publication"
        data-group="magnetization"
        style={{ "--fm-telemetry-rows": 2 } as CSSProperties}
      >
        <header className="fm-footer-telemetry__group-head">
          <h3 className="fm-footer-telemetry__group-title">Timing &amp; output</h3>
        </header>
        <div className="fm-footer-telemetry__rows">
          {elapsedM ? renderTelemetryMetricRow(elapsedM, "magnetization", clipboard) : null}
          {resultsM ? renderTelemetryMetricRow(resultsM, "magnetization", clipboard) : null}
        </div>
        {statusDetail ? (
          <p className="fm-footer-telemetry__subview-note">{statusDetail}</p>
        ) : null}
      </section>
    </div>
  );
}

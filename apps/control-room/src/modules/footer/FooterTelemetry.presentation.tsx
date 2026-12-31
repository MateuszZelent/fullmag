import { type FooterTelemetryStatus, type FooterScalarAttemptReference, normalizeFooterStageMethod, resolveFooterSolverStatus, resolveFooterAntennaStage, resolveFooterEigensolveStage, resolveFooterLastCompletedStageMethod, resolveFooterMeanTimestep, resolveFooterScalarResourceSample, resolveFooterAcceptedMagnetizationFallback, resolveFooterActiveStageMethod, resolveFooterRuntimeRelaxationAlgorithm, scalarSampleNumber, isFooterLlgRuntimeStageMethod, scalarSampleMagnetization, type FooterAntennaStage, type FooterEigensolveStage, validStageTimestamp, type FooterRelaxationAlgorithm } from "./FooterTelemetry.model";
import type { FrequencyDomainSweepProgressResource, ObjectMetricsResource, RunPerformanceResource, ScalarWindowResource, SolverStatusResource, StageExecutionResource } from "@/kernel/api/apiTypes";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";
import { formatRuntimeStateLabel, formatRuntimeUserSolvePhaseLabel, isRuntimeStateActive, isRuntimeStateWaitingForCompute, resolveEffectiveRuntimeState, type RuntimeUserSolvePhase } from "@/kernel/runtime/runtimeStateDisplay";
import { footerPerformanceMatchesScalarSeries, footerPerformanceStageMatches, resolveFooterPerformanceClock, resolveFooterPerformanceRate, resolveFooterPerformanceStep, type FooterPerformanceStageReference } from "./footerPerformanceProgress";
import { Clock3, Gauge, Hash, Magnet, Radio, Sigma, Zap } from "lucide-react";
import { formatTorqueT } from "@/shared/domain/physics/torqueUnits";
import type { ReactNode } from "react";
import type { KernelEventMap } from "@/kernel/events/eventTypes";

// UI display locale only. Scientific values and exports keep their existing
// invariant serialization and are not routed through this formatter.
const UI_NUMBER_LOCALE = "en-US";

const INTEGER_FORMAT = new Intl.NumberFormat(UI_NUMBER_LOCALE, {
  maximumFractionDigits: 0,
});

const COMPACT_DECIMAL_FORMAT = new Intl.NumberFormat(UI_NUMBER_LOCALE, {
  maximumFractionDigits: 6,
});

const TERMINAL_FOOTER_SOLVER_STATES = new Set([
  "completed",
  "failed",
  "stopped",
  "cancelled",
  "canceled",
  "error",
]);

export type FooterLiveScalarSample = KernelEventMap["telemetry:scalar-sample"];

export const STAGE_PROGRESS_NOT_PUBLISHED_LABEL =
  "Stage progress not published by this runtime";

export type FooterTelemetryMetric = {
  detail: string;
  icon: ReactNode;
  id: string;
  label: string;
  subdetail: string;
  unit?: string;
  value: string;
  /** Finite reading behind `value`, for bars and history sparklines. */
  numeric?: number | null;
};

export function buildFooterTelemetryModel(
  status: FooterTelemetryStatus | null | undefined,
  objectMetrics: ObjectMetricsResource | null | undefined,
  solverStatus?: SolverStatusResource | null,
  liveSample?: FooterLiveScalarSample | null,
  stageExecution?: StageExecutionResource | null,
  responseProgress?: FrequencyDomainSweepProgressResource | null,
  responseSweep?: unknown,
  scalarWindow?: ScalarWindowResource | null,
  runtimePhase?: {
    magneticModelPresent?: boolean | null;
    performance?: RunPerformanceResource | null;
    performanceStatus?: ResourceResult<RunPerformanceResource>["status"];
    performanceRefreshFailed?: boolean;
    currentRunStatus?: string | null;
    acceptedScalarWindow?: ScalarWindowResource | null;
    scalarHistory?: ScalarWindowResource | null;
    runtimeIntegrator?: string | null;
    stageProgressAvailable?: boolean;
    stageReference?: FooterPerformanceStageReference | null;
    nowMs?: number | null;
    stageExecutionUnpublished?: boolean;
    stageHandoff?: boolean;
    telemetryView?: "overview" | "antenna" | "eigensolve";
    userSolvePhase?: RuntimeUserSolvePhase | null;
  },
) {
  if (!status) return {
    awaitingCompute: false,
    antennaProgress: null,
    frequencyDomainProgress: null,
    stageProgressNotice: null,
    metrics: [] as FooterTelemetryMetric[],
    onlineDetail: "No current session telemetry",
    onlineTitle: "Local / Standby",
    statusDetail: "Waiting for current session telemetry",
    statusState: "unknown",
    statusTitle: "System Status: No live telemetry",
  };

  const antennaStage = resolveFooterAntennaStage(status, stageExecution);
  if (antennaStage && runtimePhase?.telemetryView !== "eigensolve") {
    return buildAntennaSolveTelemetry(antennaStage, runtimePhase?.nowMs ?? null);
  }

  const eigensolveStage = resolveFooterEigensolveStage(status, stageExecution);
  if (runtimePhase?.telemetryView === "eigensolve" && eigensolveStage) {
    const frequencyDomainProgress = buildFrequencyDomainProgress({
      responseProgress,
      responseSweep,
      solverStageKind: eigensolveStage.kind,
      stageExecution,
      stageRecord: eigensolveStage.record,
    });
    return buildEigensolveTelemetry(
      eigensolveStage,
      frequencyDomainProgress,
      runtimePhase?.nowMs ?? null,
      status.run?.resolved_device ?? null,
    );
  }

  const stageHandoff = runtimePhase?.stageHandoff === true;
  const stageExecutionMatchesRun = Boolean(
    stageExecution &&
      status.run?.run_id &&
      (!stageExecution.run_id || stageExecution.run_id === status.run.run_id),
  );
  const hasCompletedStageWithoutActiveStage =
    stageExecutionMatchesRun &&
    !isRuntimeStateActive(status.solver.state) &&
    !isRuntimeStateActive(stageExecution?.runtime_state) &&
    Array.isArray(stageExecution?.stages) &&
    stageExecution.stages.some((stage) => isTerminalFooterSolverState(stage.status)) &&
    !stageExecution.stages.some((stage) => isRuntimeStateActive(stage.status));
  const completedRun = !stageHandoff && (
    isTerminalFooterSolverState(status.solver.state) ||
    isTerminalFooterSolverState(runtimePhase?.currentRunStatus) ||
    isTerminalFooterSolverState(stageExecution?.runtime_state) ||
    hasCompletedStageWithoutActiveStage
  );
  const liveSampleForStatus = stageHandoff
    ? null
    : resolveLiveSampleForStatus(status, liveSample, completedRun);
  const resourceSample = stageHandoff
    ? null
    : resolveFooterScalarResourceSample(status, scalarWindow);
  const performanceForTelemetry = stageHandoff ? null : runtimePhase?.performance;
  const scalarSample = !resourceSample ||
      (completedRun && resourceSample.row.step !== status.run?.solver_steps) ||
      (liveSampleForStatus && typeof liveSampleForStatus.revision === "number" &&
        resourceSample.revision <= liveSampleForStatus.revision)
    ? liveSampleForStatus
    : resourceSample;
  const liveRow = scalarSample?.row ?? null;
  const runSolverStatus = resolveFooterSolverStatus(status, solverStatus);
  const stageReference = runtimePhase?.stageReference ?? undefined;
  const performanceClock = resolveFooterPerformanceClock(
    status.run?.run_id, performanceForTelemetry, stageReference, resourceSample?.series,
  );
  const observedSolverStep = resolveFooterPerformanceStep(
    status.run?.run_id, performanceForTelemetry, stageReference, resourceSample?.series,
  );
  const performanceMatchesStage = footerPerformanceStageMatches(
    runtimePhase?.performance, stageReference,
  ) && footerPerformanceMatchesScalarSeries(
    runtimePhase?.performance, resourceSample?.series,
  );
  const performanceAttempt = observedSolverStep === null
    ? null
    : performanceAttemptReference(performanceForTelemetry);
  const userSolvePhase = runtimePhase?.userSolvePhase ?? null;
  const runtimeState = stageHandoff && !userSolvePhase
    ? "running"
    : resolveEffectiveRuntimeState({
        detailedRuntimeState: runSolverStatus?.runtime_state,
        sessionSolverState: status?.solver?.state,
      }) ?? "unknown";
  const runtimeStateLabel = userSolvePhase && userSolvePhase !== "awaiting_user_solve"
    ? formatRuntimeUserSolvePhaseLabel(userSolvePhase)
    : formatRuntimeStateLabel(runtimeState);
  const activeStageMethod = resolveFooterActiveStageMethod(status, stageExecution);
  const runtimeRelaxationAlgorithm = resolveFooterRuntimeRelaxationAlgorithm(
    status,
    runSolverStatus,
    stageExecution,
  );
  const runtimeSolverDescription = describeFooterSolverAlgorithm(
    runtimeRelaxationAlgorithm,
    runSolverStatus?.integrator?.trim() || runtimePhase?.runtimeIntegrator,
    activeStageMethod,
  );
  const activeSolverExecution = Boolean(status.run?.run_id) &&
    (isRuntimeStateActive(runtimeState) || activeStageMethod !== null);
  const callbackClock = performanceClock ? {
    time: performanceClock.timeSeconds,
    step: performanceClock.stepIndex,
    source: `Solver update · step ${formatInteger(performanceClock.stepIndex)} · Attempt ${performanceClock.attemptId}${performanceFreshness(runtimePhase)}`,
  } : null;
  const scalarClock = {
    time: scalarSampleNumber(liveRow, "time"),
    step: scalarSampleNumber(liveRow, "step"),
    source: scalarResourceTimeSource(resourceSample, scalarSample === resourceSample),
  };
  const solverClock = {
    time: finiteOrNull(runSolverStatus?.sim_time_seconds),
    step: runSolverStatus?.step_index ?? null,
    source: "Source: solver status",
  };
  const runClock = {
    time: finiteOrNull(status.run?.solver_time),
    step: status.run?.solver_steps ?? null,
    source: "Current run status",
  };
  const clocks = completedRun
    ? [callbackClock, runClock, solverClock, scalarClock]
    : [callbackClock, scalarClock, solverClock, runClock];
  const directMinimizer = runtimeRelaxationAlgorithm !== null && runtimeRelaxationAlgorithm !== "llg_overdamped";
  // Single-stage integrators share step indexes across these physical clocks.
  const compareClockSteps = !completedRun && !directMinimizer && status.run?.stage_count === 1;
  const physicalClock = stageHandoff
    ? { ...runClock, source: "Run physical time · stage handoff" }
    : clocks.reduce<typeof runClock | null>((latest, clock) => {
        if (clock === null || clock.time === null || clock.time < 0) return latest;
        if (!latest) return clock;
        if (compareClockSteps && clock.step !== null && Number.isSafeInteger(clock.step) &&
            clock.step > (latest.step ?? -1)) return clock;
        return latest;
      }, null);
  const simTimeSeconds = physicalClock?.time ?? null;
  const currentStageIsLlg = isFooterLlgRuntimeStageMethod(activeStageMethod);
  const pseudoTimeSeconds = stageHandoff || currentStageIsLlg
    ? null
    : scalarSampleNumber(liveRow, "pseudo_time_s") ??
      runSolverStatus?.pseudo_time_seconds ??
      null;
  const activeRuntimeSeconds =
    scalarSampleNumber(liveRow, "active_runtime_s") ??
    objectNumber(runSolverStatus, "active_runtime_seconds") ??
    null;
  const usesPseudoTime = !stageHandoff && directMinimizer && pseudoTimeSeconds !== null;
  const directMinimizerWithoutPseudoTime = !stageHandoff && directMinimizer && !usesPseudoTime;
  const primaryTimeSeconds = usesPseudoTime
    ? pseudoTimeSeconds
    : directMinimizerWithoutPseudoTime
      ? null
      : simTimeSeconds;
  const totalSteps = stageHandoff
    ? status.run?.solver_steps ?? status.metrics.total_steps
    : (completedRun
        ? status.run?.solver_steps ??
          runSolverStatus?.step_index ??
          status.metrics.total_steps
        : scalarSampleNumber(liveRow, "step") ??
          runSolverStatus?.step_index ??
          status.run?.solver_steps ??
          status.metrics.total_steps) ?? null;
  const measuredRate = resolveFooterPerformanceRate(
    status.run?.run_id,
    performanceForTelemetry,
    resourceSample?.series,
    stageReference,
  );
  const stepsPerSecond = status.metrics.steps_per_second;
  const maxTorqueT =
    scalarSampleNumber(liveRow, "max_torque_T") ??
    runSolverStatus?.max_torque_T ??
    status?.solver?.max_torque_T;
  const reportedDt = stageHandoff || usesPseudoTime
    ? null
    : performanceClock?.dtSeconds ??
      scalarSampleNumber(liveRow, "solver_dt") ??
      scalarSampleNumber(liveRow, "dt") ??
      runSolverStatus?.dt_seconds ??
      status?.solver?.dt;
  const activeClockSeconds = usesPseudoTime
    ? pseudoTimeSeconds
    : performanceClock?.timeSeconds ?? scalarSampleNumber(liveRow, "time") ?? simTimeSeconds;
  const matchedSolverDtIsAuthoritative = !usesPseudoTime &&
    performanceClock !== null &&
    reportedDt === performanceClock.dtSeconds;
  const zeroDtIsUnpublished = !matchedSolverDtIsAuthoritative &&
    reportedDt === 0 &&
    typeof activeClockSeconds === "number" && activeClockSeconds > 0;
  const dt = typeof reportedDt === "number" && Number.isFinite(reportedDt) &&
      (reportedDt > 0 || (reportedDt === 0 && !zeroDtIsUnpublished))
    ? reportedDt
    : null;
  const scalarAttempt = scalarSample === resourceSample ? resourceSample?.series ?? null : null;
  const expectedScalarAttempt = performanceAttempt ?? undefined;
  const expectedStageId = stageReference?.stageId ?? null;
  const meanTimestep = directMinimizerWithoutPseudoTime
    ? null
    : resolveFooterMeanTimestep(
        status,
        runtimePhase?.scalarHistory,
        usesPseudoTime ? "pseudo_time_s" : "time",
        expectedScalarAttempt,
        expectedStageId,
      );
  const scalarSampleMatchesPerformance = !performanceAttempt || Boolean(scalarAttempt &&
    sameFooterAttempt(performanceAttempt, scalarAttempt));
  const validReportedDt = performanceClock || scalarSampleMatchesPerformance ? dt : null;
  const resolvedDt = validReportedDt ?? meanTimestep?.secondsPerStep ?? null;
  const usesMeanTimestep = validReportedDt === null && meanTimestep !== null;
  const errorEstimate =
    scalarSampleNumber(liveRow, "error_estimate") ?? runSolverStatus?.error_estimate ?? null;
  const maxError = scalarSampleNumber(liveRow, "max_error") ?? runSolverStatus?.max_error ?? null;
  const dtSuggested =
    scalarSampleNumber(liveRow, "dt_suggested") ?? runSolverStatus?.dt_suggested_seconds ?? null;
  const rejectedAttempts =
    scalarSampleNumber(liveRow, "rejected_attempts") ?? runSolverStatus?.rejected_attempts ?? null;
  const rejectedAttemptsLabel = rejectedAttempts === null
    ? "Rejected attempts unavailable"
    : `${formatInteger(rejectedAttempts)} rejected`;
  const converged = runSolverStatus?.converged ?? status?.solver?.converged;
  const scalarEnergy = {
    anisotropy: scalarSampleNumber(liveRow, "e_ani"),
    demag: scalarSampleNumber(liveRow, "e_demag"),
    dmi: scalarSampleNumber(liveRow, "e_dmi"),
    exchange: scalarSampleNumber(liveRow, "e_ex"),
    total: scalarSampleNumber(liveRow, "e_total"),
    zeeman: scalarSampleNumber(liveRow, "e_ext"),
  };
  const scalarMagnetization = scalarSampleMagnetization(liveRow);
  // The footer's magnetization is the same global table observable as Analysis.
  // A selected object's metric is intentionally not a fallback: object scope
  // must never silently replace the global ferromagnetic average. During
  // multi-stage handoffs or non-scalar stages (e.g. eigensolve after relax),
  // retain the latest accepted global sample pinned to the same run & epoch.
  const fallbackMagnetization = scalarMagnetization
    ? null
    : resolveFooterAcceptedMagnetizationFallback(
        status,
        runtimePhase?.acceptedScalarWindow ?? scalarWindow,
      );
  const magnetization = scalarMagnetization ?? fallbackMagnetization;
  const magnetizationMagnitude = magnetization
    ? Math.hypot(magnetization.mx, magnetization.my, magnetization.mz)
    : null;
  const statusTitle = userSolvePhase
    ? `System Status: ${formatRuntimeUserSolvePhaseLabel(userSolvePhase)}`
    : `System Status: ${runtimeStateLabel}`;
  const active = isRuntimeStateActive(runtimeState);
  const waitingForCompute =
    userSolvePhase === "awaiting_user_solve" ||
    isRuntimeStateWaitingForCompute(runtimeState);
  const liveSampleSource = scalarSample
    ? scalarSample === liveSampleForStatus ? "Live scalar sample" : "Accepted scalar observation"
    : null;
  const magnetizationSource = liveSampleSource
    ?? (fallbackMagnetization ? "Last accepted stage observation" : "No global sample");
  const objectEnergySource = objectMetrics?.has_solver_sample === true
    ? objectMetrics.source === "solver_per_object" ? `Object: ${objectMetrics.object_id}`
      : objectMetrics.source === "solver_energy_only" || objectMetrics.source === "solver_spatial_object"
        ? "Session summary (object resource)" : null
    : null;
  const energyMetric = (key: keyof typeof scalarEnergy, detail: string, label: string): FooterTelemetryMetric => {
    const candidates = completedRun
      ? [[status?.energies?.[key], "Session summary"]] as const
      : [
          [scalarEnergy[key], liveSampleSource],
          [objectEnergySource ? objectMetrics?.energies?.[key] : null, objectEnergySource],
          [status?.energies?.[key], "Session summary"],
        ] as const;
    const sample = candidates.find(([value]) => typeof value === "number" && Number.isFinite(value));
    return {
      detail, icon: <Zap size={14} aria-hidden="true" />, id: `energy-${key}`, label,
      subdetail: sample?.[1] ?? "No energy sample", unit: "J",
      value: formatScientific(sample?.[0], "—"),
      numeric: finiteOrNull(sample?.[0]),
    };
  };
  const physicalTimeSource = physicalClock?.source ?? "Source unavailable";
  const pseudoTimeSource = liveRow && scalarSampleNumber(liveRow, "pseudo_time_s") !== null
    ? scalarResourceTimeSource(resourceSample, scalarSample === resourceSample)
    : runSolverStatus?.pseudo_time_seconds !== null && runSolverStatus?.pseudo_time_seconds !== undefined
      ? "Source: solver status pseudotime"
      : "Source unavailable";
  const timeSource = usesPseudoTime ? pseudoTimeSource : physicalTimeSource;
  const primaryTimeDisplay = formatFooterSimulationTime(primaryTimeSeconds);
  const simTimeDisplay = formatFooterSimulationTime(simTimeSeconds);
  const displayedStepTimeSeconds = completedRun
    ? simTimeSeconds
    : liveRow
      ? scalarSampleNumber(liveRow, usesPseudoTime ? "pseudo_time_s" : "time")
      : usesPseudoTime
        ? pseudoTimeSeconds
        : performanceClock?.timeSeconds ?? objectMetrics?.time_seconds ?? simTimeSeconds;
  const displayedStepTime = formatFooterSimulationTime(displayedStepTimeSeconds);
  const completedStageMethod =
    completedRun && !activeSolverExecution
      ? resolveFooterLastCompletedStageMethod(status, stageExecution)
      : null;
  const lastCompletedStageKind = (() => {
    if (!completedRun || activeSolverExecution || !stageExecution?.stages?.length) {
      return null;
    }
    const matchingStage = [...stageExecution.stages]
      .reverse()
      .find((stage) => isTerminalFooterSolverState(stage.status));
    const kind = matchingStage?.kind?.trim().toLowerCase() ?? "";
    const stageId = matchingStage?.stage_id?.trim().toLowerCase() ?? "";
    if (kind === "relax" || stageId.startsWith("relax")) return "Relax";
    if (kind === "run" || stageId.startsWith("run")) return "LLG";
    if (kind === "eigenmodes") return "Eigenmodes";
    if (kind === "frequency_response") return "Frequency Response";
    return kind ? kind.replace(/_/g, " ") : null;
  })();
  const completedDeviceBadge = status.run?.resolved_device?.trim()
    ? status.run.resolved_device.trim().toUpperCase()
    : null;
  const completedSolverDescription =
    completedRun && !activeSolverExecution && Boolean(status.run?.run_id)
      ? runtimeSolverDescription ??
        describeFooterSolverAlgorithm(
          normalizeFooterStageMethod(completedStageMethod),
          runSolverStatus?.integrator?.trim() || runtimePhase?.runtimeIntegrator,
          completedStageMethod,
        ) ??
        (lastCompletedStageKind
          ? {
              detail: completedDeviceBadge
                ? `Completed ${lastCompletedStageKind} on ${completedDeviceBadge}`
                : `Completed ${lastCompletedStageKind}`,
              value: completedDeviceBadge
                ? `${lastCompletedStageKind} · ${completedDeviceBadge}`
                : lastCompletedStageKind,
            }
          : completedDeviceBadge
            ? {
                detail: `Completed on ${completedDeviceBadge}`,
                value: completedDeviceBadge,
              }
            : null)
      : null;
  const solverMetric: FooterTelemetryMetric = {
    detail: activeSolverExecution
      ? runtimeSolverDescription?.detail ?? "Runtime solver provenance unavailable"
      : completedSolverDescription
        ? completedSolverDescription.detail
        : "No active solver execution",
    icon: <Gauge size={14} aria-hidden="true" />,
    id: "active-solver",
    label: "Solver",
    subdetail: activeSolverExecution
      ? `Runtime state: ${runtimeStateLabel}`
      : `State: ${runtimeStateLabel}`,
    value: activeSolverExecution
      ? runtimeSolverDescription?.value ?? "Resolving"
      : completedSolverDescription
        ? completedSolverDescription.value
        : "—",
  };
  const frequencyDomainProgress = buildFrequencyDomainProgress({
    responseProgress,
    responseSweep,
    solverStageKind: runSolverStatus?.stage_kind,
    stageExecution,
  });

  const stageProgressNotice =
    !frequencyDomainProgress &&
    runtimePhase?.stageExecutionUnpublished === true &&
    runtimePhase.stageProgressAvailable !== true &&
    (active || runtimeState === "paused")
      ? STAGE_PROGRESS_NOT_PUBLISHED_LABEL
      : null;

  return {
    awaitingCompute: userSolvePhase === "awaiting_user_solve",
    frequencyDomainProgress,
    antennaProgress: null,
    stageProgressNotice,
    metrics: ([
      {
        detail: usesPseudoTime
          ? "Direct minimizer pseudotime"
          : directMinimizerWithoutPseudoTime
            ? `${runtimeSolverDescription?.detail ?? "Direct minimizer"} does not integrate physical time`
            : "Physical simulation time",
        icon: <Clock3 size={14} aria-hidden="true" />,
        id: "time",
        label: usesPseudoTime ? "Pseudo time" : "Sim time",
        subdetail: directMinimizerWithoutPseudoTime
          ? "Not applicable: the runtime did not publish pseudotime"
          : timeSource,
        unit: directMinimizerWithoutPseudoTime ? undefined : primaryTimeDisplay.unit,
        value: directMinimizerWithoutPseudoTime ? "—" : primaryTimeDisplay.value,
        numeric: finiteOrNull(primaryTimeSeconds),
      },
      ...(usesPseudoTime
        ? [
            {
              detail: "Physical simulation time",
              icon: <Clock3 size={14} aria-hidden="true" />,
              id: "sim-time",
              label: "Sim time",
              subdetail: physicalTimeSource,
              unit: simTimeDisplay.unit,
              value: simTimeDisplay.value,
              numeric: finiteOrNull(simTimeSeconds),
            },
          ]
        : []),
      ...(activeRuntimeSeconds !== null
        ? [
            {
              detail: "Active compute time",
              icon: <Clock3 size={14} aria-hidden="true" />,
              id: "active-runtime",
              label: "Runtime",
              subdetail: timeSource,
              value: formatDuration(activeRuntimeSeconds),
            },
          ]
        : []),
      {
        detail: "Closed end-to-end runner span",
        icon: <Radio size={14} aria-hidden="true" />,
        id: "rate",
        label: "End-to-end rate",
        subdetail: `${formatInteger(totalSteps)} steps`,
        unit: "steps/s",
        value: formatFixed(stepsPerSecond, 1, "—"),
      },

      {
        detail: performanceMatchesStage
          ? "Measured current-stage step span over monotonic attempt time"
          : "Measured identified-attempt step span over monotonic time",
        icon: <Radio size={14} aria-hidden="true" />,
        id: "stage-rate",
        label: performanceMatchesStage ? "Stage rate" : "Attempt rate",
        subdetail: measuredRate
          ? `Steps ${formatInteger(measuredRate.firstStep)}–${formatInteger(measuredRate.lastStep)} · ${formatDuration(measuredRate.elapsedSeconds)} · Attempt ${measuredRate.attemptId}${performanceFreshness(runtimePhase)}`
          : runtimePhase?.performanceRefreshFailed
            ? "No matching measured span · refresh unavailable"
            : "No matching measured stage span available",
        unit: "steps/s",
        value: formatFixed(measuredRate?.stepsPerSecond, 1, "—"),
      },

      ...(observedSolverStep !== null ? [{
        detail: performanceMatchesStage
          ? "Last backend-reported solver step for the current stage attempt. Field and scalar sample clocks are independent."
          : "Last backend-reported solver step for this identified attempt. Field and scalar sample clocks are independent.",
        icon: <Hash size={14} aria-hidden="true" />,
        id: "solver-progress",
        label: "Solver step",
        subdetail: `${performanceMatchesStage ? status.run?.stage_label || "Current stage" : "Recorded attempt"} · Attempt ${runtimePhase?.performance?.attempt_id ?? "unknown"} · ${
          runtimePhase?.performanceRefreshFailed
            ? "last observed; refresh unavailable"
            : runtimePhase?.performanceStatus && runtimePhase.performanceStatus !== "ready"
              ? "last observed; updating"
              : "observed"
        }`,
        value: formatInteger(observedSolverStep),
        unit: "steps",
      }] : []),
      {
        detail: observedSolverStep !== null && scalarSampleNumber(liveRow, "step") !== null
          ? "Step of the displayed scalar observation"
          : "Latest step",
        icon: <Hash size={14} aria-hidden="true" />,
        id: "step",
        label: observedSolverStep !== null && scalarSampleNumber(liveRow, "step") !== null
          ? "Sample step"
          : "Step",
        subdetail: directMinimizerWithoutPseudoTime
          ? "Physical time not applicable"
          : `${usesPseudoTime ? "τ" : "t"}=${displayedStepTime.value}${displayedStepTime.unit ? ` ${displayedStepTime.unit}` : ""}${scalarAttempt?.attempt_id ? ` · Attempt ${scalarAttempt.attempt_id}` : ""}`,
        value: formatInteger(
          completedRun ? totalSteps : liveRow
            ? scalarSampleNumber(liveRow, "step") ?? totalSteps
            : objectMetrics?.step ?? totalSteps,
        ),
        unit: "steps",
      },
      {
        detail: usesPseudoTime
          ? usesMeanTimestep
            ? "Mean minimizer pseudotime step over accepted scalar samples"
            : "Minimizer pseudotime step"
          : directMinimizerWithoutPseudoTime
            ? `${runtimeSolverDescription?.value ?? "Direct minimizer"} does not publish a physical timestep`
            : usesMeanTimestep
              ? "Mean physical timestep over accepted scalar samples"
              : "Solver timestep",
        icon: <Clock3 size={14} aria-hidden="true" />,
        id: "dt",
        label: usesMeanTimestep
          ? usesPseudoTime ? "Mean pseudo dt" : "Mean dt"
          : usesPseudoTime ? "Pseudo dt" : "dt",
        subdetail: directMinimizerWithoutPseudoTime
          ? "Not applicable: no physical timestep is used"
          : meanTimestep && usesMeanTimestep
            ? `Steps ${formatInteger(meanTimestep.firstStep)}–${formatInteger(meanTimestep.lastStep)} · ${formatInteger(meanTimestep.stepCount)} sample span · Attempt ${meanTimestep.attemptId}`
            : performanceClock
              ? `Solver step ${formatInteger(performanceClock.stepIndex)} · Attempt ${performanceClock.attemptId}`
              : scalarSampleMatchesPerformance && scalarAttempt?.attempt_id
                ? `Scalar sample · Attempt ${scalarAttempt.attempt_id}`
                : `State: ${runtimeStateLabel}`,
        unit: directMinimizerWithoutPseudoTime ? undefined : "s",
        value: formatScientific(directMinimizerWithoutPseudoTime ? null : resolvedDt, "—"),
      },
      solverMetric,
      ...(!usesPseudoTime && !directMinimizerWithoutPseudoTime &&
      (errorEstimate !== null || maxError !== null)
        ? [
            {
              detail: "Latest embedded vector error",
              icon: <Gauge size={14} aria-hidden="true" />,
              id: "solver-error",
              label: "Error",
              subdetail: `${rejectedAttemptsLabel}; next dt ${formatScientific(dtSuggested, "—")} s`,
              value: formatScientific(errorEstimate, "—"),
            },
            {
              detail: "Adaptive acceptance threshold",
              icon: <Gauge size={14} aria-hidden="true" />,
              id: "solver-max-error",
              label: "MaxError",
              subdetail: errorEstimate !== null && maxError !== null
                ? errorEstimate <= maxError ? "Within tolerance" : "Above tolerance"
                : "Tolerance status unavailable",
              value: formatScientific(maxError, "—"),
            },
          ]
        : []),
      {
        detail: "Peak Load",
        icon: <Gauge size={14} aria-hidden="true" />,
        id: "max-torque",
        label: "Max Torque",
        subdetail: `Converged: ${formatBoolean(converged)}`,
        value: formatTorqueTelemetry(maxTorqueT),
        numeric: finiteOrNull(maxTorqueT),
      },
      {
        detail: "Average magnetization",
        icon: <Magnet size={14} aria-hidden="true" />,
        id: "avg-mx",
        label: "avg mx",
        subdetail: magnetizationSource,
        value: formatFixed(magnetization?.mx, 6, "—"),
        numeric: finiteOrNull(magnetization?.mx),
      },
      {
        detail: "Average magnetization",
        icon: <Magnet size={14} aria-hidden="true" />,
        id: "avg-my",
        label: "avg my",
        subdetail: magnetizationSource,
        value: formatFixed(magnetization?.my, 6, "—"),
        numeric: finiteOrNull(magnetization?.my),
      },
      {
        detail: "Average magnetization",
        icon: <Magnet size={14} aria-hidden="true" />,
        id: "avg-mz",
        label: "avg mz",
        subdetail: magnetizationSource,
        value: formatFixed(magnetization?.mz, 6, "—"),
        numeric: finiteOrNull(magnetization?.mz),
      },
      {
        detail: "Average magnetization",
        icon: <Magnet size={14} aria-hidden="true" />,
        id: "avg-m",
        label: "|avg m|",
        subdetail: magnetizationSource,
        value: formatFixed(magnetizationMagnitude, 6, "—"),
        numeric: finiteOrNull(magnetizationMagnitude),
      },
      energyMetric("total", "Total", "Energy"),
      energyMetric("exchange", "Exchange", "Exchange"),
      energyMetric("demag", "Demag", "Demag"),
      energyMetric("zeeman", "Zeeman", "Zeeman"),
      energyMetric("anisotropy", "Anisotropy", "Anisotropy"),
      energyMetric("dmi", "DMI", "DMI"),
    ] satisfies FooterTelemetryMetric[]).filter((metric) =>
      (runtimePhase?.magneticModelPresent !== false ||
        (metric.id !== "max-torque" && metricGroup(metric.id) !== "magnetization" &&
          metricGroup(metric.id) !== "energy")) &&
      (!stageHandoff || !["step", "dt", "stage-rate", "solver-progress"].includes(metric.id)),
    ),
    onlineDetail: status ? "Session state" : "Awaiting session",
    onlineTitle: userSolvePhase === "checking_compute"
      ? "Session / Syncing"
      : userSolvePhase === "preparing_model" || userSolvePhase === "compute_accepted"
      ? "Session / Preparing"
      : waitingForCompute
      ? "Session / Waiting"
      : active
        ? "Session / Active"
        : status
          ? "Session / Standby"
          : "Awaiting session",
    statusDetail: status ? "Runtime telemetry" : "Waiting for runtime",
    statusState: runtimeState,
    statusTitle,
  };
}

const ANTENNA_PHASE_LABELS = {
  preparing_source: "Preparing source",
  solving_potential: "Solving electric potential",
  reconstructing_current: "Reconstructing current density",
  evaluating_field: "Evaluating Oersted field",
  validating_result: "Validating numerical result",
  publishing_result: "Publishing result",
} as const;

export type FooterAntennaProgress = {
  active: boolean;
  percent: number | null;
  samples: string;
};

export function readAntennaProgress(record: FooterAntennaStage["record"]) {
  const progress = record.antenna_progress;
  if (!progress || !Object.hasOwn(ANTENNA_PHASE_LABELS, progress.phase) ||
    !Number.isSafeInteger(progress.completed_targets) || progress.completed_targets < 0 ||
    !Number.isSafeInteger(progress.total_targets) || progress.total_targets <= 0 ||
    progress.completed_targets > progress.total_targets ||
    !Number.isSafeInteger(progress.source_cells) || progress.source_cells <= 0 ||
    !Number.isFinite(progress.elapsed_seconds) || progress.elapsed_seconds < 0) return null;
  const phase = progress.phase as keyof typeof ANTENNA_PHASE_LABELS;
  if ((["preparing_source", "solving_potential", "reconstructing_current"].includes(phase) &&
      progress.completed_targets !== 0) ||
    (["validating_result", "publishing_result"].includes(phase) &&
      progress.completed_targets !== progress.total_targets)) return null;
  return { ...progress, phase };
}

function buildAntennaSolveTelemetry(stage: FooterAntennaStage, nowMs: number | null) {
  const { record } = stage;
  const state = record.status;
  const label = state.charAt(0).toUpperCase() + state.slice(1);
  const reason = record.state_transition_reason ?? record.reason ?? null;
  const numerical = readAntennaProgress(record);
  const start = record.started_at_unix_ms;
  const end = state === "running" ? nowMs : record.completed_at_unix_ms;
  const elapsed = numerical ? formatDuration(numerical.elapsed_seconds)
    : validStageTimestamp(start) && validStageTimestamp(end) && end >= start
      ? formatDuration((end - start) / 1_000) : "Not reported";
  const fieldSamplingStarted = numerical &&
    ["evaluating_field", "validating_result", "publishing_result"].includes(numerical.phase);
  const percent = fieldSamplingStarted ? 100 * numerical.completed_targets / numerical.total_targets : null;
  const samples = numerical
    ? `${INTEGER_FORMAT.format(numerical.completed_targets)} / ${INTEGER_FORMAT.format(numerical.total_targets)}`
    : "Progress not reported";
  const phase = numerical ? ANTENNA_PHASE_LABELS[numerical.phase] : "Progress not reported";
  const publication = state === "failed" ? "Not completed"
    : state === "cancelled" ? "Cancelled"
      : state === "completed" ? "Check saved results"
        : numerical?.phase === "publishing_result" ? "Publishing"
          : state === "pending" ? "Awaiting execution" : "Awaiting result";
  const metric = (id: string, title: string, value: string, detail: string): FooterTelemetryMetric => ({
    id, label: title, value, detail, subdetail: "Authoritative antenna stage execution",
    icon: <Radio size={14} aria-hidden="true" />,
  });
  return {
    antennaProgress: { active: stage.active, percent, samples } satisfies FooterAntennaProgress,
    awaitingCompute: false,
    frequencyDomainProgress: null,
    stageProgressNotice: null,
    metrics: [
      metric("antenna-state", "Solve state", label, reason ? String(reason) : "Antenna field solve lifecycle"),
      metric("antenna-phase", "Phase", phase, "Source preparation, electric solve, current reconstruction, field evaluation and publication"),
      metric("antenna-targets", "Field samples", samples, "Completed observation points; this is not overall stage completion"),
      metric("antenna-source", "Source cells", numerical ? INTEGER_FORMAT.format(numerical.source_cells) : "Not reported", "Conductor cells contributing to the field integral"),
      metric("antenna-elapsed", numerical ? "Operation elapsed" : "Stage elapsed", elapsed,
        numerical
          ? "Wall-clock elapsed since the antenna operation runner started; stage preparation may begin earlier"
          : "Wall-clock duration from the published stage timestamps; not CPU time or LLG simulation time"),
      metric("antenna-results", "Publication", publication, "100% field sampling does not establish publication or saved-result verification"),
    ],
    onlineDetail: "Session state",
    onlineTitle: state === "running" ? "Online / Active" : "Online / Antenna solve",
    statusDetail: reason ? String(reason) : "Antenna field solve lifecycle",
    statusState: state,
    statusTitle: `System Status: Antenna solve — ${label}`,
  };
}

function buildEigensolveTelemetry(
  stage: FooterEigensolveStage,
  frequencyDomainProgress: FooterFrequencyDomainProgress | null,
  nowMs: number | null,
  resolvedDevice: string | null = null,
) {
  const record = isFrequencyResponseStageKind(stage.kind) && isTerminalFooterSolverState(stage.record.status)
    ? { ...stage.record, progress_label: null, progress_detail: null, progress_percent: null }
    : stage.record;
  const state = record.status;
  const label = state.charAt(0).toUpperCase() + state.slice(1);
  const reason = record.state_transition_reason ?? record.reason ?? null;
  const start = record.started_at_unix_ms;
  const end =
    state === "running"
      ? (nowMs ?? record.last_progress_unix_ms)
      : record.completed_at_unix_ms;
  const elapsed =
    validStageTimestamp(start) && validStageTimestamp(end) && end >= start
      ? formatDuration((end - start) / 1_000)
      : "—";
  const isEigenmodes = isEigenmodesStageKind(stage.kind);
  const stageTitle = isEigenmodes ? "Eigenmodes" : "Frequency response";
  const phaseLabel =
    frequencyDomainProgress?.phaseLabel ??
    (state === "completed"
      ? (record.progress_label ?? `${stageTitle} complete`)
      : state === "failed"
        ? `${stageTitle} failed`
        : state === "cancelled"
          ? `${stageTitle} cancelled`
          : state === "pending"
            ? `Awaiting ${stageTitle.toLowerCase()} execution`
            : isEigenmodes
              ? "Starting modal solver"
              : "Running frequency sweep");
  const progressValue =
    state === "completed"
      ? (record.progress_label ??
        (frequencyDomainProgress &&
        frequencyDomainProgress.percentLabel !== "running" &&
        frequencyDomainProgress.percentLabel !== "Starting…"
          ? frequencyDomainProgress.percentLabel
          : "100%"))
      : frequencyDomainProgress?.percent !== null &&
          frequencyDomainProgress?.percent !== undefined
        ? `${frequencyDomainProgress.percent.toString()}%`
        : typeof record.progress_percent === "number" &&
            Number.isFinite(record.progress_percent)
          ? `${Math.round(record.progress_percent)}%`
          : state === "running"
            ? phaseLabel
            : label;
  const fallbackModalSolver = formatModalDeviceFallback(resolvedDevice);
  const solverValue =
    frequencyDomainProgress?.solverLabel ??
    (isEigenmodes
      ? fallbackModalSolver
      : (frequencyDomainProgress?.solveLabel ??
        (state !== "completed" ? record.progress_label : null) ??
        "Driven frequency-response solver"));
  const stageMetricResidual =
    typeof record.metric_value === "number" && Number.isFinite(record.metric_value)
      ? record.metric_name === "ksp_residual_norm"
        ? `KSP ${record.metric_value.toExponential(2)}`
        : record.metric_value.toExponential(2)
      : null;
  const residualValue =
    frequencyDomainProgress?.residualLabel ??
    stageMetricResidual ??
    (!isEigenmodes
      ? (frequencyDomainProgress?.pointLabel ??
        frequencyDomainProgress?.frequencyLabel)
      : null) ??
    (state === "completed" && record.converged
      ? "Certified"
      : state === "running"
        ? "Pending residual"
        : "—");
  const iterationValue =
    frequencyDomainProgress?.solveLabel ??
    frequencyDomainProgress?.subwindowLabel ??
    frequencyDomainProgress?.pointLabel ??
    (frequencyDomainProgress?.percent !== null &&
    frequencyDomainProgress?.percent !== undefined
      ? `${frequencyDomainProgress.percent.toString()}%`
      : state === "running"
        ? "Initializing"
        : label);
  const modesValue =
    frequencyDomainProgress?.modesLabel ??
    (state === "completed" && record.progress_label
      ? record.progress_label
      : state === "running"
        ? "Pending modes"
        : "—");
  const workloadValue =
    frequencyDomainProgress?.problemSizeLabel ??
    [
      frequencyDomainProgress?.pointLabel,
      frequencyDomainProgress?.subwindowLabel &&
      frequencyDomainProgress.subwindowLabel !== frequencyDomainProgress.pointLabel
        ? frequencyDomainProgress.subwindowLabel
        : null,
    ]
      .filter((part): part is string => Boolean(part))
      .join(" · ") ??
    "";
  const isPublishingPhase =
    phaseLabel.toLowerCase().includes("publishing") ||
    phaseLabel.toLowerCase().includes("writing");
  const publication =
    state === "failed"
      ? "Not completed"
      : state === "cancelled"
        ? "Cancelled"
        : state === "completed"
          ? isEigenmodes
            ? "Modes published"
            : "Spectrum published"
          : state === "pending"
            ? "Awaiting execution"
            : isPublishingPhase
              ? "Publishing artifacts"
              : isEigenmodes
                ? "Solving modes"
                : "Sweeping frequencies";
  const conciseNote = reason
    ? String(reason)
    : isEigenmodes
      ? ([
          frequencyDomainProgress?.pointLabel,
          frequencyDomainProgress?.subwindowLabel &&
          frequencyDomainProgress.subwindowLabel !==
            frequencyDomainProgress.pointLabel
            ? frequencyDomainProgress.subwindowLabel
            : null,
          frequencyDomainProgress?.problemSizeLabel,
        ]
          .filter((part): part is string => Boolean(part))
          .join(" · ") ||
          (state === "completed"
            ? "Published modal spectrum and eigenmode spatial profiles"
            : "Live accepted FEM modal solver telemetry"))
      : `${stageTitle} solver lifecycle`;
  const metric = (
    id: string,
    title: string,
    value: string,
    detail: string,
  ): FooterTelemetryMetric => ({
    detail,
    icon: <Sigma size={14} aria-hidden="true" />,
    id,
    label: title,
    subdetail: "Authoritative eigensolve stage execution",
    value,
  });
  return {
    antennaProgress: null,
    awaitingCompute: false,
    frequencyDomainProgress,
    stageProgressNotice: null,
    metrics: [
      metric(
        "eigensolve-state",
        "Solve state",
        label,
        reason ? String(reason) : `${stageTitle} solver lifecycle`,
      ),
      metric(
        "eigensolve-stage",
        "Module stage",
        stageTitle,
        frequencyDomainProgress?.detail ?? record.progress_detail ?? stageTitle,
      ),
      metric(
        "eigensolve-phase",
        "Phase",
        phaseLabel,
        frequencyDomainProgress?.detail ??
          record.progress_detail ??
          `${stageTitle} solver phase`,
      ),
      metric(
        "eigensolve-modes",
        isEigenmodes ? "Modes" : "Sweep",
        isEigenmodes
          ? modesValue
          : (frequencyDomainProgress?.pointLabel ??
            frequencyDomainProgress?.rangeLabel ??
            stageTitle),
        isEigenmodes
          ? "Computed vs. requested eigenmodes for the active solve"
          : "Current frequency-sweep position and range",
      ),
      metric(
        "eigensolve-workload",
        isEigenmodes ? "Problem size" : "Frequency",
        isEigenmodes
          ? workloadValue || stageTitle
          : (frequencyDomainProgress?.frequencyLabel ??
            frequencyDomainProgress?.rangeLabel ??
            "—"),
        isEigenmodes
          ? "Active magnetic nodes, linearized degrees of freedom, and sweep scope"
          : "Active excitation frequency and configured band",
      ),
      metric(
        "eigensolve-progress",
        isEigenmodes ? "Iteration / step" : "Progress",
        isEigenmodes ? iterationValue : progressValue,
        frequencyDomainProgress?.detail ?? "Modal/frequency sweep completion",
      ),
      metric(
        "eigensolve-solver",
        "Solver",
        solverValue,
        "Active linear/modal solver backend and execution device",
      ),
      metric(
        "eigensolve-residual",
        isEigenmodes ? "Residual" : "Residual / point",
        residualValue,
        isEigenmodes
          ? "Latest reported eigenpair residual or inner KSP residual norm"
          : "Latest reported solver residual or frequency point",
      ),
      metric(
        "eigensolve-elapsed",
        "Stage elapsed",
        elapsed,
        "Wall-clock duration since the eigensolve stage started",
      ),
      metric(
        "eigensolve-results",
        "Publication",
        publication,
        "Published modal spectrum and eigenmode spatial profiles",
      ),
    ],
    onlineDetail: "Session state",
    onlineTitle: state === "running" ? "Online / Active" : `Online / ${stageTitle}`,
    statusDetail: conciseNote,
    statusState: state,
    statusTitle: `System Status: ${stageTitle} — ${label}`,
  };
}

export type FooterFrequencyDomainProgress = {
  detail: string;
  frequencyLabel: string | null;
  modeLabel: string | null;
  modesLabel?: string | null;
  percent: number | null;
  percentLabel: string;
  phaseLabel?: string | null;
  pointLabel: string | null;
  problemSizeLabel?: string | null;
  rangeLabel: string | null;
  residualLabel: string | null;
  solutionLabel: string | null;
  solveLabel: string | null;
  solverLabel: string | null;
  state: string;
  subwindowLabel?: string | null;
  title: string;
};

function buildFrequencyDomainProgress({
  responseProgress,
  responseSweep,
  solverStageKind,
  stageExecution,
  stageRecord,
}: {
  responseProgress?: FrequencyDomainSweepProgressResource | null;
  responseSweep?: unknown;
  solverStageKind?: string | null;
  stageExecution?: StageExecutionResource | null;
  stageRecord?: StageExecutionResource["stages"][number] | null;
}): FooterFrequencyDomainProgress | null {
  const activeStage = stageRecord ?? activeStageRecord(stageExecution);
  const stageKind =
    solverStageKind ??
    stageExecution?.active_stage_kind ??
    activeStage?.kind ??
    null;
  const stageIsFrequencyResponse = isFrequencyResponseStageKind(stageKind);
  const stageIsEigenmodes = isEigenmodesStageKind(stageKind);
  if (stageIsFrequencyResponse && activeStage && isTerminalFooterSolverState(activeStage.status)) {
    return terminalSweepProgress(activeStage, stageExecution, responseSweep);
  }
  const responseHasProgress =
    responseProgress &&
    (responseProgress.total_frequency_points > 0 ||
      responseProgress.partial_artifacts_available ||
      responseProgress.state === "running");

  if (!stageIsFrequencyResponse && !stageIsEigenmodes && !responseHasProgress) {
    return null;
  }

  const usesResponseProgress = stageIsFrequencyResponse || !stageIsEigenmodes;
  const activeResponseProgress = usesResponseProgress ? responseProgress : null;
  const activeResponseSweep = usesResponseProgress ? responseSweep : null;
  const total = activeResponseProgress?.total_frequency_points ?? null;
  const completed = activeResponseProgress?.completed_frequency_points ?? null;
  const parsedStageProgress = parseFrequencyResponseStageDetail(
    activeStage?.progress_detail,
  );
  const parsedEigenProgress = stageIsEigenmodes
    ? parseEigenmodesStageDetail(
        activeStage?.progress_detail,
        activeStage?.progress_label,
      )
    : null;
  const stagePercent =
    typeof activeStage?.progress_percent === "number" &&
    Number.isFinite(activeStage.progress_percent)
      ? activeStage.progress_percent
      : null;
  const jsonOverallPercent = frequencyProgressJsonOverallPercent(
    activeResponseProgress?.progress_json,
  );
  const completedOnlyPercent =
    typeof completed === "number" && typeof total === "number" && total > 0
      ? (completed / total) * 100
      : null;
  const percent = stageIsFrequencyResponse
    ? (jsonOverallPercent ?? stagePercent ?? completedOnlyPercent)
    : (stagePercent ?? jsonOverallPercent ?? completedOnlyPercent);
  const activeDetail =
    activeStage?.progress_detail ?? activeStage?.progress_label ?? null;
  const pointLabel = stageIsEigenmodes
    ? (parsedEigenProgress?.kSampleLabel ??
      parsedEigenProgress?.subwindowLabel ??
      null)
    : (parsedStageProgress.pointLabel ??
      (typeof completed === "number" && typeof total === "number" && total > 0
        ? `point ${Math.min(completed + 1, total)}/${total}`
        : stageIsFrequencyResponse
          ? "waiting for first point"
          : null));
  const rangeLabel =
    parsedStageProgress.rangeLabel ??
    frequencyProgressRangeLabel(activeResponseProgress) ??
    frequencyRangeLabel(activeResponseSweep);
  const currentFrequencyHz =
    typeof activeResponseProgress?.current_frequency_hz === "number" &&
    Number.isFinite(activeResponseProgress.current_frequency_hz)
      ? activeResponseProgress.current_frequency_hz
      : parsedStageProgress.frequencyHz;
  const frequencyLabel =
    currentFrequencyHz !== null
      ? formatFrequencyGHz(currentFrequencyHz)
      : stageIsFrequencyResponse
        ? "pending"
        : null;
  const solverLabel = stageIsEigenmodes
    ? (parsedEigenProgress?.solverLabel ?? null)
    : (parsedStageProgress.solverLabel ??
      frequencyProgressJsonSolverLabel(activeResponseProgress?.progress_json));
  const solveLabel = stageIsEigenmodes
    ? (parsedEigenProgress?.iterationLabel ?? null)
    : (parsedStageProgress.solveLabel ??
      frequencyProgressJsonSolveLabel(activeResponseProgress?.progress_json));
  const stageMetricResidual =
    stageIsEigenmodes &&
    typeof activeStage?.metric_value === "number" &&
    Number.isFinite(activeStage.metric_value)
      ? activeStage.metric_name === "ksp_residual_norm"
        ? `KSP ${activeStage.metric_value.toExponential(2)}`
        : activeStage.metric_value.toExponential(2)
      : null;
  const residualLabel = stageIsEigenmodes
    ? (parsedEigenProgress?.residualLabel ?? stageMetricResidual)
    : (parsedStageProgress.residualLabel ??
      frequencyProgressJsonResidualLabel(activeResponseProgress?.progress_json) ??
      stageMetricResidual);
  const modeLabel =
    parsedStageProgress.modeLabel ??
    frequencyProgressDemagModeLabel(activeResponseProgress) ??
    frequencyProgressJsonDemagModeLabel(activeResponseProgress?.progress_json);
  const waitingDetail = stageIsFrequencyResponse
    ? "waiting for first frequency point"
    : null;
  const normalizedActiveDetail =
    activeDetail && !activeDetail.toLowerCase().includes("frequency point")
      ? activeDetail
      : null;
  const pointDetail =
    parsedStageProgress.rawPointDetail ??
    (pointLabel && pointLabel !== "waiting for first point" ? pointLabel : null);
  const solutionLabel = stageIsEigenmodes
    ? null
    : frequencyProgressSolutionLabel(pointLabel);
  const detailParts = stageIsEigenmodes
    ? [normalizedActiveDetail].filter((part): part is string => Boolean(part))
    : [
        normalizedActiveDetail,
        modeLabel,
        solutionLabel ?? pointDetail ?? waitingDetail,
        frequencyLabel && frequencyLabel !== "pending" ? frequencyLabel : null,
        solveLabel,
        solverLabel,
        residualLabel,
        rangeLabel ? `range ${rangeLabel}` : null,
      ].filter((part): part is string => Boolean(part));

  const resolvedState =
    activeResponseProgress?.state ?? activeStage?.status ?? "running";
  const effectivePercent =
    percent !== null
      ? Math.round(percent)
      : resolvedState === "completed" || resolvedState === "skipped"
        ? 100
        : null;
  const fallbackStateLabel =
    resolvedState === "completed" || resolvedState === "skipped"
      ? "100%"
      : resolvedState === "failed"
        ? "Failed"
        : resolvedState === "cancelled"
          ? "Cancelled"
          : resolvedState === "pending"
            ? "Pending"
            : stageIsEigenmodes
              ? "Starting…"
              : "running";

  return {
    detail:
      detailParts.join(" · ") ||
      (resolvedState === "completed" ? "Completed" : "stage progress pending"),
    frequencyLabel,
    modeLabel,
    modesLabel: parsedEigenProgress?.modesLabel ?? null,
    percent: effectivePercent,
    percentLabel:
      effectivePercent === null
        ? fallbackStateLabel
        : `${effectivePercent.toString()}%`,
    phaseLabel: parsedEigenProgress?.phaseLabel ?? activeStage?.progress_label ?? null,
    pointLabel,
    problemSizeLabel: parsedEigenProgress?.problemSizeLabel ?? null,
    rangeLabel,
    residualLabel,
    solutionLabel,
    solveLabel,
    solverLabel,
    state: resolvedState,
    subwindowLabel: parsedEigenProgress?.subwindowLabel ?? null,
    title: stageIsEigenmodes
      ? "Eigenmodes"
      : modeLabel
        ? "Demag frequency sweep"
        : "Frequency response",
  };
}

// A stage can finish before the progress resource refreshes. The latter
// carries no run or stage identity, so only use the published sweep here.
function terminalSweepProgress(
  stage: StageExecutionResource["stages"][number],
  execution: StageExecutionResource | null | undefined,
  sweep: unknown,
): FooterFrequencyDomainProgress {
  const state = stage.status;
  const complete = state === "completed";
  const published = complete ? completedSweepPoints(sweep, execution, stage.stage_id) : null;
  const count = published?.frequencies_hz.length;
  const rangeLabel = frequencyRangeLabel(published);
  const frequencyLabel = published && count === 1
    ? formatFrequencyGHz(published.frequencies_hz[0])
    : null;
  const pointLabel = count
    ? `point ${count}/${count}`
    : complete ? null : interruptedPointCount(stage.progress_detail);
  const solutionLabel = frequencyProgressSolutionLabel(pointLabel);
  const label = complete ? "Completed" : state === "cancelled" ? "Cancelled" : "Failed";
  return {
    detail: [label, solutionLabel ?? pointLabel, rangeLabel].filter(Boolean).join(" · "),
    frequencyLabel,
    modeLabel: null,
    percent: complete ? 100 : null,
    percentLabel: complete ? "100%" : label,
    phaseLabel: null,
    pointLabel,
    rangeLabel,
    residualLabel: null,
    solutionLabel,
    solveLabel: null,
    solverLabel: null,
    state,
    title: "Frequency response",
  };
}

function interruptedPointCount(detail: string | null | undefined): string | null {
  // The live point index is an attempt, not a count of successful solves.
  const total = Number(detail?.match(/frequency point\s+\d+\/(\d+)/i)?.[1]);
  const done = Number(detail?.match(/\bcompleted=(\d+)\b/i)?.[1]);
  return Number.isSafeInteger(done) && Number.isSafeInteger(total) && done < total
    ? `${done}/${total} completed`
    : null;
}

function completedSweepPoints(
  sweep: unknown,
  execution: StageExecutionResource | null | undefined,
  stageId: string | null | undefined,
) {
  const resource = asRecord(sweep);
  if (!execution?.run_id || !execution.session_id || !stageId ||
      resource?.status !== "ready" || resource.session_id !== execution.session_id ||
      resource.run_id !== execution.run_id || resource.stage_id !== stageId) {
    return null;
  }
  const payload = asRecord(resource.payload);
  if (payload?.complete !== true || !Array.isArray(payload.points) ||
      !payload.points.length || payload.point_count !== payload.points.length) {
    return null;
  }
  const frequencies: number[] = [];
  for (const point of payload.points) {
    const hz = asRecord(point)?.frequency_hz;
    if (typeof hz !== "number" || !Number.isFinite(hz)) return null;
    frequencies.push(hz);
  }
  return { frequencies_hz: frequencies };
}

export function activeStageRecord(
  stageExecution: StageExecutionResource | null | undefined,
): StageExecutionResource["stages"][number] | null {
  const index = stageExecution?.active_stage_index;
  if (typeof index !== "number") return null;
  return stageExecution?.stages[index] ?? null;
}

export function isFrequencyResponseStageKind(kind: string | null | undefined): boolean {
  if (!kind) return false;
  return kind === "frequency_response" || kind === "flat_frequency_response";
}

function isEigenmodesStageKind(kind: string | null | undefined): boolean {
  if (!kind) return false;
  return kind === "eigenmodes" || kind === "flat_eigenmodes";
}

function frequencyRangeLabel(sweep: unknown): string | null {
  const frequencies = collectFrequenciesHz(sweep).toSorted(
    (left, right) => left - right,
  );
  if (frequencies.length === 0) return null;
  const first = frequencies[0];
  const last = frequencies[frequencies.length - 1];
  if (first === last) return formatFrequencyGHz(first);
  return `${(first / 1.0e9).toFixed(3)}-${formatFrequencyGHz(last)}`;
}

function frequencyProgressRangeLabel(
  progress: FrequencyDomainSweepProgressResource | null | undefined,
): string | null {
  const topLevelRange = frequencyRangeLabelFromValues(
    progress?.frequency_min_hz,
    progress?.frequency_max_hz,
  );
  if (topLevelRange) return topLevelRange;
  const payload = parseJsonRecord(progress?.progress_json);
  return frequencyRangeLabelFromValues(
    numberFromRecord(payload, "frequency_min_hz"),
    numberFromRecord(payload, "frequency_max_hz"),
  );
}

function frequencyRangeLabelFromValues(
  minHz: number | null | undefined,
  maxHz: number | null | undefined,
): string | null {
  if (
    typeof minHz !== "number" ||
    typeof maxHz !== "number" ||
    !Number.isFinite(minHz) ||
    !Number.isFinite(maxHz) ||
    minHz <= 0 ||
    maxHz <= 0 ||
    maxHz < minHz
  ) {
    return null;
  }
  if (minHz === maxHz) return formatFrequencyGHz(minHz);
  return `${(minHz / 1.0e9).toFixed(3)}-${formatFrequencyGHz(maxHz)}`;
}

function formatModalDeviceFallback(device: string | null | undefined): string {
  const normalized = device?.trim().toLowerCase();
  if (normalized === "gpu") return "FEM modal solver (GPU)";
  if (normalized === "cpu") return "FEM modal solver (CPU)";
  return "FEM modal eigensolver";
}

function formatModalSolverLabel(
  solverRaw: string | null,
  device: string | null,
): string | null {
  const normalizedDevice = device?.trim().toLowerCase() ?? null;
  const deviceTag =
    normalizedDevice === "gpu"
      ? "GPU"
      : normalizedDevice === "cpu"
        ? "CPU"
        : null;
  if (!solverRaw) {
    return deviceTag ? `FEM modal solver (${deviceTag})` : null;
  }
  const lower = solverRaw.toLowerCase();
  const inferredDevice =
    deviceTag ??
    (lower.includes("gpu") || lower.includes("cuda")
      ? "GPU"
      : lower.includes("cpu")
        ? "CPU"
        : null);
  const suffix = inferredDevice ? ` (${inferredDevice})` : "";
  if (lower.includes("shift_invert")) {
    return `SLEPc shift-invert${suffix}`;
  }
  if (lower.includes("contour")) {
    return `SLEPc contour${suffix}`;
  }
  if (lower.includes("lobpcg")) {
    return `Sparse LOBPCG${suffix}`;
  }
  if (lower.includes("dense")) {
    return `Dense eigensolver${suffix}`;
  }
  if (lower === "unknown") {
    return inferredDevice ? `FEM modal solver (${inferredDevice})` : null;
  }
  const readable = solverRaw.replaceAll("_", " ").trim();
  return readable ? `${readable}${suffix}` : null;
}

function parseEigenmodesStageDetail(
  detail: string | null | undefined,
  progressLabel: string | null | undefined,
): {
  iterationLabel: string | null;
  kSampleLabel: string | null;
  modesLabel: string | null;
  phaseLabel: string | null;
  problemSizeLabel: string | null;
  residualLabel: string | null;
  solverLabel: string | null;
  subwindowLabel: string | null;
} {
  const fields = new Map<string, string>();
  let phaseText: string | null = null;
  if (detail) {
    for (const rawPart of detail.split(";")) {
      const part = rawPart.trim();
      if (!part) continue;
      const eq = part.indexOf("=");
      if (eq < 0) {
        if (!phaseText) phaseText = part;
        continue;
      }
      const key = part.slice(0, eq).trim().toLowerCase();
      const value = part.slice(eq + 1).trim();
      if (key && value) {
        fields.set(key, value);
      }
    }
  }

  const completedModesMatch = detail?.match(/^(\d+)\s+certified\s+modes/i);
  const completedResidualMatch = detail?.match(/max\s+residual\s+([0-9.+-eE]+)/i);

  const device = fields.get("device") ?? null;
  const solverRaw = fields.get("solver") ?? null;
  const kSampleRaw = fields.get("k_sample") ?? null;
  const totalSamplesRaw = fields.get("total_samples") ?? null;
  const subwindowRaw = fields.get("subwindow") ?? null;
  const requestedModes = parseNonNegativeInteger(fields.get("requested_modes"));
  const computedModes = parseNonNegativeInteger(fields.get("computed_modes"));
  const candidateModes = parseNonNegativeInteger(fields.get("candidate_modes"));
  const activeNodes = parseNonNegativeInteger(fields.get("active_nodes"));
  const effectiveDof = parseNonNegativeInteger(fields.get("effective_dof"));
  const iterationRaw = fields.get("iteration") ?? null;
  const linearIterRaw = fields.get("linear_iteration") ?? null;
  const linearKspRaw = fields.get("linear_ksp_type") ?? null;
  const residualRaw = fields.get("residual") ?? null;
  const kspNormRaw = fields.get("ksp_norm") ?? null;

  let modesLabel: string | null = null;
  if (completedModesMatch) {
    modesLabel = `${INTEGER_FORMAT.format(Number(completedModesMatch[1]))} certified`;
  } else if (requestedModes !== null && requestedModes > 0) {
    if (computedModes !== null) {
      const base = `${INTEGER_FORMAT.format(computedModes)} / ${INTEGER_FORMAT.format(requestedModes)}`;
      modesLabel =
        candidateModes !== null && candidateModes > computedModes
          ? `${base} (${INTEGER_FORMAT.format(candidateModes)} cand.)`
          : base;
    } else {
      modesLabel = `${INTEGER_FORMAT.format(requestedModes)} requested`;
    }
  } else if (computedModes !== null && computedModes > 0) {
    modesLabel = `${INTEGER_FORMAT.format(computedModes)} found`;
  }

  const kSampleLabel = kSampleRaw
    ? `k ${kSampleRaw}`
    : totalSamplesRaw && Number(totalSamplesRaw) > 1
      ? `${totalSamplesRaw} k-points`
      : null;
  const subwindowLabel = subwindowRaw ? `window ${subwindowRaw}` : null;

  let iterationLabel: string | null = null;
  if (linearIterRaw) {
    const kspName = linearKspRaw ? linearKspRaw.toUpperCase() : "KSP";
    iterationLabel = `${kspName} ${linearIterRaw}`;
  } else if (iterationRaw) {
    iterationLabel = `iter ${iterationRaw}`;
  }

  let residualLabel: string | null = null;
  if (residualRaw) {
    residualLabel = residualRaw;
  } else if (kspNormRaw) {
    residualLabel = `KSP ${kspNormRaw}`;
  } else if (completedResidualMatch) {
    residualLabel = `max ${completedResidualMatch[1]}`;
  }

  const sizeParts: string[] = [];
  if (activeNodes !== null && activeNodes > 0) {
    sizeParts.push(`${INTEGER_FORMAT.format(activeNodes)} nodes`);
  }
  if (effectiveDof !== null && effectiveDof > 0) {
    sizeParts.push(`${INTEGER_FORMAT.format(effectiveDof)} DOF`);
  }

  const phaseLabel = progressLabel?.trim() || phaseText || null;

  return {
    iterationLabel,
    kSampleLabel,
    modesLabel,
    phaseLabel,
    problemSizeLabel: sizeParts.length > 0 ? sizeParts.join(" · ") : null,
    residualLabel,
    solverLabel: formatModalSolverLabel(solverRaw, device),
    subwindowLabel,
  };
}

function parseNonNegativeInteger(value: string | undefined): number | null {
  if (!value) return null;
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : null;
}

function parseFrequencyResponseStageDetail(
  detail: string | null | undefined,
): {
  frequencyHz: number | null;
  pointLabel: string | null;
  rawPointDetail: string | null;
  modeLabel: string | null;
  rangeLabel: string | null;
  residualLabel: string | null;
  solveLabel: string | null;
  solverLabel: string | null;
} {
  if (!detail) {
    return {
      frequencyHz: null,
      modeLabel: null,
      pointLabel: null,
      rawPointDetail: null,
      rangeLabel: null,
      residualLabel: null,
      solveLabel: null,
      solverLabel: null,
    };
  }

  const pointMatch = detail.match(/frequency point\s+(\d+)\/(\d+)/i);
  const frequencyMatch = detail.match(/f=([0-9.+-eE]+)\s*GHz/i);
  const rangeMatch = detail.match(/range=([0-9.+-eE]+)-([0-9.+-eE]+)\s*GHz/i);
  const iterationMatch = detail.match(/GMRES iteration=(\d+)(?:\/(\d+))?/i);
  const solveMatch = detail.match(/current frequency solve=([0-9.+-eE]+)%/i);
  const residualMatch = detail.match(/relative residual=([0-9.+-eE]+)/i);
  const demagMatch = detail.match(/demag=([^;]+)/i);
  const frequencyGhz = frequencyMatch ? Number(frequencyMatch[1]) : NaN;
  const rangeMinGhz = rangeMatch ? Number(rangeMatch[1]) : NaN;
  const rangeMaxGhz = rangeMatch ? Number(rangeMatch[2]) : NaN;

  return {
    frequencyHz: Number.isFinite(frequencyGhz) ? frequencyGhz * 1.0e9 : null,
    modeLabel: demagMatch ? demagModeLabel(demagMatch[1]) : null,
    pointLabel: pointMatch ? `point ${pointMatch[1]}/${pointMatch[2]}` : null,
    rawPointDetail: pointMatch ? pointMatch[0] : null,
    rangeLabel:
      Number.isFinite(rangeMinGhz) && Number.isFinite(rangeMaxGhz)
        ? `${rangeMinGhz.toFixed(3)}-${rangeMaxGhz.toFixed(3)} GHz`
        : null,
    residualLabel: residualMatch ? `relres ${residualMatch[1]}` : null,
    solveLabel: solveMatch ? `solve ${solveMatch[1]}%` : null,
    solverLabel: iterationMatch
      ? `GMRES ${iterationMatch[1]}${iterationMatch[2] ? `/${iterationMatch[2]}` : ""}`
      : null,
  };
}

function frequencyProgressDemagModeLabel(
  progress: FrequencyDomainSweepProgressResource | null | undefined,
): string | null {
  return progress?.demag_mode ? demagModeLabel(progress.demag_mode) : null;
}

function frequencyProgressJsonDemagModeLabel(
  progressJson: string | null | undefined,
): string | null {
  const payload = parseJsonRecord(progressJson);
  const rawMode = asString(payload?.demag_mode);
  return rawMode ? demagModeLabel(rawMode) : null;
}

function frequencyProgressJsonSolverLabel(
  progressJson: string | null | undefined,
): string | null {
  const payload = parseJsonRecord(progressJson);
  const iteration = numberFromRecord(payload, "native_iteration_count");
  const maxIterations = numberFromRecord(
    payload,
    "native_max_iterations_for_frequency",
  );
  if (iteration === null) return null;
  const iterationLabel = Math.round(iteration).toString();
  return maxIterations === null
    ? `GMRES ${iterationLabel}`
    : `GMRES ${iterationLabel}/${Math.round(maxIterations).toString()}`;
}

function frequencyProgressJsonSolveLabel(
  progressJson: string | null | undefined,
): string | null {
  const payload = parseJsonRecord(progressJson);
  const solveFraction = numberFromRecord(
    payload,
    "native_current_frequency_solve_fraction",
  );
  if (solveFraction === null) return null;
  const percent = Math.round(Math.max(0, Math.min(1, solveFraction)) * 100);
  return `solve ${percent.toString()}%`;
}

function frequencyProgressJsonResidualLabel(
  progressJson: string | null | undefined,
): string | null {
  const payload = parseJsonRecord(progressJson);
  const residual = numberFromRecord(payload, "native_relative_residual_l2_norm");
  return residual === null ? null : `relres ${residual.toExponential(3)}`;
}

function frequencyProgressJsonOverallPercent(
  progressJson: string | null | undefined,
): number | null {
  const payload = parseJsonRecord(progressJson);
  const completed = numberFromRecord(payload, "completed_frequency_points");
  const total = numberFromRecord(payload, "total_frequency_points");
  const frequencyIndex = numberFromRecord(payload, "native_frequency_index");
  const solveFraction = numberFromRecord(
    payload,
    "native_current_frequency_solve_fraction",
  );
  if (
    completed === null ||
    total === null ||
    frequencyIndex === null ||
    solveFraction === null ||
    total <= 0
  ) {
    return null;
  }
  const completedBeforeCurrent = Math.min(
    Math.max(0, completed),
    Math.max(0, frequencyIndex),
  );
  return Math.max(
    0,
    Math.min(
      100,
      ((completedBeforeCurrent + Math.max(0, Math.min(1, solveFraction))) /
        total) *
        100,
    ),
  );
}

function frequencyProgressSolutionLabel(pointLabel: string | null): string | null {
  if (!pointLabel) return null;
  const match = pointLabel.match(/^point\s+(\d+)\/(\d+)$/i);
  if (!match) return null;
  return `solution ${match[1]}/${match[2]}`;
}

function demagModeLabel(value: string): string {
  const normalized = value.trim().toLowerCase();
  if (normalized === "periodic_airbox_k0") return "periodic airbox demag";
  if (normalized === "floquet_airbox") return "Floquet airbox demag";
  if (normalized === "enabled") return "demag";
  return `${normalized.replaceAll("_", " ")} demag`;
}

function parseJsonRecord(value: string | null | undefined): Record<string, unknown> | null {
  if (!value) return null;
  try {
    const parsed = JSON.parse(value);
    return asRecord(parsed);
  } catch {
    return null;
  }
}

function numberFromRecord(
  record: Record<string, unknown> | null,
  key: string,
): number | null {
  const value = record?.[key];
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function collectFrequenciesHz(value: unknown): number[] {
  if (!value || typeof value !== "object") return [];
  if (Array.isArray(value)) {
    return value.flatMap(collectFrequenciesHz);
  }

  const record = value as Record<string, unknown>;
  const direct = record.frequency_hz;
  const fromDirect =
    typeof direct === "number" && Number.isFinite(direct) ? [direct] : [];
  const fromArrays = ["frequencies_hz", "frequency_hz_values"]
    .flatMap((key) => {
      const item = record[key];
      return Array.isArray(item)
        ? item.filter(
            (entry): entry is number =>
              typeof entry === "number" && Number.isFinite(entry),
          )
        : [];
    });
  const nested = ["points", "samples", "data"]
    .flatMap((key) => collectFrequenciesHz(record[key]));
  return [...fromDirect, ...fromArrays, ...nested];
}

function resolveLiveSampleForStatus(
  status: FooterTelemetryStatus | null | undefined,
  liveSample: FooterLiveScalarSample | null | undefined,
  terminalRun = isTerminalFooterSolverState(status?.solver.state),
): FooterLiveScalarSample | null {
  if (!liveSample || !status?.sessionId || !status.run?.run_id) return null;
  if (
    !liveSample.requestScopeEpoch ||
    liveSample.requestScopeEpoch !== status.requestScopeEpoch ||
    liveSample.sessionId !== status.sessionId ||
    liveSample.runId !== status.run.run_id
  ) {
    return null;
  }
  const rowStep = scalarSampleNumber(liveSample.row, "step");
  const sampleStep = rowStep ?? liveSample.step;
  if (rowStep !== null && rowStep !== liveSample.step) return null;
  if (
    terminalRun &&
    Number.isFinite(status.run.solver_steps) &&
    Number.isFinite(sampleStep) &&
    sampleStep !== status.run.solver_steps
  ) {
    return null;
  }
  return liveSample;
}

function describeFooterSolverAlgorithm(
  algorithm: FooterRelaxationAlgorithm | null,
  integrator: string | null | undefined,
  stageMethod: string | null,
): { detail: string; value: string } | null {
  if (stageMethod?.trim().toLowerCase() === "heun_dynamics_settle") {
    return {
      detail: "Landau–Lifshitz–Gilbert overdamped with Heun integrator",
      value: "LLG + HEUN",
    };
  }
  switch (algorithm) {
    case "projected_gradient_bb":
      return { detail: "Barzilai–Borwein direct minimizer", value: "BB" };
    case "nonlinear_cg":
      return { detail: "Nonlinear conjugate-gradient direct minimizer", value: "NCG" };
    case "tangent_plane_implicit":
      return { detail: "Tangent-plane implicit direct minimizer", value: "TPI" };
    case "llg_overdamped": {
      const activeIntegrator = integrator?.trim() || null;
      return {
        detail: activeIntegrator
          ? `Landau–Lifshitz–Gilbert overdamped with ${activeIntegrator} integrator`
          : "Landau–Lifshitz–Gilbert overdamped",
        value: activeIntegrator ? `LLG + ${activeIntegrator.toUpperCase()}` : "LLG",
      };
    }
    default: {
      const runtimeIntegrator = integrator?.trim() || null;
      return runtimeIntegrator
        ? {
            detail: `Runtime integrator ${runtimeIntegrator}`,
            value: runtimeIntegrator.toUpperCase(),
          }
        : null;
    }
  }
}

function isTerminalFooterSolverState(value: unknown): boolean {
  if (typeof value !== "string") return false;
  return TERMINAL_FOOTER_SOLVER_STATES.has(value.trim().toLowerCase());
}

function performanceAttemptReference(
  performance: RunPerformanceResource | null | undefined,
): FooterScalarAttemptReference | null {
  if (!performance || !performance.run_id || !performance.task_id ||
      !performance.step_id || !performance.attempt_id ||
      !Number.isSafeInteger(performance.ownership_epoch) ||
      (performance.ownership_epoch ?? -1) < 0) return null;
  return {
    run_id: performance.run_id,
    task_id: performance.task_id,
    step_id: performance.step_id,
    attempt_id: performance.attempt_id,
    ownership_epoch: performance.ownership_epoch!,
  };
}

function sameFooterAttempt(
  expected: FooterScalarAttemptReference,
  observed: NonNullable<ScalarWindowResource["series"]>,
): boolean {
  return expected.run_id === observed.run_id &&
    expected.task_id === observed.task_id &&
    expected.step_id === observed.step_id &&
    expected.attempt_id === observed.attempt_id &&
    expected.ownership_epoch === observed.ownership_epoch;
}

function scalarResourceTimeSource(
  sample: ReturnType<typeof resolveFooterScalarResourceSample>,
  selected: boolean,
): string {
  if (!selected || !sample) return "Live scalar sample";
  const attemptId = sample.series?.attempt_id;
  return attemptId
    ? `Accepted scalar observation · Attempt ${attemptId}`
    : "Accepted scalar observation";
}

function performanceFreshness(runtimePhase: {
  performanceStatus?: ResourceResult<RunPerformanceResource>["status"];
  performanceRefreshFailed?: boolean;
} | undefined): string {
  if (runtimePhase?.performanceRefreshFailed) return " · last observed; refresh unavailable";
  if (runtimePhase?.performanceStatus && runtimePhase.performanceStatus !== "ready") {
    return " · last observed; updating";
  }
  return "";
}

export type FooterTelemetryGroup = "runtime" | "solver" | "magnetization" | "energy";

function metricGroup(id: string): FooterTelemetryGroup {
  if (id.startsWith("energy-")) return "energy";
  if (id === "avg-mx" || id === "avg-my" || id === "avg-mz" || id === "avg-m") return "magnetization";
  if (id === "solver-progress" || id === "step" || id === "dt" || id === "active-solver" || id === "solver-error" || id === "solver-max-error" || id === "max-torque") return "solver";
  return "runtime";
}

function finiteOrNull(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function objectNumber(value: unknown, key: string): number | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const item = (value as Record<string, unknown>)[key];
  return typeof item === "number" && Number.isFinite(item) ? item : null;
}

function formatDuration(seconds: number | null | undefined): string {
  if (typeof seconds !== "number" || !Number.isFinite(seconds)) return "—";

  const elapsedSeconds = Math.max(0, seconds);
  if (elapsedSeconds < 60) return `${elapsedSeconds.toFixed(3)} s`;

  const totalSeconds = Math.floor(elapsedSeconds);
  const hours = Math.floor(totalSeconds / 3_600);
  const minutes = Math.floor((totalSeconds % 3_600) / 60);
  const remainingSeconds = (elapsedSeconds % 60).toFixed(3).padStart(6, "0");
  return hours > 0
    ? `${hours}h ${String(minutes).padStart(2, "0")}m ${remainingSeconds}s`
    : `${minutes}m ${remainingSeconds}s`;
}

function formatFixed(
  value: number | null | undefined,
  digits: number,
  fallback: string,
): string {
  return typeof value === "number" && Number.isFinite(value)
    ? value.toFixed(digits)
    : fallback;
}

function formatInteger(value: number | null | undefined): string {
  return typeof value === "number" && Number.isFinite(value)
    ? INTEGER_FORMAT.format(value)
    : "—";
}

function formatFrequencyGHz(valueHz: number): string {
  return `${(valueHz / 1.0e9).toFixed(3)} GHz`;
}

const SIMULATION_TIME_PREFIX_BY_EXPONENT: Readonly<Record<number, string>> = {
  [-15]: "f",
  [-12]: "p",
  [-9]: "n",
  [-6]: "µ",
  [-3]: "m",
  0: "",
  3: "k",
  6: "M",
  9: "G",
  12: "T",
};
const SIMULATION_TIME_NUMBER_FORMAT = new Intl.NumberFormat("en-US", {
  maximumSignificantDigits: 6,
  notation: "standard",
  useGrouping: false,
});

function formatFooterSimulationTime(seconds: number | null | undefined): {
  value: string;
  unit?: string;
} {
  if (typeof seconds !== "number" || !Number.isFinite(seconds)) return { value: "—" };
  if (seconds === 0) return { value: "0", unit: "s" };

  const rawExponent = Math.floor(Math.log10(Math.abs(seconds)) / 3) * 3;
  let exponent = Math.max(-15, Math.min(12, rawExponent));
  let rounded = Number((seconds / 10 ** exponent).toPrecision(6));
  if (Math.abs(rounded) >= 1_000 && exponent < 12) {
    exponent += 3;
    rounded = Number((seconds / 10 ** exponent).toPrecision(6));
  }
  return {
    value: SIMULATION_TIME_NUMBER_FORMAT.format(rounded),
    unit: `${SIMULATION_TIME_PREFIX_BY_EXPONENT[exponent] ?? ""}s`,
  };
}

function formatScientific(
  value: number | null | undefined,
  fallback: string,
): string {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  if (Math.abs(value) >= 1e-2 && Math.abs(value) < 1e4) {
    return COMPACT_DECIMAL_FORMAT.format(value);
  }
  return value.toExponential(6);
}

function formatTorqueTelemetry(valueT: number | null | undefined): string {
  return typeof valueT === "number" && Number.isFinite(valueT)
    ? formatTorqueT(valueT)
    : "—";
}

function formatBoolean(value: boolean | null | undefined): string {
  if (value === true) return "yes";
  if (value === false) return "no";
  return "unknown";
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

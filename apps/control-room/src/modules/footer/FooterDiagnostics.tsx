"use client";

import {
  AlertTriangle,
  ArrowDownToLine,
  ChevronDown,
  ChevronUp,
  CircleAlert,
  Clipboard,
  ClipboardCheck,
  Cpu,
  FileText,
  Gauge,
  Info,
  Power,
  RotateCcw,
  Search,
  Server,
  Timer,
  Trash2,
  X,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { DIAGNOSTICS_SOLVER_PROFILE_PATH } from "@/kernel/api/apiPaths";
import type {
  CpuTelemetryResource,
  EngineLogResource,
  GpuTelemetryResource,
  PlatformGpuInventoryResource,
  SolverProfileResource,
} from "@/kernel/api/apiTypes";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import { usePlatformGpuInventoryResource } from "@/kernel/resources/runtimeExplorerResources";
import {
  useCpuTelemetryResource,
  useEngineLogResource,
  useGpuTelemetryResource,
  useRunPerformanceResource,
  useSolverProfileResource,
} from "@/kernel/resources/studyRuntimeResources";
import {
  SESSION_STATUS_RESOURCE_KEY,
  useSessionStatusSelector,
} from "@/kernel/resources/useSessionStatus";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";

import {
  AutomaticPerformancePanel,
  type RunPerformanceResourceState,
} from "./AutomaticPerformancePanel";
import {
  buildCpuHardwareCardModel,
  buildEngineLogRows,
  buildGpuHardwareCardModel,
  buildSolverProfilePanelModel,
  buildSolverTracePanelModel,
  buildTimestepQualificationPanelModel,
  countEngineLogLevels,
  filterEngineLogRows,
  isEngineLogPinnedToBottom,
  isSolverProfilerActive,
  resolveEngineSecondaryPanels,
  serializeEngineDiagnosticsSnapshot,
  serializeEngineLogRows,
  serializeSolverProfileRows,
  titleCase,
  formatNs,
  type EngineBadgeTone,
  type EngineLogFilterState,
  type EngineLogLevelFilter,
  type EngineLogRow,
  type HardwareMeterTone,
  type SolverTracePanelModel,
} from "./FooterDiagnostics.model";

type CopyFeedbackState = "copied" | "failed" | "idle";

const TALL_DOCK_THRESHOLD_PX = 380;

const DEFAULT_LOG_FILTERS: EngineLogFilterState = {
  level: "all",
  query: "",
};

const SOLVER_PROFILER_COMMAND_ID = "diagnostics.toggle-solver-profiler";

export function FooterDiagnostics() {
  const kernel = useKernel();
  const engineLog = useEngineLogResource();
  const cpu = useCpuTelemetryResource();
  const gpu = useGpuTelemetryResource();
  const platformGpus = usePlatformGpuInventoryResource();
  const solverProfile = useSolverProfileResource();
  const runPerformance = useRunPerformanceResource();
  const sessionStatus = useSessionStatusSelector((state) => state.data);
  const [profilerToggleBusy, setProfilerToggleBusy] = useState(false);

  const profilerCommandContext = useMemo(
    () =>
      kernel.commands
        ? createCommandContext("workspace", kernel, {
            resourceData: {
              [SESSION_STATUS_RESOURCE_KEY]: sessionStatus,
              [DIAGNOSTICS_SOLVER_PROFILE_PATH]: solverProfile.data,
            },
            sourceDetail: "footer-engine-diagnostics",
          })
        : null,
    [kernel, sessionStatus, solverProfile.data],
  );

  const profilerCommand =
    kernel.commands?.get(SOLVER_PROFILER_COMMAND_ID) ?? null;
  const canToggleProfiler = Boolean(
    profilerCommand &&
      profilerCommandContext &&
      kernel.commands.isEnabled(
        SOLVER_PROFILER_COMMAND_ID,
        profilerCommandContext,
      ),
  );
  const profilerDisabledReason = !profilerCommand
    ? "Solver profiler control is unavailable."
    : !profilerCommandContext || canToggleProfiler
      ? null
      : (profilerCommand.disabledReason?.(profilerCommandContext) ??
        "Session status is unavailable.");

  const handleToggleProfiler = useCallback(async (): Promise<string | null> => {
    if (!profilerCommandContext || !canToggleProfiler || profilerToggleBusy) {
      return null;
    }
    setProfilerToggleBusy(true);
    try {
      const result = await kernel.commands.execute(
        SOLVER_PROFILER_COMMAND_ID,
        profilerCommandContext,
      );
      return result?.message ?? null;
    } finally {
      setProfilerToggleBusy(false);
    }
  }, [canToggleProfiler, kernel.commands, profilerCommandContext, profilerToggleBusy]);

  return (
    <FooterDiagnosticsView
      canToggleProfiler={canToggleProfiler}
      cpuData={cpu.data}
      engineLogData={engineLog.data}
      gpuData={gpu.data}
      platformGpusData={platformGpus.data}
      onToggleProfiler={handleToggleProfiler}
      profilerDisabledReason={profilerDisabledReason}
      profilerToggleBusy={profilerToggleBusy}
      runPerformance={runPerformance}
      solverProfileData={solverProfile.data}
    />
  );
}

export interface FooterDiagnosticsViewProps {
  canToggleProfiler: boolean;
  cpuData: CpuTelemetryResource | null | undefined;
  engineLogData: EngineLogResource | null | undefined;
  gpuData: GpuTelemetryResource | null | undefined;
  initialTallDock?: boolean;
  onToggleProfiler?: () => Promise<string | null> | void;
  platformGpusData?: PlatformGpuInventoryResource | null;
  profilerDisabledReason: string | null;
  profilerToggleBusy?: boolean;
  runPerformance: RunPerformanceResourceState;
  solverProfileData: SolverProfileResource | null | undefined;
}

export function FooterDiagnosticsView({
  canToggleProfiler,
  cpuData,
  engineLogData,
  gpuData,
  initialTallDock = false,
  onToggleProfiler,
  platformGpusData = null,
  profilerDisabledReason,
  profilerToggleBusy = false,
  runPerformance,
  solverProfileData,
}: FooterDiagnosticsViewProps) {
  const paneRef = useRef<HTMLDivElement | null>(null);
  const logScrollRef = useRef<HTMLDivElement | null>(null);
  const copyTimersRef = useRef<Record<string, number | null>>({
    log: null,
    profile: null,
    snapshot: null,
  });

  const [isTallDock, setIsTallDock] = useState(initialTallDock);
  const [userLogOverride, setUserLogOverride] = useState<boolean | null>(null);
  const [userProfilerOverride, setUserProfilerOverride] = useState<
    boolean | null
  >(null);
  const [logFilters, setLogFilters] =
    useState<EngineLogFilterState>(DEFAULT_LOG_FILTERS);
  const [clearedBeforeCount, setClearedBeforeCount] = useState(0);
  const [autoScroll, setAutoScroll] = useState(true);
  const [profileCopyStatus, setProfileCopyStatus] =
    useState<CopyFeedbackState>("idle");
  const [logCopyStatus, setLogCopyStatus] =
    useState<CopyFeedbackState>("idle");
  const [snapshotCopyStatus, setSnapshotCopyStatus] =
    useState<CopyFeedbackState>("idle");
  const [liveAnnouncement, setLiveAnnouncement] = useState("");

  useEffect(() => {
    const timers = copyTimersRef.current;
    return () => {
      for (const timerId of Object.values(timers)) {
        if (timerId !== null) window.clearTimeout(timerId);
      }
    };
  }, []);

  useEffect(() => {
    const node = paneRef.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (!entry) return;
      setIsTallDock(entry.contentRect.height >= TALL_DOCK_THRESHOLD_PX);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  const announce = useCallback((message: string) => {
    setLiveAnnouncement("");
    if (typeof window !== "undefined" && typeof window.requestAnimationFrame === "function") {
      window.requestAnimationFrame(() => setLiveAnnouncement(message));
    } else {
      setLiveAnnouncement(message);
    }
  }, []);

  const scheduleCopyReset = useCallback(
    (key: "log" | "profile" | "snapshot", setter: (value: CopyFeedbackState) => void) => {
      const existing = copyTimersRef.current[key];
      if (existing !== null) window.clearTimeout(existing);
      copyTimersRef.current[key] = window.setTimeout(() => {
        setter("idle");
        copyTimersRef.current[key] = null;
      }, 2000);
    },
    [],
  );

  const rawEntries = useMemo(
    () => engineLogData?.entries ?? [],
    [engineLogData?.entries],
  );
  const effectiveClearedCount =
    clearedBeforeCount > 0 && clearedBeforeCount <= rawEntries.length
      ? clearedBeforeCount
      : 0;
  const activeLogRows = useMemo(
    () => buildEngineLogRows(rawEntries, effectiveClearedCount),
    [effectiveClearedCount, rawEntries],
  );
  const logCounts = useMemo(
    () => countEngineLogLevels(activeLogRows),
    [activeLogRows],
  );
  const visibleLogRows = useMemo(
    () => filterEngineLogRows(activeLogRows, logFilters),
    [activeLogRows, logFilters],
  );
  const hasLogSources = useMemo(
    () => activeLogRows.some((row) => Boolean(row.source || row.phaseId)),
    [activeLogRows],
  );

  const cpuCard = useMemo(() => buildCpuHardwareCardModel(cpuData), [cpuData]);
  const gpuCard = useMemo(
    () => buildGpuHardwareCardModel(gpuData, platformGpusData),
    [gpuData, platformGpusData],
  );
  const profileModel = useMemo(
    () => buildSolverProfilePanelModel(solverProfileData),
    [solverProfileData],
  );
  const traceModel = useMemo(
    () => buildSolverTracePanelModel(solverProfileData),
    [solverProfileData],
  );
  const timestepQualificationModel = useMemo(
    () => buildTimestepQualificationPanelModel(solverProfileData),
    [solverProfileData],
  );
  const profilerActive = isSolverProfilerActive(solverProfileData);

  const secondaryState = resolveEngineSecondaryPanels({
    hasTimestepWarning: Boolean(timestepQualificationModel?.warning),
    isTallDock,
    logEntryCount: activeLogRows.length,
    profilerActive,
    profilerSampleCount: profileModel.sampleCount,
    userLogOverride,
    userProfilerOverride,
  });

  useEffect(() => {
    if (!secondaryState.logExpanded || !autoScroll) return;
    const scroller = logScrollRef.current;
    if (!scroller) return;
    scroller.scrollTop = scroller.scrollHeight;
  }, [autoScroll, secondaryState.logExpanded, visibleLogRows]);

  const copyProfileRows = async () => {
    try {
      await copyTextToClipboard(serializeSolverProfileRows(profileModel.allRows));
      setProfileCopyStatus("copied");
      announce(
        `Copied ${profileModel.allRows.length} solver profiler rows to clipboard.`,
      );
    } catch {
      setProfileCopyStatus("failed");
      announce("Failed to copy solver profiler table.");
    }
    scheduleCopyReset("profile", setProfileCopyStatus);
  };

  const copyVisibleLogs = async () => {
    try {
      await copyTextToClipboard(serializeEngineLogRows(visibleLogRows));
      setLogCopyStatus("copied");
      announce(`Copied ${visibleLogRows.length} engine log entries to clipboard.`);
    } catch {
      setLogCopyStatus("failed");
      announce("Failed to copy engine log entries.");
    }
    scheduleCopyReset("log", setLogCopyStatus);
  };

  const copyDiagnosticsSnapshot = async () => {
    try {
      const snapshot = serializeEngineDiagnosticsSnapshot({
        cpu: cpuData,
        engineLogRows: activeLogRows,
        gpu: gpuData,
        performance: runPerformance.data,
        profile: solverProfileData,
      });
      await copyTextToClipboard(snapshot);
      setSnapshotCopyStatus("copied");
      announce("Engine diagnostics snapshot copied to clipboard.");
    } catch {
      setSnapshotCopyStatus("failed");
      announce("Failed to copy engine diagnostics snapshot.");
    }
    scheduleCopyReset("snapshot", setSnapshotCopyStatus);
  };

  const handleClearLogView = () => {
    if (rawEntries.length === 0) return;
    setClearedBeforeCount(rawEntries.length);
    setLogFilters(DEFAULT_LOG_FILTERS);
    announce(`Cleared ${activeLogRows.length} engine log entries from view.`);
  };

  const handleRestoreLogView = () => {
    setClearedBeforeCount(0);
    announce(`Restored ${rawEntries.length} engine log entries.`);
  };

  const handleProfilerToggleClick = async () => {
    if (!onToggleProfiler) return;
    const message = await onToggleProfiler();
    if (message) {
      announce(message);
    } else {
      announce(
        profilerActive
          ? "Solver profiler disabled."
          : "Solver profiler enabled.",
      );
    }
    if (!profilerActive) {
      setUserProfilerOverride(true);
    }
  };

  const logBadgeTone: EngineBadgeTone =
    logCounts.error > 0
      ? "danger"
      : logCounts.warn > 0
        ? "warning"
        : activeLogRows.length > 0
          ? "info"
          : "neutral";

  const profilerBadgeTone: EngineBadgeTone = timestepQualificationModel?.warning
    ? "warning"
    : profilerActive
      ? "live"
      : profileModel.sampleCount > 0
        ? "accent"
        : "neutral";

  const profilerTrayBadgeText = profilerActive
    ? `${profileModel.sampleCount} samples`
    : profileModel.sampleCount > 0
      ? `${titleCase(profileModel.state)} · ${profileModel.sampleCount}`
      : titleCase(profileModel.state);

  const hasActiveLogFilter =
    logFilters.level !== "all" || logFilters.query.trim().length > 0;

  return (
    <div
      ref={paneRef}
      className="fm-footer-pane fm-footer-diagnostics"
      data-dock-layout={isTallDock ? "tall" : "compact"}
      data-secondary-count={secondaryState.openCount}
    >
      <div
        className="fm-footer-live-region"
        role="status"
        aria-live="polite"
        aria-atomic="true"
      >
        {liveAnnouncement}
      </div>

      <div className="fm-footer-diagnostics__workspace fm-footer-scroll">
        <div className="fm-footer-diagnostics__grid">
          <AutomaticPerformancePanel
            isTallDock={isTallDock}
            onAnnounce={announce}
            resource={runPerformance}
          />

          <div className="fm-footer-diagnostics__hardware fm-footer-scroll">
            <section
              className="fm-footer-card fm-footer-diagnostics__hardware-card"
              data-category="hardware"
              aria-label="CPU telemetry"
            >
              <div className="fm-footer-card__header">
                <span className="fm-footer-card__title">
                  <span className="fm-footer-card__dot" aria-hidden="true" />
                  <Cpu size={13} aria-hidden="true" />
                  <span>CPU</span>
                </span>
                <div className="fm-footer-card__meta">
                  <span
                    className="fm-footer-badge"
                    data-tone={cpuCard.statusTone}
                  >
                    <span
                      className="fm-footer-diagnostics__status-dot"
                      data-tone={cpuCard.statusTone}
                      aria-hidden="true"
                    />
                    {titleCase(cpuCard.status)}
                  </span>
                </div>
              </div>
              <div className="fm-footer-card__body fm-footer-scroll fm-footer-diagnostics__hw-body">
                {cpuCard.available ? (
                  <>
                    <div
                      className="fm-footer-diagnostics__device-name"
                      tabIndex={0}
                      title={cpuCard.modelName}
                    >
                      <Server size={12} aria-hidden="true" />
                      <span>{cpuCard.modelName}</span>
                    </div>
                    <div className="fm-footer-diagnostics__meters">
                      <HardwareMeterRow
                        label="Host CPU"
                        percent={cpuCard.hostUtilizationPercent}
                        tone={cpuCard.hostUtilizationTone}
                        valueLabel={cpuCard.hostUtilizationLabel}
                      />
                      <HardwareMeterRow
                        label="Host RAM"
                        percent={cpuCard.memoryPercent}
                        tone={cpuCard.memoryTone}
                        valueLabel={`${cpuCard.memoryCompactLabel} (${cpuCard.memoryPercent}%)`}
                        valueTitle={cpuCard.memoryExactLabel}
                      />
                    </div>
                    <dl
                      className="fm-footer-diagnostics__hw-meta"
                      aria-label="CPU process telemetry"
                    >
                      <div className="fm-footer-kv-row">
                        <dt className="fm-footer-kv-row__label">API</dt>
                        <dd className="fm-footer-kv-row__value">
                          {cpuCard.processCpuLabel}
                        </dd>
                      </div>
                      <div className="fm-footer-kv-row">
                        <dt className="fm-footer-kv-row__label">RSS</dt>
                        <dd
                          className="fm-footer-kv-row__value"
                          title={cpuCard.processRssExactLabel}
                        >
                          {cpuCard.processRssCompactLabel}
                        </dd>
                      </div>
                      <div className="fm-footer-kv-row">
                        <dt className="fm-footer-kv-row__label">Threads</dt>
                        <dd
                          className="fm-footer-kv-row__value"
                          title={`${cpuCard.processThreads} process threads / ${cpuCard.logicalCpus} logical CPUs`}
                        >
                          {cpuCard.threadsLabel}
                        </dd>
                      </div>
                      {cpuCard.loadAverageLabel ? (
                        <div className="fm-footer-kv-row fm-footer-diagnostics__hw-meta-wide">
                          <dt className="fm-footer-kv-row__label">Load avg</dt>
                          <dd className="fm-footer-kv-row__value">
                            {cpuCard.loadAverageLabel}
                          </dd>
                        </div>
                      ) : null}
                    </dl>
                  </>
                ) : (
                  <div className="fm-footer-empty-strip" role="status">
                    <span>{cpuCard.reason ?? "CPU telemetry pending."}</span>
                  </div>
                )}
              </div>
            </section>

            <section
              className="fm-footer-card fm-footer-diagnostics__hardware-card"
              data-category="hardware"
              aria-label="GPU telemetry"
            >
              <div className="fm-footer-card__header">
                <span className="fm-footer-card__title">
                  <span className="fm-footer-card__dot" aria-hidden="true" />
                  <Gauge size={13} aria-hidden="true" />
                  <span>GPU</span>
                </span>
                <div className="fm-footer-card__meta">
                  {gpuCard.devices.length === 1 &&
                  gpuCard.devices[0]?.temperatureLabel ? (
                    <span className="fm-footer-diagnostics__hw-temp">
                      {gpuCard.devices[0].temperatureLabel}
                    </span>
                  ) : null}
                  <span
                    className="fm-footer-badge"
                    data-tone={gpuCard.statusTone}
                  >
                    <span
                      className="fm-footer-diagnostics__status-dot"
                      data-tone={gpuCard.statusTone}
                      aria-hidden="true"
                    />
                    {titleCase(gpuCard.status)}
                  </span>
                </div>
              </div>
              <div className="fm-footer-card__body fm-footer-scroll fm-footer-diagnostics__hw-body">
                {gpuCard.devices.length > 0 ? (
                  <div className="fm-footer-diagnostics__gpu-list">
                    {gpuCard.devices.map((device) => (
                      <div
                        className="fm-footer-diagnostics__gpu-item"
                        key={`${device.index}-${device.name}`}
                      >
                        <div
                          className="fm-footer-diagnostics__device-name"
                          tabIndex={0}
                          title={device.archCompatibilityReason ?? device.name}
                        >
                          <Server size={12} aria-hidden="true" />
                          <span>{device.name}</span>
                          {device.archLabel ? (
                            <span
                              className="fm-footer-badge"
                              data-tone={device.archCompatible === false ? "danger" : "neutral"}
                            >
                              {device.archLabel}
                              {device.archCompatible === false ? " incompatible" : ""}
                            </span>
                          ) : null}
                          {device.reservationLabel ? (
                            <span className="fm-footer-badge" data-tone="warning">
                              {device.reservationLabel}
                            </span>
                          ) : null}
                        </div>
                        <div className="fm-footer-diagnostics__meters">
                          <HardwareMeterRow
                            label="GPU Load"
                            percent={device.utilizationPercent}
                            tone={device.utilizationTone}
                            valueLabel={device.utilizationLabel}
                          />
                          <HardwareMeterRow
                            label="VRAM"
                            percent={device.memoryPercent}
                            tone={device.memoryTone}
                            valueLabel={`${device.memoryCompactLabel} (${device.memoryPercent}%)`}
                            valueTitle={device.memoryExactLabel}
                          />
                        </div>
                        <dl
                          className="fm-footer-diagnostics__hw-meta"
                          aria-label={`${device.name} details`}
                        >
                          <div className="fm-footer-kv-row">
                            <dt className="fm-footer-kv-row__label">VRAM raw</dt>
                            <dd className="fm-footer-kv-row__value">
                              {device.memoryExactLabel}
                            </dd>
                          </div>
                          {device.memoryControllerLabel ? (
                            <div className="fm-footer-kv-row">
                              <dt className="fm-footer-kv-row__label">Mem bus</dt>
                              <dd className="fm-footer-kv-row__value">
                                {device.memoryControllerLabel}
                              </dd>
                            </div>
                          ) : null}
                          {device.temperatureLabel &&
                          gpuCard.devices.length > 1 ? (
                            <div className="fm-footer-kv-row">
                              <dt className="fm-footer-kv-row__label">Temp</dt>
                              <dd className="fm-footer-kv-row__value">
                                {device.temperatureLabel}
                              </dd>
                            </div>
                          ) : null}
                        </dl>
                      </div>
                    ))}
                  </div>
                ) : (
                  <div className="fm-footer-empty-strip" role="status">
                    <span>{gpuCard.reason ?? "GPU telemetry pending."}</span>
                  </div>
                )}
              </div>
            </section>
          </div>

          {secondaryState.logExpanded ? (
            <section
              id="fm-engine-log-panel"
              className="fm-footer-card fm-footer-diagnostics__secondary-panel fm-footer-diagnostics__log-panel"
              data-category="diagnostics"
              aria-label="Engine log"
            >
              <div className="fm-footer-card__header">
                <span className="fm-footer-card__title">
                  <span className="fm-footer-card__dot" aria-hidden="true" />
                  <FileText size={13} aria-hidden="true" />
                  <span>Engine Log</span>
                </span>
                <div className="fm-footer-card__meta">
                  <span
                    className="fm-footer-badge"
                    data-tone={logBadgeTone}
                  >
                    {hasActiveLogFilter
                      ? `${visibleLogRows.length} / ${activeLogRows.length}`
                      : `${activeLogRows.length} entries`}
                  </span>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="fm-footer-diagnostics__collapse-btn"
                    aria-label="Collapse Engine Log"
                    title="Collapse Engine Log"
                    onClick={() => setUserLogOverride(false)}
                  >
                    <X size={13} aria-hidden="true" />
                  </Button>
                </div>
              </div>

              <div
                className="fm-footer-toolbar fm-footer-diagnostics__log-toolbar"
                role="toolbar"
                aria-label="Engine log controls"
              >
                <div
                  className="fm-footer-toolbar__group"
                  role="group"
                  aria-label="Filter engine log by level"
                >
                  {(
                    [
                      { id: "all", label: "All", count: logCounts.total, tone: undefined },
                      { id: "info", label: "Info", count: logCounts.info, tone: undefined },
                      { id: "warn", label: "Warn", count: logCounts.warn, tone: "warning" as const },
                      { id: "error", label: "Error", count: logCounts.error, tone: "danger" as const },
                      ...(logCounts.debug > 0
                        ? [{ id: "debug" as const, label: "Debug", count: logCounts.debug, tone: undefined }]
                        : []),
                    ] as const
                  ).map((chip) => (
                    <button
                      key={chip.id}
                      type="button"
                      className="fm-footer-chip"
                      aria-pressed={logFilters.level === chip.id}
                      data-level={chip.id}
                      data-tone={chip.tone}
                      onClick={() =>
                        setLogFilters((current) => ({
                          ...current,
                          level: chip.id as EngineLogLevelFilter,
                        }))
                      }
                    >
                      <span>{chip.label}</span>
                      {chip.id !== "all" && chip.count > 0 ? (
                        <span className="fm-footer-diagnostics__chip-count">
                          {chip.count}
                        </span>
                      ) : null}
                    </button>
                  ))}
                </div>

                <div className="fm-footer-search__wrap fm-footer-diagnostics__search-wrap">
                  <Search
                    size={12}
                    aria-hidden="true"
                    className="fm-footer-search__icon"
                  />
                  <input
                    type="search"
                    className="fm-footer-search"
                    aria-label="Search engine log"
                    placeholder="Filter logs…"
                    value={logFilters.query}
                    onChange={(event) => {
                      const query = event.currentTarget.value;
                      setLogFilters((current) => ({
                        ...current,
                        query,
                      }));
                    }}
                  />
                  {logFilters.query.length > 0 ? (
                    <button
                      type="button"
                      className="fm-footer-search__clear"
                      aria-label="Clear engine log search"
                      onClick={() =>
                        setLogFilters((current) => ({ ...current, query: "" }))
                      }
                    >
                      <X size={11} aria-hidden="true" />
                    </button>
                  ) : null}
                </div>

                <span
                  className="fm-footer-toolbar__sep"
                  role="separator"
                  aria-orientation="vertical"
                />

                <div
                  className="fm-footer-toolbar__group"
                  role="group"
                  aria-label="Engine log actions"
                >
                  <button
                    type="button"
                    className="fm-footer-chip"
                    aria-pressed={autoScroll}
                    title={
                      autoScroll
                        ? "Auto-scroll to latest log entries is on"
                        : "Auto-scroll paused; click to jump to latest"
                    }
                    onClick={() => {
                      const next = !autoScroll;
                      setAutoScroll(next);
                      if (next && logScrollRef.current) {
                        logScrollRef.current.scrollTop =
                          logScrollRef.current.scrollHeight;
                      }
                    }}
                  >
                    <ArrowDownToLine size={12} aria-hidden="true" />
                    <span>{autoScroll ? "Follow" : "Paused"}</span>
                  </button>

                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label="Copy visible engine log entries"
                    title={`Copy ${visibleLogRows.length} visible engine log entries`}
                    disabled={visibleLogRows.length === 0}
                    onClick={copyVisibleLogs}
                  >
                    {logCopyStatus === "copied" ? (
                      <ClipboardCheck size={13} aria-hidden="true" />
                    ) : (
                      <Clipboard size={13} aria-hidden="true" />
                    )}
                  </Button>

                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label="Clear engine log view"
                    title="Clear current entries from view"
                    disabled={activeLogRows.length === 0}
                    onClick={handleClearLogView}
                  >
                    <Trash2 size={13} aria-hidden="true" />
                  </Button>

                  {effectiveClearedCount > 0 ? (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      aria-label={`Restore ${effectiveClearedCount} cleared engine log entries`}
                      onClick={handleRestoreLogView}
                    >
                      <RotateCcw size={12} aria-hidden="true" />
                      <span>Show all</span>
                    </Button>
                  ) : null}
                </div>
              </div>

              <div className="fm-footer-card__body fm-footer-diagnostics__log-body">
                {visibleLogRows.length > 0 ? (
                  <div
                    ref={logScrollRef}
                    role="region"
                    aria-label="Engine log entries"
                    tabIndex={0}
                    className="fm-footer-diagnostics__table-wrap fm-footer-scroll"
                    onScroll={(event) => {
                      const pinned = isEngineLogPinnedToBottom(
                        event.currentTarget,
                      );
                      setAutoScroll((current) =>
                        current === pinned ? current : pinned,
                      );
                    }}
                  >
                    <table className="fm-footer-diagnostics__log-table">
                      <thead>
                        <tr>
                          <th scope="col">Time</th>
                          <th scope="col">Level</th>
                          {hasLogSources ? <th scope="col">Source</th> : null}
                          <th scope="col">Message</th>
                        </tr>
                      </thead>
                      <tbody>
                        {visibleLogRows.map((entry) => (
                          <EngineLogTableRow
                            entry={entry}
                            key={entry.id}
                            showSource={hasLogSources}
                          />
                        ))}
                      </tbody>
                    </table>
                  </div>
                ) : activeLogRows.length > 0 ? (
                  <div className="fm-footer-empty-strip" role="status">
                    <span>No engine log entries match the active filter.</span>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() => setLogFilters(DEFAULT_LOG_FILTERS)}
                    >
                      Reset filters
                    </Button>
                  </div>
                ) : (
                  <div className="fm-footer-empty-strip" role="status">
                    <span>
                      {effectiveClearedCount > 0
                        ? `View cleared (${effectiveClearedCount} earlier entries hidden).`
                        : "No engine log entries."}
                    </span>
                    {effectiveClearedCount > 0 ? (
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        onClick={handleRestoreLogView}
                      >
                        Restore entries
                      </Button>
                    ) : null}
                  </div>
                )}
              </div>
            </section>
          ) : null}

          {secondaryState.profilerExpanded ? (
            <section
              id="fm-engine-profiler-panel"
              className="fm-footer-card fm-footer-diagnostics__secondary-panel fm-footer-diagnostics__profiler-panel"
              data-category="solver"
              aria-label="FEM solver profiler"
            >
              <div className="fm-footer-card__header">
                <span className="fm-footer-card__title">
                  <span className="fm-footer-card__dot" aria-hidden="true" />
                  <Timer size={13} aria-hidden="true" />
                  <span>Profiler</span>
                </span>
                <div className="fm-footer-card__meta">
                  <span
                    className="fm-footer-badge"
                    data-tone={profilerBadgeTone}
                  >
                    {titleCase(profileModel.state)} · {profileModel.sampleCount}{" "}
                    samples
                  </span>
                  <div
                    className="fm-footer-diagnostics__panel-actions"
                    role="group"
                    aria-label="Profiler actions"
                  >
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      aria-pressed={profilerActive}
                      disabled={!canToggleProfiler || profilerToggleBusy}
                      disabledReason={profilerDisabledReason}
                      onClick={handleProfilerToggleClick}
                    >
                      <Power size={12} aria-hidden="true" />
                      <span>{profilerActive ? "Disable" : "Enable"}</span>
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      aria-label="Copy profiler table to clipboard"
                      title={`Copy ${profileModel.allRows.length} profiler rows to clipboard`}
                      disabled={profileModel.allRows.length === 0}
                      onClick={copyProfileRows}
                    >
                      {profileCopyStatus === "copied" ? (
                        <ClipboardCheck size={13} aria-hidden="true" />
                      ) : (
                        <Clipboard size={13} aria-hidden="true" />
                      )}
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      className="fm-footer-diagnostics__collapse-btn"
                      aria-label="Collapse Profiler"
                      title="Collapse Profiler"
                      onClick={() => setUserProfilerOverride(false)}
                    >
                      <X size={13} aria-hidden="true" />
                    </Button>
                  </div>
                </div>
              </div>

              <div className="fm-footer-card__body fm-footer-scroll fm-footer-diagnostics__profile">
                {timestepQualificationModel ? (
                  <div
                    className={
                      timestepQualificationModel.warning
                        ? "fm-footer-diagnostics__warning"
                        : "fm-footer-diagnostics__threading"
                    }
                    role="status"
                  >
                    {timestepQualificationModel.warning ? (
                      <AlertTriangle size={13} aria-hidden="true" />
                    ) : (
                      <Server size={13} aria-hidden="true" />
                    )}
                    <span>
                      {timestepQualificationModel.label} —{" "}
                      {timestepQualificationModel.detail}
                    </span>
                  </div>
                ) : null}

                {profileModel.rows.length > 0 ? (
                  <>
                    <div className="fm-footer-diagnostics__profile-summary">
                      <div className="fm-footer-diagnostics__threading">
                        <Timer size={12} aria-hidden="true" />
                        <span>{profileModel.rateSummary}</span>
                      </div>
                      <div className="fm-footer-diagnostics__threading">
                        <Cpu size={12} aria-hidden="true" />
                        <span>{profileModel.threadSummary}</span>
                      </div>
                      <div className="fm-footer-diagnostics__threading">
                        <Info size={12} aria-hidden="true" />
                        <span>{profileModel.previewModeSummary}</span>
                      </div>
                    </div>

                    {profileModel.hasSingleThreadWarning ? (
                      <div
                        className="fm-footer-diagnostics__warning"
                        role="status"
                      >
                        <AlertTriangle size={13} aria-hidden="true" />
                        <span>Effective OpenMP thread count is 1.</span>
                      </div>
                    ) : null}

                    {profileModel.rows[0]?.phases.length ? (
                      <div
                        className="fm-footer-diagnostics__phase-stack"
                        role="img"
                        aria-label={`Latest step phase breakdown: ${profileModel.rows[0].phases
                          .map((p) => `${p.label} ${p.percent.toFixed(1)}%`)
                          .join(", ")}`}
                      >
                        {profileModel.rows[0].phases.map((phase, index) => (
                          <span
                            className="fm-footer-diagnostics__phase"
                            data-phase-index={index % 5}
                            key={phase.id}
                            style={{ width: `${phase.percent}%` }}
                            title={`${phase.label}: ${phase.percent.toFixed(1)}%`}
                          />
                        ))}
                      </div>
                    ) : null}

                    <div
                      role="region"
                      aria-label="Last-step profiler phases"
                      tabIndex={0}
                      className="fm-footer-diagnostics__table-wrap fm-footer-scroll"
                    >
                      <table className="fm-footer-diagnostics__profile-table">
                        <caption className="fm-footer-diagnostics__table-caption">
                          Last-step phases (interval aggregates in details below)
                        </caption>
                        <thead>
                          <tr>
                            <th scope="col">Last step</th>
                            <th scope="col">Clock</th>
                            <th scope="col">Span steps</th>
                            <th scope="col">Span wall</th>
                            <th scope="col">Gap total</th>
                            <th scope="col">Gap/step</th>
                            <th scope="col">Total (last step)</th>
                            <th scope="col">Exchange (last step)</th>
                            <th scope="col">Demag (last step)</th>
                            <th scope="col">Demag detail</th>
                            <th scope="col">Setup</th>
                            <th scope="col">Relax prec.</th>
                            <th scope="col">RHS</th>
                            <th scope="col">Preview</th>
                            <th scope="col">Cache</th>
                            <th scope="col">Field copy</th>
                            <th scope="col">Artifact</th>
                            <th scope="col">Finalization</th>
                            <th scope="col">GPU sync</th>
                            <th scope="col">Native</th>
                            <th scope="col">Orchestr.</th>
                            <th scope="col">Missing</th>
                            <th scope="col">Deep clones (last step)</th>
                          </tr>
                        </thead>
                        <tbody>
                          {profileModel.rows.map((row) => (
                            <tr key={row.id}>
                              <td>{row.step}</td>
                              <td>{row.clock}</td>
                              <td>{row.spanSteps}</td>
                              <td>{row.spanWall}</td>
                              <td>{row.gapTotal}</td>
                              <td>{row.gapPerStep}</td>
                              <td>{row.total}</td>
                              <td>{row.exchange}</td>
                              <td>{row.demag}</td>
                              <td>{row.demagDetail}</td>
                              <td>{row.demagSetup}</td>
                              <td>{row.relaxPreconditioner}</td>
                              <td>{row.rhs}</td>
                              <td>{row.preview}</td>
                              <td>{row.cache}</td>
                              <td>{row.fieldCopy}</td>
                              <td>{row.artifact}</td>
                              <td>{row.finalization}</td>
                              <td>{row.gpuSync}</td>
                              <td>{row.nativeFfi}</td>
                              <td>{row.orchestration}</td>
                              <td>{row.missing}</td>
                              <td>{row.deepClones}</td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>

                    <details className="fm-footer-diagnostics__details">
                      <summary className="fm-footer-diagnostics__details-summary">
                        <span>
                          Trace waterfall, publisher &amp; RK/HYPRE timings
                        </span>
                      </summary>
                      <div className="fm-footer-diagnostics__details-body">
                        <div className="fm-footer-diagnostics__threading">
                          <Server size={12} aria-hidden="true" />
                          <span>{profileModel.livePublisherSummary}</span>
                        </div>
                        <div className="fm-footer-diagnostics__threading">
                          <Timer size={12} aria-hidden="true" />
                          <span>{profileModel.windowPhaseSummary}</span>
                        </div>
                        <div className="fm-footer-diagnostics__threading">
                          <Timer size={12} aria-hidden="true" />
                          <span>{profileModel.overheadSummary}</span>
                        </div>
                        <div
                          className="fm-footer-diagnostics__threading"
                          title={profileModel.timingSemanticsTooltip}
                        >
                          <Timer size={12} aria-hidden="true" />
                          <span>
                            RK checkpoint:{" "}
                            {profileModel.timingSummary.rkCheckpoint}
                          </span>
                        </div>
                        <div
                          className="fm-footer-diagnostics__threading"
                          title={profileModel.timingSemanticsTooltip}
                        >
                          <Timer size={12} aria-hidden="true" />
                          <span>
                            HYPRE host API:{" "}
                            {profileModel.timingSummary.hypreHostApi}
                          </span>
                        </div>
                        <div
                          className="fm-footer-diagnostics__threading"
                          title={profileModel.timingSemanticsTooltip}
                        >
                          <Timer size={12} aria-hidden="true" />
                          <span>
                            HYPRE GPU elapsed:{" "}
                            {profileModel.timingSummary.hypreGpuElapsed}
                          </span>
                        </div>
                        <div
                          className="fm-footer-diagnostics__threading"
                          title={profileModel.timingSemanticsTooltip}
                        >
                          <Timer size={12} aria-hidden="true" />
                          <span>
                            Rollback: {profileModel.timingSummary.rollback}
                          </span>
                        </div>
                        <SolverTracePanel model={traceModel} />
                      </div>
                    </details>
                  </>
                ) : (
                  <div className="fm-footer-empty-strip" role="status">
                    <span>
                      {profilerActive
                        ? "Solver profiler is active; waiting for sampled steps."
                        : "Solver profiler is inactive."}
                    </span>
                    {!profilerActive ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        disabled={!canToggleProfiler || profilerToggleBusy}
                        disabledReason={profilerDisabledReason}
                        onClick={handleProfilerToggleClick}
                      >
                        <Power size={12} aria-hidden="true" />
                        <span>Enable profiler</span>
                      </Button>
                    ) : null}
                  </div>
                )}
              </div>
            </section>
          ) : null}
        </div>
      </div>

      <div
        className="fm-footer-tray fm-footer-diagnostics__tray"
        role="toolbar"
        aria-label="Engine diagnostics tools"
      >
        <div
          className="fm-footer-toolbar__group"
          role="group"
          aria-label="Inspectable diagnostic panels"
        >
          <button
            type="button"
            className="fm-footer-pill-toggle"
            aria-expanded={secondaryState.logExpanded}
            aria-controls="fm-engine-log-panel"
            onClick={() =>
              setUserLogOverride((current) =>
                current === null ? !secondaryState.logExpanded : !current,
              )
            }
          >
            <FileText size={12} aria-hidden="true" />
            <span>Engine Log</span>
            <span className="fm-footer-badge" data-tone={logBadgeTone}>
              {activeLogRows.length}
            </span>
            {secondaryState.logExpanded ? (
              <ChevronDown size={12} aria-hidden="true" />
            ) : (
              <ChevronUp size={12} aria-hidden="true" />
            )}
          </button>

          <button
            type="button"
            className="fm-footer-pill-toggle"
            aria-expanded={secondaryState.profilerExpanded}
            aria-controls="fm-engine-profiler-panel"
            onClick={() =>
              setUserProfilerOverride((current) =>
                current === null ? !secondaryState.profilerExpanded : !current,
              )
            }
          >
            <Timer size={12} aria-hidden="true" />
            <span>Profiler</span>
            <span className="fm-footer-badge" data-tone={profilerBadgeTone}>
              {profilerTrayBadgeText}
            </span>
            {secondaryState.profilerExpanded ? (
              <ChevronDown size={12} aria-hidden="true" />
            ) : (
              <ChevronUp size={12} aria-hidden="true" />
            )}
          </button>

          <span
            className="fm-footer-toolbar__sep"
            role="separator"
            aria-orientation="vertical"
          />

          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="fm-footer-diagnostics__profiler-toggle"
            aria-pressed={profilerActive}
            disabled={!canToggleProfiler || profilerToggleBusy}
            disabledReason={profilerDisabledReason}
            onClick={handleProfilerToggleClick}
          >
            <Power size={12} aria-hidden="true" />
            <span>{profilerActive ? "Disable profiler" : "Enable profiler"}</span>
          </Button>
        </div>

        <span className="fm-footer-toolbar__spacer" />

        <div
          className="fm-footer-toolbar__group"
          role="group"
          aria-label="Diagnostics export actions"
        >
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="fm-footer-diagnostics__snapshot-btn"
            aria-label="Copy engine diagnostics snapshot"
            onClick={copyDiagnosticsSnapshot}
          >
            {snapshotCopyStatus === "copied" ? (
              <ClipboardCheck size={12} aria-hidden="true" />
            ) : (
              <Clipboard size={12} aria-hidden="true" />
            )}
            <span>
              {snapshotCopyStatus === "copied"
                ? "Copied"
                : snapshotCopyStatus === "failed"
                  ? "Copy failed"
                  : "Copy snapshot"}
            </span>
          </Button>
        </div>
      </div>
    </div>
  );
}

function HardwareMeterRow({
  label,
  percent,
  tone,
  valueLabel,
  valueTitle,
}: {
  label: string;
  percent: number;
  tone: HardwareMeterTone;
  valueLabel: string;
  valueTitle?: string;
}) {
  return (
    <div className="fm-footer-diagnostics__meter-row">
      <div className="fm-footer-diagnostics__meter-head">
        <span className="fm-footer-diagnostics__meter-label">{label}</span>
        <span
          className="fm-footer-diagnostics__meter-value"
          data-tone={tone}
          title={valueTitle ?? valueLabel}
        >
          {valueLabel}
        </span>
      </div>
      <div
        className="fm-footer-meter"
        role="progressbar"
        aria-label={label}
        aria-valuenow={percent}
        aria-valuemin={0}
        aria-valuemax={100}
      >
        <div
          className="fm-footer-meter__fill"
          data-tone={tone}
          style={{ width: `${percent}%` }}
        />
      </div>
    </div>
  );
}

function EngineLogTableRow({
  entry,
  showSource,
}: {
  entry: EngineLogRow;
  showSource: boolean;
}) {
  const origin = [entry.source, entry.phaseId].filter(Boolean).join(" / ");
  return (
    <tr className="fm-footer-diagnostics__log-row" data-level={entry.level}>
      <td className="fm-footer-diagnostics__log-time">
        <time>{entry.time}</time>
      </td>
      <td className="fm-footer-diagnostics__log-level">
        <span
          className="fm-footer-diagnostics__level-pill"
          data-level={entry.level}
        >
          {entry.level === "error" ? (
            <CircleAlert size={11} aria-hidden="true" />
          ) : entry.level === "warn" ? (
            <AlertTriangle size={11} aria-hidden="true" />
          ) : (
            <Info size={11} aria-hidden="true" />
          )}
          <span>{entry.rawLevel}</span>
        </span>
      </td>
      {showSource ? (
        <td
          className="fm-footer-diagnostics__log-source"
          tabIndex={origin ? 0 : undefined}
          title={origin || undefined}
        >
          {origin || "—"}
        </td>
      ) : null}
      <td className="fm-footer-diagnostics__log-message">{entry.message}</td>
    </tr>
  );
}

function SolverTracePanel({ model }: { model: SolverTracePanelModel }) {
  const statusIcon =
    model.completeness === "partial" ? (
      <AlertTriangle size={13} aria-hidden="true" />
    ) : (
      <Timer size={13} aria-hidden="true" />
    );

  return (
    <div
      role="group"
      className="fm-footer-diagnostics__trace"
      data-completeness={model.completeness}
      aria-label="Solver to render trace"
    >
      <div className="fm-footer-diagnostics__trace-heading">
        <span>Solver → render trace</span>
        <span
          className="fm-footer-diagnostics__trace-status"
          data-completeness={model.completeness}
        >
          {statusIcon}
          {model.completenessLabel}
        </span>
      </div>
      {model.traceId ? (
        <>
          <div
            className="fm-footer-diagnostics__trace-meta"
            tabIndex={0}
            title={model.traceId}
          >
            Sampled step {model.step} · {model.traceId}
          </div>
          {model.segments.length > 0 ? (
            <>
              <div
                className="fm-footer-diagnostics__trace-waterfall"
                role="img"
                aria-label={`Trace waterfall, ${formatNs(model.totalNs)} accounted`}
              >
                {model.segments.map((segment) => (
                  <span
                    className="fm-footer-diagnostics__trace-bar"
                    data-domain={segment.clockDomain}
                    key={segment.id}
                    style={{ width: `${segment.percent}%` }}
                    title={`${segment.label}: ${segment.duration}`}
                  />
                ))}
              </div>
              <ul className="fm-footer-diagnostics__trace-rows">
                {model.segments.map((segment) => (
                  <li
                    className="fm-footer-diagnostics__trace-row"
                    key={segment.id}
                    tabIndex={0}
                  >
                    <span>{segment.label}</span>
                    <span data-domain={segment.clockDomain}>
                      {segment.clockDomain}
                    </span>
                    <span>{segment.duration}</span>
                    <span>{segment.percent.toFixed(1)}%</span>
                  </li>
                ))}
              </ul>
              <div className="fm-footer-diagnostics__trace-unaccounted">
                Unaccounted: server {model.unaccountedServer} · browser{" "}
                {model.unaccountedBrowser}
              </div>
            </>
          ) : (
            <div className="fm-footer-diagnostics__trace-empty" role="status">
              Server trace identity is present; no timing segments were
              published.
            </div>
          )}
        </>
      ) : (
        <div className="fm-footer-diagnostics__trace-empty" role="status">
          No sampled solver trace in the latest profile response.
        </div>
      )}
    </div>
  );
}

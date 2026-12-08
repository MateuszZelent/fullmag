"use client";

import { createPortal } from "react-dom";

import { PanelChrome } from "@/shared/ui/PanelFrame";
import {
  Activity,
  ChartSpline,
  ChevronDown,
  CircleAlert,
  Clipboard,
  ClipboardCheck,
  Cpu,
  ExternalLink,
  FileText,
  Gauge,
  ListChecks,
  Pause,
  Play,
  RotateCcw,
  Search,
  Trash2,
  X,
} from "lucide-react";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import type { RequestDiagnosticEntry } from "@/kernel/api/RequestDiagnosticsController";
import type { CommandDiagnosticEntry } from "@/kernel/commands/CommandDiagnosticsController";
import { useSessionErrors } from "@/kernel/diagnostics/sessionErrorStore";
import type { DiagnosticRecorderController } from "@/kernel/performance/diagnostic-recorder/DiagnosticRecorderController";
import { WorkspaceRenderProfiler } from "@/kernel/performance/reactRenderProfiler";
import { useLayoutSelector } from "@/kernel/layout/useLayout";
import {
  setBottomDockExpanded,
  toggleBottomDockExpanded,
  useBottomDockExpanded,
} from "@/kernel/layout/bottomDockPreference";
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { resolveSessionPhysicsModules } from "@/kernel/resources/sessionPhysicsModules";
import { useStageExecutionResource } from "@/kernel/resources/studyRuntimeResources";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import type { SceneResource } from "@/kernel/api/apiTypes";
import type { ModuleProps } from "@/kernel/types";
import {
  quickChartWorkspaceStore,
  type PinnedQuickChart,
} from "@/kernel/workspace/quickChartWorkspace";
import { useQuickChartWorkspaceSelector } from "@/kernel/workspace/useQuickChartWorkspace";
import { QuickChartResourceView } from "@/shared/analysis-charts/QuickChartResourceView";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/shared/ui/Tooltip";

import {
  countCommandErrorEntries,
  countTransportErrorEntries,
  filterCommandEntries,
  filterTransportEntries,
  serializeTransportEntry,
} from "./footerModel";
import {
  resetFooterLogFilters,
  setFooterChannelFilter,
  setFooterDirectionFilter,
  setFooterErrorsOnly,
  setFooterLogsPaused,
  setFooterPausedSnapshot,
  setFooterSearchQuery,
  useFooterUiState,
} from "./footerUiStore";
import { CommandAuditTable } from "./CommandAuditTable";
import { FooterDiagnostics } from "./FooterDiagnostics";
import { FooterTelemetry } from "./FooterTelemetry";
import { footerTelemetryStatusEquals, resolveFooterAntennaStage, resolveFooterEigensolveStage, selectFooterTelemetryStatus } from "./FooterTelemetry.model";
import { DiagnosticRecorderFooterPanel } from "./DiagnosticRecorderFooterPanel";
import { buildProblemsProjection } from "./operationsProblemsModel";
import { ProblemsPanel, type ProblemsPanelCounts } from "./OperationsProblemsPanel";
import { RunProgressPanel } from "./RunProgressPanel";
import { TransportLogTable } from "./TransportLogTable";

const FOOTER_PANEL_CLASS_NAME =
  "flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden [&>*]:h-full [&>*]:min-h-0 [&>*]:min-w-0 [&>*]:flex-1";
const FOOTER_CONTENT_CLASS_NAME =
  "fm-footer__content flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden";

type FooterTelemetryTab = "overview" | "antenna" | "eigensolve";

function FooterSceneModuleBridge({
  enabled,
  onSceneChange,
}: {
  enabled: boolean;
  onSceneChange: (scene: SceneResource | null) => void;
}) {
  const scene = useSceneResource({ enabled });
  useEffect(() => {
    onSceneChange(scene.data ?? null);
  }, [onSceneChange, scene.data]);
  return null;
}

export default function FooterModule(props: ModuleProps) {
  return (
    <WorkspaceRenderProfiler id="FooterModule">
      <FooterModuleContent {...props} />
    </WorkspaceRenderProfiler>
  );
}

function FooterModuleContent({ kernel }: ModuleProps) {
  const activeTab = useLayoutSelector((layout) => layout.activeBottomPanelTab);
  const pinnedQuickChart = useQuickChartWorkspaceSelector((state) => state.pinned);
  const pinnedQuickChartMeta = useMemo(
    () => (pinnedQuickChart ? describePinnedQuickChart(pinnedQuickChart) : null),
    [pinnedQuickChart],
  );
  const dockExpanded = useBottomDockExpanded();
  const tabList = useRef<HTMLDivElement>(null);
  const previousTab = useRef(activeTab);
  const [telemetryNavigationHost, setTelemetryNavigationHost] = useState<HTMLDivElement | null>(null);
  const [telemetryStatusHost, setTelemetryStatusHost] = useState<HTMLDivElement | null>(null);
  const [sceneSnapshot, setSceneSnapshot] = useState<SceneResource | null>(null);
  const status = useSessionStatusSelector(selectFooterTelemetryStatus, {
    isEqual: footerTelemetryStatusEquals,
  });
  // The footer owns one execution subscription even when another dock tab is active.
  const stageExecution = useStageExecutionResource({ enabled: Boolean(status) });
  const antennaStage = resolveFooterAntennaStage(status, stageExecution.data);
  const eigensolveStage = resolveFooterEigensolveStage(status, stageExecution.data);
  const physicsModules = useMemo(
    () =>
      resolveSessionPhysicsModules({
        hasActiveAntennaStage: Boolean(antennaStage),
        hasActiveEigensolveStage: Boolean(eigensolveStage),
        scene: sceneSnapshot,
        stageExecution: stageExecution.data,
      }),
    [antennaStage, eigensolveStage, sceneSnapshot, stageExecution.data],
  );
  const sessionKey = status
    ? JSON.stringify([status.sessionId, status.sessionEpoch, status.requestScopeEpoch])
    : null;
  const [telemetrySelection, setTelemetrySelection] = useState<{
    sessionKey: string | null; tab: FooterTelemetryTab;
  }>({ sessionKey: null, tab: "overview" });
  const requestedTelemetryTab: FooterTelemetryTab =
    telemetrySelection.sessionKey === sessionKey ? telemetrySelection.tab : "overview";
  const telemetryTab: FooterTelemetryTab =
    requestedTelemetryTab === "antenna" && !physicsModules.acDcActive
      ? "overview"
      : requestedTelemetryTab === "eigensolve" && !physicsModules.eigensolveActive
        ? "overview"
        : requestedTelemetryTab;
  const telemetryNavigation =
    physicsModules.acDcActive || physicsModules.eigensolveActive ? (
      <TabsList aria-label="Telemetry views" className="fm-footer-telemetry-tabs__list" presentation="segmented">
        <TabsTrigger value="overview">Overview</TabsTrigger>
        {physicsModules.acDcActive ? (
          <TabsTrigger value="antenna">Antenna</TabsTrigger>
        ) : null}
        {physicsModules.eigensolveActive ? (
          <TabsTrigger value="eigensolve">Eigensolve</TabsTrigger>
        ) : null}
      </TabsList>
    ) : null;
  const navigation = useRef<{ sessionKey: string | null; seen: Set<string> }>({
    sessionKey: null, seen: new Set(),
  });
  const runningAntennaIdentity = antennaStage?.active ? antennaStage.identityKey : null;
  const runningEigensolveIdentity = eigensolveStage?.active
    ? `eigensolve:${eigensolveStage.identityKey}`
    : null;

  // Lightweight in-memory signals for live tab-strip indicators (zero extra network requests).
  const sessionErrors = useSessionErrors();
  const recorderBadge = useRecorderBadgeState(kernel.diagnosticRecorder);
  const logErrorCount = useLogErrorCount(kernel);
  const [panelProblemCounts, setPanelProblemCounts] = useState<{
    sessionKey: string | null;
    errorCount: number;
    warningCount: number;
  } | null>(null);
  const handleProblemCountsChange = useCallback(
    (counts: ProblemsPanelCounts) => {
      setPanelProblemCounts((prev) =>
        prev &&
        prev.sessionKey === sessionKey &&
        prev.errorCount === counts.errorCount &&
        prev.warningCount === counts.warningCount
          ? prev
          : { sessionKey, errorCount: counts.errorCount, warningCount: counts.warningCount },
      );
    },
    [sessionKey],
  );
  const failedStageCount = useMemo(
    () => (stageExecution.data?.stages ?? []).filter((stage) => stage.status === "failed").length,
    [stageExecution.data],
  );
  const baselineProblems = useMemo(
    () =>
      buildProblemsProjection({
        commandQueue: null,
        geometryDiagnostics: null,
        latestSuccessfulMesh: null,
        meshBuild: null,
        preparation: null,
        sessionErrors: sessionErrors.entries,
        stageExecution: stageExecution.data,
      }),
    [sessionErrors.entries, stageExecution.data],
  );
  const effectiveProblemCounts =
    activeTab === "problems" && panelProblemCounts?.sessionKey === sessionKey
      ? panelProblemCounts
      : baselineProblems;
  const problemErrorCount = effectiveProblemCounts.errorCount;
  const problemWarningCount = effectiveProblemCounts.warningCount;
  const problemBadgeCount = problemErrorCount > 0 ? problemErrorCount : problemWarningCount;
  const problemBadgeTone = problemErrorCount > 0 ? "danger" : "warning";
  const backendErrorCount = useMemo(
    () =>
      sessionErrors.entries.filter(
        (entry) => entry.category === "backend" && entry.severity === "error",
      ).length,
    [sessionErrors.entries],
  );
  const operationsState = resolveOperationsIndicatorState(
    status?.solver.state ?? null,
    stageExecution.data?.runtime_state ?? null,
    failedStageCount,
  );

  useEffect(() => {
    if (navigation.current.sessionKey !== sessionKey) {
      navigation.current = { sessionKey, seen: new Set() };
    }
    if (runningAntennaIdentity && !navigation.current.seen.has(runningAntennaIdentity)) {
      navigation.current.seen.add(runningAntennaIdentity);
      setTelemetrySelection({ sessionKey, tab: "antenna" });
      kernel.layout.openBottomPanel("telemetry");
      return;
    }
    if (runningEigensolveIdentity && !navigation.current.seen.has(runningEigensolveIdentity)) {
      navigation.current.seen.add(runningEigensolveIdentity);
      setTelemetrySelection({ sessionKey, tab: "eigensolve" });
      kernel.layout.openBottomPanel("telemetry");
    }
  }, [kernel.layout, runningAntennaIdentity, runningEigensolveIdentity, sessionKey]);

  useEffect(() => {
    return kernel.bus.subscribe("footer:tab-requested", ({ tab }) => {
      kernel.layout.openBottomPanel(tab);
    });
  }, [kernel.bus, kernel.layout]);

  // Any request for a dock tab (tab click, status bar, command, antenna
  // auto-open) unfolds a collapsed dock, like picking a ribbon tab.
  useEffect(() => {
    if (previousTab.current === activeTab) return;
    previousTab.current = activeTab;
    setBottomDockExpanded(true);
  }, [activeTab]);

  useEffect(() => {
    const selected = tabList.current?.querySelector<HTMLElement>('[aria-selected="true"]');
    if (selected && tabList.current) revealFooterTab(tabList.current, selected);
  }, [activeTab]);

  // Fallback scroll-edge fade indicators when CSS scroll-driven animations are unavailable.
  useEffect(() => {
    const list = tabList.current;
    if (
      !list ||
      typeof CSS === "undefined" ||
      CSS.supports("animation-timeline", "scroll()") ||
      typeof IntersectionObserver === "undefined"
    ) {
      return;
    }
    const first = list.firstElementChild;
    const last = list.lastElementChild;
    if (!first || !last) return;
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.target === first) {
            list.classList.toggle("fm-footer__tabs--more-start", entry.intersectionRatio < 1);
          }
          if (entry.target === last) {
            list.classList.toggle("fm-footer__tabs--more-end", entry.intersectionRatio < 1);
          }
        }
      },
      { root: list, threshold: 1, rootMargin: "1px" },
    );
    observer.observe(first);
    observer.observe(last);
    return () => {
      observer.disconnect();
      list.classList.remove("fm-footer__tabs--more-start", "fm-footer__tabs--more-end");
    };
  }, []);

  const openViewportModule = (moduleId: "live-charts" | "analysis-plots") => {
    kernel.layout.setActiveViewportMainModule(moduleId);
    kernel.layout.setFocusedSlot("viewport-main");
  };

  return (
    <>
      {kernel.resources ? (
        <FooterSceneModuleBridge
          enabled={Boolean(status)}
          onSceneChange={setSceneSnapshot}
        />
      ) : null}
    <Tabs
      value={activeTab}
      activationMode="manual"
      onValueChange={(value) =>
        kernel.layout.setBottomPanelTab(
          value as typeof activeTab,
        )
      }
      className="fm-footer"
      data-expanded={dockExpanded}
    >
      <PanelChrome className="fm-footer__bar">
        <TabsList
          ref={tabList}
          className="fm-footer__tabs"
          aria-label="Bottom diagnostics"
          onClick={(event) => {
            // The open tab of a folded dock unfolds it (other tabs do via activeTab).
            if (!dockExpanded && event.target instanceof Element && event.target.closest('[role="tab"]')) {
              setBottomDockExpanded(true);
            }
          }}
          onFocus={(event) => {
            if (event.target instanceof HTMLElement && event.target.getAttribute("role") === "tab") {
              revealFooterTab(event.currentTarget, event.target);
            }
          }}
        >
          <TabsTrigger value="logs"
            className="fm-footer__tab"
            aria-label="Logs"
            title={
              logErrorCount > 0
                ? `Command history and HTTP / WebSocket traffic (${logErrorCount} errors)`
                : "Command history and HTTP / WebSocket traffic"
            }
          >
            <Activity size={14} aria-hidden="true" />
            <span className="fm-footer__tab-label">Logs</span>
            {logErrorCount > 0 ? (
              <span
                className="fm-footer__tab-badge"
                data-tone="danger"
                aria-label={`${logErrorCount} log errors`}
              >
                {formatBadgeCount(logErrorCount)}
              </span>
            ) : null}
          </TabsTrigger>
          <TabsTrigger value="telemetry"
            className="fm-footer__tab"
            aria-label="Telemetry"
            title={
              physicsModules.acDcActive || physicsModules.eigensolveActive
                ? "Live simulation metrics and active physics module progress"
                : "Live simulation metrics"
            }
          >
            <Gauge size={14} aria-hidden="true" />
            <span className="fm-footer__tab-label">Telemetry</span>
          </TabsTrigger>
          <TabsTrigger value="diagnostics"
            className="fm-footer__tab"
            aria-label="Diagnostics"
            title={
              recorderBadge.recording
                ? "Performance recorder active"
                : recorderBadge.criticalCount > 0
                  ? `Performance recorder (${recorderBadge.criticalCount} critical records)`
                  : "Performance recorder and diagnostic export"
            }
          >
            <Cpu size={14} aria-hidden="true" />
            <span className="fm-footer__tab-label">Diagnostics</span>
            {recorderBadge.criticalCount > 0 ? (
              <span
                className="fm-footer__tab-badge"
                data-tone="danger"
                aria-label={`${recorderBadge.criticalCount} critical diagnostic records`}
              >
                {formatBadgeCount(recorderBadge.criticalCount)}
              </span>
            ) : recorderBadge.recording ? (
              <span className="fm-footer__tab-dot" data-tone="live" aria-hidden="true" />
            ) : null}
          </TabsTrigger>
          <TabsTrigger value="engine"
            className="fm-footer__tab"
            aria-label="Engine"
            title={
              backendErrorCount > 0
                ? `Runtime logs, solver profile and hardware (${backendErrorCount} backend errors)`
                : "Runtime logs, solver profile and hardware"
            }
          >
            <FileText size={14} aria-hidden="true" />
            <span className="fm-footer__tab-label">Engine</span>
            {backendErrorCount > 0 ? (
              <span className="fm-footer__tab-dot" data-tone="danger" aria-hidden="true" />
            ) : null}
          </TabsTrigger>
          <TabsTrigger value="operations"
            className="fm-footer__tab"
            aria-label="Operations"
            title={
              operationsState === "live"
                ? "Simulation in progress: steps, timings, commands and errors"
                : operationsState === "failed"
                  ? "Simulation failed: inspect steps, timings and errors"
                  : "Simulation progress: steps, timings, commands and errors"
            }
          >
            <ListChecks size={14} aria-hidden="true" />
            <span className="fm-footer__tab-label">Operations</span>
            {operationsState !== "idle" ? (
              <span
                className="fm-footer__tab-dot"
                data-tone={operationsState === "live" ? "live" : "danger"}
                aria-hidden="true"
              />
            ) : null}
          </TabsTrigger>
          <TabsTrigger value="problems"
            className="fm-footer__tab"
            aria-label="Problems"
            title={
              problemBadgeCount > 0
                ? `Errors, warnings and preparation issues (${problemErrorCount} errors, ${problemWarningCount} warnings)`
                : "Errors, warnings and preparation issues"
            }
          >
            <CircleAlert size={14} aria-hidden="true" />
            <span className="fm-footer__tab-label">Problems</span>
            {problemBadgeCount > 0 ? (
              <span
                className="fm-footer__tab-badge"
                data-tone={problemBadgeTone}
                aria-label={
                  problemErrorCount > 0
                    ? `${problemErrorCount} errors`
                    : `${problemWarningCount} warnings`
                }
              >
                {formatBadgeCount(problemBadgeCount)}
              </span>
            ) : null}
          </TabsTrigger>
          <TabsTrigger value="quick-chart"
            className="fm-footer__tab"
            aria-label="Quick Chart"
            title={
              pinnedQuickChartMeta
                ? `Pinned ${pinnedQuickChartMeta.sourceLabel} trace${pinnedQuickChartMeta.seriesSummary ? `: ${pinnedQuickChartMeta.seriesSummary}` : ""}`
                : "Pinned scientific trace from Live Charts or Analysis"
            }
          >
            <ChartSpline size={14} aria-hidden="true" />
            <span className="fm-footer__tab-label">Quick Chart</span>
            {pinnedQuickChartMeta ? (
              <span className="fm-footer__tab-dot" data-tone="accent" aria-hidden="true" />
            ) : null}
          </TabsTrigger>
        </TabsList>
        <div className="fm-footer__telemetry-header" hidden={activeTab !== "telemetry"}>
          <div className="fm-footer__telemetry-status" ref={setTelemetryStatusHost} />
          <div className="fm-footer__telemetry-navigation" ref={setTelemetryNavigationHost} />
        </div>
        <TooltipProvider delayDuration={300}>
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                aria-expanded={dockExpanded}
                aria-label={dockExpanded ? "Collapse dock" : "Expand dock"}
                className="fm-footer__toggle"
                size="icon"
                type="button"
                variant="ghost"
                onClick={() => toggleBottomDockExpanded()}
              >
                <ChevronDown aria-hidden="true" size={15} />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="top">
              {dockExpanded ? "Collapse dock to its tab strip" : "Expand dock"}
            </TooltipContent>
          </Tooltip>
        </TooltipProvider>
      </PanelChrome>

      <TabsContent value="logs" className={FOOTER_CONTENT_CLASS_NAME}>
        {activeTab === "logs" ? <FooterLogs kernel={kernel} /> : null}
      </TabsContent>

      <TabsContent value="telemetry" className={FOOTER_CONTENT_CLASS_NAME}>
        {activeTab === "telemetry" ? (
          <Tabs
            value={telemetryTab}
            onValueChange={(value) => {
              if (
                value === "overview" ||
                (value === "antenna" && physicsModules.acDcActive) ||
                (value === "eigensolve" && physicsModules.eigensolveActive)
              ) {
                setTelemetrySelection({ sessionKey, tab: value });
              }
            }}
            className="fm-footer-telemetry-tabs"
          >
            {telemetryNavigation
              ? telemetryNavigationHost
                ? createPortal(telemetryNavigation, telemetryNavigationHost)
                : telemetryNavigation
              : null}
            <TabsContent value={telemetryTab} className="fm-footer-telemetry-tabs__content">
              <FooterTelemetry
                bus={kernel.bus}
                status={status}
                stageExecution={stageExecution}
                statusHost={telemetryStatusHost}
                view={telemetryTab}
              />
            </TabsContent>
          </Tabs>
        ) : null}
      </TabsContent>

      <TabsContent value="diagnostics" className={FOOTER_CONTENT_CLASS_NAME}>
        {activeTab === "diagnostics" ? (
          <div className={FOOTER_PANEL_CLASS_NAME}>
            <DiagnosticRecorderFooterPanel kernel={kernel} />
          </div>
        ) : null}
      </TabsContent>

      <TabsContent value="engine" className={FOOTER_CONTENT_CLASS_NAME}>
        {activeTab === "engine" ? (
          <div className={FOOTER_PANEL_CLASS_NAME}>
            <FooterDiagnostics />
          </div>
        ) : null}
      </TabsContent>

      <TabsContent value="operations" className={FOOTER_CONTENT_CLASS_NAME}>
        {activeTab === "operations" ? (
          <div className={FOOTER_PANEL_CLASS_NAME}>
            <RunProgressPanel
              sessionSolverState={status?.solver.state ?? null}
              stageExecution={stageExecution}
            />
          </div>
        ) : null}
      </TabsContent>

      <TabsContent value="problems" className={FOOTER_CONTENT_CLASS_NAME}>
        {activeTab === "problems" ? (
          <div className={FOOTER_PANEL_CLASS_NAME}>
            <ProblemsPanel
              onCountsChange={handleProblemCountsChange}
              sessionErrors={sessionErrors.entries}
              stageExecution={stageExecution.data}
            />
          </div>
        ) : null}
      </TabsContent>

      <TabsContent value="quick-chart" className={FOOTER_CONTENT_CLASS_NAME}>
        {activeTab === "quick-chart" ? (
          <div className="fm-footer__chart-panel">
            {pinnedQuickChartMeta ? (
              <div
                className="fm-footer__chart-header"
                data-pinned-quick-chart-source={pinnedQuickChartMeta.sourceKind}
              >
                <div className="fm-footer__chart-identity">
                  <span
                    className="fm-footer-badge"
                    data-tone={pinnedQuickChartMeta.sourceKind === "analysis" ? "info" : "accent"}
                  >
                    {pinnedQuickChartMeta.sourceLabel}
                  </span>
                  {pinnedQuickChartMeta.seriesSummary ? (
                    <span
                      className="fm-footer__chart-summary"
                      title={pinnedQuickChartMeta.seriesSummary}
                    >
                      {pinnedQuickChartMeta.seriesSummary}
                    </span>
                  ) : null}
                </div>
                <div className="fm-footer__chart-actions">
                  {pinnedQuickChartMeta.canOpenLiveCharts ? (
                    <Button
                      aria-label="Open pinned trace in Live Charts"
                      size="sm"
                      type="button"
                      variant="ghost"
                      onClick={() => openViewportModule("live-charts")}
                    >
                      <ExternalLink aria-hidden="true" size={12} />
                      Live Charts
                    </Button>
                  ) : null}
                  {pinnedQuickChartMeta.sourceKind === "analysis" ? (
                    <Button
                      aria-label="Open pinned trace in Analysis"
                      size="sm"
                      type="button"
                      variant="ghost"
                      onClick={() => openViewportModule("analysis-plots")}
                    >
                      <ExternalLink aria-hidden="true" size={12} />
                      Analysis
                    </Button>
                  ) : null}
                  <Button
                    aria-label="Unpin Quick Chart"
                    size="sm"
                    type="button"
                    variant="ghost"
                    onClick={() => quickChartWorkspaceStore.clear()}
                  >
                    <X aria-hidden="true" size={12} />
                    Unpin
                  </Button>
                </div>
              </div>
            ) : (
              <div className="fm-footer-empty-strip" data-quick-chart-empty-actions="true">
                <span>Pin any scalar or analysis trace to monitor it here while navigating.</span>
                <div className="fm-footer__chart-actions">
                  <Button
                    size="sm"
                    type="button"
                    variant="ghost"
                    onClick={() => openViewportModule("live-charts")}
                  >
                    <ExternalLink aria-hidden="true" size={12} />
                    Live Charts
                  </Button>
                  <Button
                    size="sm"
                    type="button"
                    variant="ghost"
                    onClick={() => openViewportModule("analysis-plots")}
                  >
                    <ExternalLink aria-hidden="true" size={12} />
                    Analysis
                  </Button>
                </div>
              </div>
            )}
            <QuickChartResourceView />
          </div>
        ) : null}
      </TabsContent>
    </Tabs>
    </>
  );
}

function formatBadgeCount(count: number): string {
  return count > 99 ? "99+" : String(count);
}

function resolveOperationsIndicatorState(
  solverState: string | null,
  stageRuntimeState: string | null,
  failedStageCount: number,
): "failed" | "idle" | "live" {
  const normalizedSolver = solverState?.trim().toLowerCase() ?? "";
  const normalizedStage = stageRuntimeState?.trim().toLowerCase() ?? "";
  if (
    normalizedSolver === "running" ||
    normalizedSolver === "preparing" ||
    normalizedStage === "running" ||
    normalizedStage === "preparing"
  ) {
    return "live";
  }
  if (
    failedStageCount > 0 ||
    normalizedSolver === "failed" ||
    normalizedSolver === "error" ||
    normalizedStage === "failed" ||
    normalizedStage === "error"
  ) {
    return "failed";
  }
  return "idle";
}

function subscribeNoop(): () => void {
  return () => undefined;
}

function getNullSnapshot(): null {
  return null;
}

function getZeroVersion(): number {
  return 0;
}

const EMPTY_RECORDER_BADGE = { criticalCount: 0, recording: false } as const;

function useRecorderBadgeState(
  recorder: DiagnosticRecorderController | undefined,
): { criticalCount: number; recording: boolean } {
  const subscribe = useCallback(
    (listener: () => void) =>
      recorder ? recorder.subscribe(listener) : subscribeNoop(),
    [recorder],
  );
  const getSnapshot = useCallback(
    () => (recorder ? recorder.getSnapshot() : null),
    [recorder],
  );
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, getNullSnapshot);
  if (!snapshot) return EMPTY_RECORDER_BADGE;
  return {
    criticalCount: snapshot.summary.criticalCount,
    recording: snapshot.recording,
  };
}

function useLogErrorCount(kernel: ModuleProps["kernel"]): number {
  const subscribeDiagnostics = useCallback(
    (listener: () => void) => kernel.diagnostics.subscribe(listener),
    [kernel.diagnostics],
  );
  const getDiagnosticsVersion = useCallback(
    () => kernel.diagnostics.getVersion(),
    [kernel.diagnostics],
  );
  const subscribeCommands = useCallback(
    (listener: () => void) => kernel.commandDiagnostics.subscribe(listener),
    [kernel.commandDiagnostics],
  );
  const getCommandsVersion = useCallback(
    () => kernel.commandDiagnostics.getVersion(),
    [kernel.commandDiagnostics],
  );
  const diagVersion = useSyncExternalStore(
    subscribeDiagnostics,
    getDiagnosticsVersion,
    getZeroVersion,
  );
  const cmdVersion = useSyncExternalStore(
    subscribeCommands,
    getCommandsVersion,
    getZeroVersion,
  );
  return useMemo(() => {
    void diagVersion;
    void cmdVersion;
    return (
      countTransportErrorEntries(kernel.diagnostics.listNewestFirst()) +
      countCommandErrorEntries(kernel.commandDiagnostics.listNewestFirst())
    );
  }, [cmdVersion, diagVersion, kernel.commandDiagnostics, kernel.diagnostics]);
}

// Scroll only this dock's tab strip. Uses `container: "nearest"` where supported
// and falls back to bounded scrollLeft math so ancestor panels never move.
function revealFooterTab(list: HTMLElement, tab: HTMLElement) {
  const bounds = list.getBoundingClientRect();
  const target = tab.getBoundingClientRect();
  if (target.left < bounds.left) list.scrollLeft += target.left - bounds.left;
  else if (target.right > bounds.right) list.scrollLeft += target.right - bounds.right;
}

const PINNED_SIGNAL_LABELS: Readonly<Record<string, string>> = {
  b_ext: "B_ext",
  b_ext_x: "B_ext,x",
  b_ext_y: "B_ext,y",
  b_ext_z: "B_ext,z",
  dt: "Δt",
  e_ani: "E_ani",
  e_demag: "E_demag",
  e_dmi: "E_DMI",
  e_ex: "E_ex",
  e_ext: "E_Z",
  e_rotated_dmi: "E_DMI (rot)",
  e_total: "E_tot",
  m_mag: "|⟨m⟩|",
  m_norm: "|⟨m⟩|",
  max_dm_dt: "max |dm/dt|",
  max_torque_Apm: "τ_max",
  max_torque_T: "τ_max",
  mx: "⟨m_x⟩",
  my: "⟨m_y⟩",
  mz: "⟨m_z⟩",
};

function sanitizePinnedLabel(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed || trimmed.toLowerCase() === "unknown") return null;
  return trimmed;
}

function describePinnedQuickChart(pinned: PinnedQuickChart): {
  canOpenLiveCharts: boolean;
  seriesSummary: string | null;
  sourceKind: "analysis" | "live-charts" | "pinned";
  sourceLabel: string;
} {
  const normalizedChartId = pinned.chartId.trim().toLowerCase();
  const fromLiveCharts =
    normalizedChartId.startsWith("live-charts") ||
    normalizedChartId.startsWith("live:") ||
    normalizedChartId.startsWith("live-");
  const fromAnalysis =
    !fromLiveCharts &&
    (normalizedChartId.startsWith("analysis") ||
      normalizedChartId.startsWith("results"));
  const prefix = `data.table:${pinned.tableId}:${pinned.xAxisId}:`;
  const labels: string[] = [];
  for (const seriesId of pinned.selectedSeriesIds) {
    const rawColumn = seriesId.startsWith(prefix)
      ? seriesId.slice(prefix.length)
      : seriesId.slice(seriesId.lastIndexOf(":") + 1);
    const clean = sanitizePinnedLabel(rawColumn);
    if (!clean) continue;
    const display = PINNED_SIGNAL_LABELS[clean] ?? clean;
    if (!labels.includes(display)) labels.push(display);
  }
  const xLabel = sanitizePinnedLabel(pinned.xAxisId);
  const seriesSummary =
    labels.length > 0
      ? xLabel
        ? `${labels.join(", ")} vs ${xLabel}`
        : labels.join(", ")
      : null;
  return {
    canOpenLiveCharts: fromLiveCharts || pinned.tableId === "default",
    seriesSummary,
    sourceKind: fromLiveCharts ? "live-charts" : fromAnalysis ? "analysis" : "pinned",
    sourceLabel: fromLiveCharts
      ? "Live Charts"
      : fromAnalysis
        ? "Analysis"
        : "Pinned trace",
  };
}

function FooterLogs({ kernel }: { kernel: ModuleProps["kernel"] }) {
  const { channel, direction, errorsOnly, paused, pausedSnapshot, searchQuery } =
    useFooterUiState();
  const searchInputId = useId();
  const rawTransportEntries = useRawTransportDiagnostics(kernel);
  const rawCommandEntries = useCommandDiagnostics(kernel);
  const [copied, setCopied] = useState(false);
  const [liveStatus, setLiveStatus] = useState("");
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  // If paused was enabled externally without a snapshot, capture the current view once.
  useEffect(() => {
    if (paused && !pausedSnapshot) {
      setFooterPausedSnapshot({
        commands: rawCommandEntries,
        transport: rawTransportEntries,
      });
    }
  }, [paused, pausedSnapshot, rawCommandEntries, rawTransportEntries]);

  const activeTransportSource =
    paused && pausedSnapshot ? pausedSnapshot.transport : rawTransportEntries;
  const activeCommandSource =
    paused && pausedSnapshot ? pausedSnapshot.commands : rawCommandEntries;

  const filteredEntries = useMemo(
    () =>
      filterTransportEntries(activeTransportSource, {
        channel,
        direction,
        errorsOnly,
        searchQuery,
      }),
    [activeTransportSource, channel, direction, errorsOnly, searchQuery],
  );
  const filteredCommands = useMemo(
    () => filterCommandEntries(activeCommandSource, { errorsOnly, searchQuery }),
    [activeCommandSource, errorsOnly, searchQuery],
  );

  const errorCount = useMemo(
    () =>
      countTransportErrorEntries(activeTransportSource) +
      countCommandErrorEntries(activeCommandSource),
    [activeCommandSource, activeTransportSource],
  );
  const bufferedCount = paused && pausedSnapshot
    ? Math.max(0, rawTransportEntries.length - pausedSnapshot.transport.length)
    : 0;
  const hasActiveFilters =
    channel !== "transport" ||
    direction !== "all" ||
    errorsOnly ||
    searchQuery.trim().length > 0;

  function handleTogglePause() {
    if (paused) {
      setFooterLogsPaused(false);
      setLiveStatus("Live log stream resumed");
    } else {
      setFooterLogsPaused(true, {
        commands: rawCommandEntries,
        transport: rawTransportEntries,
      });
      setLiveStatus("Log stream paused");
    }
  }

  function handleClearLogs() {
    kernel.commandDiagnostics.clear();
    kernel.diagnostics.clear();
    if (paused) {
      setFooterPausedSnapshot({ commands: [], transport: [] });
    }
    setLiveStatus("Cleared command and transport logs");
  }

  function handleCopyLog() {
    const text = filteredEntries.map(serializeTransportEntry).join("\n\n");
    copyTextToClipboard(text)
      .then(() => {
        setCopied(true);
        setLiveStatus(`Copied ${filteredEntries.length} log entries`);
        if (copyTimerRef.current !== null) {
          window.clearTimeout(copyTimerRef.current);
        }
        copyTimerRef.current = window.setTimeout(() => {
          setCopied(false);
          copyTimerRef.current = null;
        }, 2000);
      })
      .catch(() => {
        setLiveStatus("Copy failed");
      });
  }

  function handleToolbarKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (event.target instanceof HTMLInputElement) return;
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    const buttons = Array.from(
      event.currentTarget.querySelectorAll<HTMLButtonElement>("button:not(:disabled)"),
    );
    if (buttons.length === 0) return;
    const currentIndex = buttons.indexOf(event.target as HTMLButtonElement);
    if (currentIndex < 0) return;
    event.preventDefault();
    const rtl =
      typeof window !== "undefined" &&
      window.getComputedStyle(event.currentTarget).direction === "rtl";
    let nextIndex = currentIndex;
    if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = buttons.length - 1;
    else if (event.key === "ArrowRight") {
      nextIndex = (currentIndex + (rtl ? -1 : 1) + buttons.length) % buttons.length;
    } else if (event.key === "ArrowLeft") {
      nextIndex = (currentIndex + (rtl ? 1 : -1) + buttons.length) % buttons.length;
    }
    buttons[nextIndex]?.focus();
  }

  return (
    <>
      <div
        role="toolbar"
        className="fm-footer__filters"
        aria-label="Log filters"
        onKeyDown={handleToolbarKeyDown}
      >
        <div className="fm-footer-search__wrap">
          <label className="fm-visually-hidden" htmlFor={searchInputId}>
            Filter logs
          </label>
          <Search size={12} className="fm-footer-search__icon" aria-hidden="true" />
          <input
            id={searchInputId}
            type="search"
            className="fm-footer-search"
            placeholder="Filter path, status, command…"
            value={searchQuery}
            onChange={(event) => setFooterSearchQuery(event.target.value)}
          />
          {searchQuery ? (
            <button
              type="button"
              className="fm-footer-search__clear"
              aria-label="Clear log search"
              onClick={() => setFooterSearchQuery("")}
            >
              <X size={12} aria-hidden="true" />
            </button>
          ) : null}
        </div>
        <span role="separator" aria-orientation="vertical" className="fm-footer__filter-sep" />
        <div role="group" className="fm-footer-toolbar__group" aria-label="Direction">
          <span className="fm-footer__filter-label">Direction</span>
          <FilterButton
            active={direction === "all"}
            onClick={() => setFooterDirectionFilter("all")}
          >
            All
          </FilterButton>
          <FilterButton
            active={direction === "rx"}
            onClick={() => setFooterDirectionFilter("rx")}
          >
            Received
          </FilterButton>
          <FilterButton
            active={direction === "tx"}
            onClick={() => setFooterDirectionFilter("tx")}
          >
            Sent
          </FilterButton>
        </div>
        <span role="separator" aria-orientation="vertical" className="fm-footer__filter-sep" />
        <div role="group" className="fm-footer-toolbar__group" aria-label="Channel">
          <span className="fm-footer__filter-label">Channel</span>
          <FilterButton
            active={channel === "transport"}
            onClick={() => setFooterChannelFilter("transport")}
          >
            HTTP + WS
          </FilterButton>
          <FilterButton
            active={channel === "http"}
            onClick={() => setFooterChannelFilter("http")}
          >
            HTTP
          </FilterButton>
          <FilterButton
            active={channel === "websocket"}
            onClick={() => setFooterChannelFilter("websocket")}
          >
            WebSocket
          </FilterButton>
          <FilterButton
            active={channel === "performance"}
            onClick={() => setFooterChannelFilter("performance")}
          >
            Performance
          </FilterButton>
        </div>
        <span role="separator" aria-orientation="vertical" className="fm-footer__filter-sep" />
        <div role="group" className="fm-footer-toolbar__group" aria-label="Log stream controls">
          <button
            type="button"
            className="fm-footer__filter"
            data-active={errorsOnly}
            data-tone="danger"
            aria-pressed={errorsOnly}
            onClick={() => setFooterErrorsOnly(!errorsOnly)}
          >
            <span>Errors</span>
            {errorCount > 0 ? (
              <span className="fm-footer-badge" data-tone="danger">
                {formatBadgeCount(errorCount)}
              </span>
            ) : null}
          </button>
          <button
            type="button"
            className="fm-footer__filter"
            data-active={paused}
            data-tone="warning"
            aria-pressed={paused}
            title={paused ? "Resume live log updates" : "Pause live log updates"}
            onClick={handleTogglePause}
          >
            {paused ? <Play size={12} aria-hidden="true" /> : <Pause size={12} aria-hidden="true" />}
            <span>{paused ? "Paused" : "Live"}</span>
            {bufferedCount > 0 ? (
              <span className="fm-footer-badge" data-tone="warning">
                +{formatBadgeCount(bufferedCount)}
              </span>
            ) : null}
          </button>
          {hasActiveFilters ? (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              aria-label="Reset log filters"
              title="Reset log filters"
              onClick={() => {
                resetFooterLogFilters();
                setLiveStatus("Log filters reset");
              }}
            >
              <RotateCcw size={12} aria-hidden="true" />
              Reset
            </Button>
          ) : null}
        </div>
        <div className="fm-footer-toolbar__spacer" aria-hidden="true" />
        <div role="group" className="fm-footer-toolbar__group" aria-label="Log actions">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="fm-footer__clear"
            aria-label="Clear command and transport logs"
            title="Clear command and transport logs"
            onClick={handleClearLogs}
          >
            <Trash2 size={14} aria-hidden="true" />
            Clear
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label="Copy log to clipboard"
            title={`Copy ${filteredEntries.length} log entries to clipboard`}
            onClick={handleCopyLog}
          >
            {copied ? (
              <ClipboardCheck size={14} aria-hidden="true" />
            ) : (
              <Clipboard size={14} aria-hidden="true" />
            )}
          </Button>
        </div>
      </div>
      <p className="fm-footer-live-region" role="status" aria-live="polite">
        {liveStatus}
      </p>
      <div className="fm-footer__log-content">
        <CommandAuditTable
          entries={filteredCommands}
          onClear={() => {
            kernel.commandDiagnostics.clear();
            if (paused && pausedSnapshot) {
              setFooterPausedSnapshot({ ...pausedSnapshot, commands: [] });
            }
            setLiveStatus("Cleared command audit");
          }}
          onResetFilters={resetFooterLogFilters}
          searchQuery={searchQuery}
        />
        <TransportLogTable
          entries={filteredEntries}
          hasActiveFilters={hasActiveFilters}
          onResetFilters={resetFooterLogFilters}
          paused={paused}
          searchQuery={searchQuery}
          totalCount={activeTransportSource.length}
        />
      </div>
    </>
  );
}

function useRawTransportDiagnostics(
  kernel: ModuleProps["kernel"],
): RequestDiagnosticEntry[] {
  const subscribe = useCallback(
    (listener: () => void) => kernel.diagnostics.subscribe(listener),
    [kernel.diagnostics],
  );
  const getVersion = useCallback(
    () => kernel.diagnostics.getVersion(),
    [kernel.diagnostics],
  );
  const version = useSyncExternalStore(subscribe, getVersion, getZeroVersion);
  return useMemo(() => {
    void version;
    return kernel.diagnostics.listNewestFirst();
  }, [kernel.diagnostics, version]);
}

function useCommandDiagnostics(kernel: ModuleProps["kernel"]): CommandDiagnosticEntry[] {
  const subscribe = useCallback(
    (listener: () => void) => kernel.commandDiagnostics.subscribe(listener),
    [kernel.commandDiagnostics],
  );
  const getVersion = useCallback(
    () => kernel.commandDiagnostics.getVersion(),
    [kernel.commandDiagnostics],
  );
  const version = useSyncExternalStore(subscribe, getVersion, getZeroVersion);

  return useMemo(() => {
    void version;
    return kernel.commandDiagnostics.listNewestFirst();
  }, [kernel.commandDiagnostics, version]);
}

function FilterButton({
  active,
  children,
  onClick,
}: {
  active: boolean;
  children: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      className="fm-footer__filter"
      data-active={active}
      aria-pressed={active}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

"use client";

import { ChartSpline, Info } from "lucide-react";
import { useMemo, useState, useSyncExternalStore, type ReactNode } from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  useAnalysisContextSelector,
  type AnalysisSource,
} from "@/kernel/analysis";
import { SESSION_STATUS_PATH } from "@/kernel/api/apiPaths";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import { ApiConnectionErrorDialog } from "@/kernel/layout/ApiConnectionErrorDialog";
import {
  latestRequestForPath,
  resolveApiConnectionErrorDetails,
} from "@/kernel/layout/AppMenuBarHeaderModel";
import { homeView } from "@/kernel/layout/homeView";
import {
  simulationPreparationWindow,
  useSimulationPreparationWindow,
} from "@/kernel/layout/simulationPreparationWindow";
import { useLayoutSelector } from "@/kernel/layout/useLayout";
import { isAnalyzeViewportModule } from "@/kernel/layout/ViewportTabHost.model";
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import type { WorkspaceSessionMode } from "@/kernel/layout/workspaceSessionMode";
import {
  useMeshBuildCurrent,
  useMeshSharedDomainManifestResource,
} from "@/kernel/resources/geometryLifecycleResources";
import type { ResourceStatus } from "@/kernel/resources/resourceTypes";
import {
  useCurrentRunResource,
  useSolverStatusResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import { useRealtimeConnection } from "@/kernel/realtime/useRealtimeConnection";
import {
  formatRuntimeStateLabel,
  resolveEffectiveRuntimeState,
  formatRuntimeUserSolvePhaseLabel,
} from "@/kernel/runtime/runtimeStateDisplay";
import { useRuntimeUserSolvePhase } from "@/kernel/runtime/useRuntimeUserSolvePhase";
import { Button } from "@/shared/ui/Button";
import { Popover, PopoverContent, PopoverTrigger } from "@/shared/ui/Popover";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";

import {
  buildStatusBarCompactExecutionModel,
  buildStatusBarConnectionModel,
  buildStatusBarEngineModel,
  buildStatusBarMethodModel,
  buildStatusBarMeshModel,
  formatRuntimeBundleVersionLabel,
  statusBarMethodModelsEqual,
} from "./statusBarModel";
import { SimulationPreparationStatusEntry } from "./SimulationPreparationStatusEntry";

function noopRefetch(): void {}

function readString(value: unknown, fallback: string): string {
  return typeof value === "string" && value.length > 0 ? value : fallback;
}

function readRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object"
    ? (value as Record<string, unknown>)
    : null;
}

function subscribeToMounted(): () => void {
  return () => {};
}

function clientMountedSnapshot(): boolean {
  return true;
}

function serverMountedSnapshot(): boolean {
  return false;
}

function formatRealtimeConnectionLabel(
  status: ReturnType<typeof useRealtimeConnection>["status"],
  disrupted: boolean,
): string {
  if (status === "connecting" && disrupted) return "reconnecting";
  return status;
}

function formatStatusFreshnessLabel(status: ResourceStatus): string {
  switch (status) {
    case "ready":
      return "ready";
    // Retained data while the status resource refetches, not a failure.
    case "stale":
      return "refreshing";
    case "loading":
      return "loading";
    case "error":
      return "unavailable";
    case "idle":
      return "idle";
  }
}

export function formatWorkspaceSessionModeLabel(
  mode: WorkspaceSessionMode,
): string {
  switch (mode) {
    case "live-session":
      return "Live Session";
    case "empty-session":
      return "Analyze (No Session)";
    case "project-readonly":
      return "Project (Read-only)";
    case "standalone-folder":
      return "Standalone Folder";
  }
}

export function formatActiveAnalysisSourceSummary(
  source: AnalysisSource | null,
): string {
  if (!source) return "No source loaded";
  switch (source.kind) {
    case "active-study":
      return `Study: ${source.label}`;
    case "saved-run":
      return source.folderPath
        ? `Folder: ${source.label}`
        : `Run: ${source.label}`;
    case "folder-batch": {
      const count = source.memberPaths.length;
      return count > 0
        ? `Folder: ${source.label} (${count} ${count === 1 ? "item" : "items"})`
        : `Folder batch: ${source.label}`;
    }
    case "standalone-file":
      return `File: ${source.label}`;
  }
}

export default function StatusBarModule() {
  const kernel = useKernel();
  const sessionMode = useWorkspaceSessionMode();
  const isLiveSession = sessionMode === "live-session";
  const activeViewportId = useLayoutSelector(
    (layout) => layout.activeViewportMainModuleId,
  );
  const isAnalyze = isAnalyzeViewportModule(activeViewportId);
  const activeAnalysisSource = useAnalysisContextSelector(
    (state) => state.activeSource,
    { store: kernel.analysisContext },
  );
  const activeAnalyzeModuleId = useAnalysisContextSelector(
    (state) => state.activeModuleId,
    { store: kernel.analysisContext },
  );
  const pinnedCompareCount = useAnalysisContextSelector(
    (state) => state.pinnedCompareSources.length,
    { store: kernel.analysisContext },
  );
  const activeModuleLabel =
    ANALYZE_MODULE_REGISTRY.getManifest(activeAnalyzeModuleId)?.label ??
    activeAnalyzeModuleId;

  const realtimeConnection = useRealtimeConnection();
  const mounted = useSyncExternalStore(
    subscribeToMounted,
    clientMountedSnapshot,
    serverMountedSnapshot,
  );

  const liveEnabled = mounted && isLiveSession;

  const sessionResourceStatus = useSessionStatusSelector(
    (status) => status.status,
    { enabled: liveEnabled },
  );
  const sessionStatusError = useSessionStatusSelector(
    (status) => status.error,
    { enabled: liveEnabled },
  );
  const sessionStatusRefetch = useSessionStatusSelector(
    (status) => status.refetch,
    { enabled: liveEnabled },
  );
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [apiDialogError, setApiDialogError] = useState<Error | null>(null);
  const preparationSummary = useSimulationPreparationWindow().summary;
  const solverState = useSessionStatusSelector(
    (status) => status.data?.solver.state ?? null,
    { enabled: liveEnabled },
  );
  const sessionStatusName = useSessionStatusSelector(
    (status) => status.data?.session.name ?? null,
    { enabled: liveEnabled },
  );
  const runtimeBundleVersion = useSessionStatusSelector(
    (status) => status.data?.runtime_bundle_version ?? null,
    { enabled: liveEnabled },
  );
  const domainGenerationId = useSessionStatusSelector(
    (status) => status.data?.domain.generation_id ?? null,
    { enabled: liveEnabled },
  );
  const domainSourceSceneRevision = useSessionStatusSelector(
    (status) => status.data?.domain?.source_scene_revision ?? null,
    { enabled: liveEnabled },
  );
  const meshRevision = useSessionStatusSelector(
    (status) => status.data?.resources.mesh_revision ?? null,
    { enabled: liveEnabled },
  );
  const meshBuildRevision = useSessionStatusSelector(
    (status) => status.data?.resources.mesh_build_revision ?? null,
    { enabled: liveEnabled },
  );
  const sceneRevision = useSessionStatusSelector(
    (status) => status.data?.resources.scene_revision ?? null,
    { enabled: liveEnabled },
  );
  const gpuReservation = useSessionStatusSelector(
    (status) => status.data?.gpu_reservation ?? null,
    { enabled: liveEnabled },
  );
  const authoredLane = useSessionStatusSelector(
    (status) => status.data?.capabilities?.active_lane?.authored ?? null,
    {
      enabled: liveEnabled,
      isEqual: (prev, next) =>
        prev?.backend === next?.backend &&
        prev?.device === next?.device &&
        prev?.precision === next?.precision,
    },
  );
  const method = useSessionStatusSelector(
    (status) => buildStatusBarMethodModel(status.data),
    {
      enabled: liveEnabled,
      isEqual: statusBarMethodModelsEqual,
    },
  );
  const currentRun = useCurrentRunResource({ enabled: liveEnabled });
  const solverStatus = useSolverStatusResource({ enabled: liveEnabled });
  const femMeshActive = liveEnabled && method.method === "fem";
  const meshManifest = useMeshSharedDomainManifestResource({
    enabled: femMeshActive,
  });
  const meshBuildCurrent = useMeshBuildCurrent({ enabled: femMeshActive });

  const handleItemClick = (tab: "telemetry" | "operations" | "diagnostics") => {
    kernel.bus.emit("footer:tab-requested", { tab });
  };

  const runtimeState = resolveEffectiveRuntimeState({
    detailedRuntimeState: mounted ? solverStatus.data?.runtime_state : null,
    sessionSolverState: mounted ? solverState : null,
  });
  const userSolvePhase = useRuntimeUserSolvePhase(
    liveEnabled ? {
      detailedRuntimeState: solverStatus.data?.runtime_state,
      runStatus: currentRun.data?.status,
      runStatusReason: currentRun.data?.status_reason,
      sessionSolverState: solverState,
    } : null,
  );
  const engine = buildStatusBarEngineModel(
    mounted ? currentRun.data : null,
    mounted ? runtimeState : null,
    userSolvePhase,
    mounted ? gpuReservation : null,
    mounted ? authoredLane : null,
  );
  const compactExecution = buildStatusBarCompactExecutionModel(engine, method);
  const apiErrorDetails = useMemo(() => {
    if (!mounted || !sessionStatusError) return null;

    return resolveApiConnectionErrorDetails({
      apiBase: kernel.api.getBaseUrl(),
      error: sessionStatusError,
      latestRequest: latestRequestForPath(
        kernel.diagnostics.list(),
        SESSION_STATUS_PATH,
      ),
    });
  }, [kernel, mounted, sessionStatusError]);
  const apiDialogOpen = Boolean(
    apiErrorDetails && apiDialogError === sessionStatusError,
  );
  const openApiErrorDialog = () => {
    if (mounted && sessionStatusError) {
      setApiDialogError(sessionStatusError);
    }
  };
  const onApiDialogOpenChange = (open: boolean) => {
    if (open) openApiErrorDialog();
    else setApiDialogError(null);
  };

  if (!isLiveSession) {
    const modeLabel = formatWorkspaceSessionModeLabel(sessionMode);
    const sourceSummary = formatActiveAnalysisSourceSummary(activeAnalysisSource);

    return (
      <TooltipProvider delayDuration={300}>
        <div
          className="fm-status-bar"
          data-workspace-session-mode={sessionMode}
          role="group"
          aria-label="Analyze session status"
        >
          <span
            className="fm-status-bar__dot"
            data-status="ready"
            aria-hidden="true"
          />
          <StatusTip content={`Workspace mode: ${modeLabel}`}>
            <span
              className="fm-status-bar__item fm-status-bar__item--state"
              data-status-bar-mode={sessionMode}
            >
              {modeLabel}
            </span>
          </StatusTip>
          <span className="fm-status-bar__sep" aria-hidden="true" />
          <StatusTip content={sourceSummary}>
            <span
              className="fm-status-bar__item"
              data-status-bar-source="true"
            >
              {sourceSummary}
            </span>
          </StatusTip>
          <span className="fm-status-bar__sep" aria-hidden="true" />
          <StatusTip content={`Active Analyze module: ${activeModuleLabel}`}>
            <span className="fm-status-bar__item">
              <ChartSpline aria-hidden="true" size={12} /> {activeModuleLabel}
              {pinnedCompareCount > 0 ? ` · ${pinnedCompareCount} pinned` : ""}
            </span>
          </StatusTip>
          <span className="fm-status-bar__spacer" aria-hidden="true" />
          <Button
            size="sm"
            type="button"
            variant="ghost"
            onClick={() => {
              void kernel.commands.execute(
                "workspace.new-problem",
                createCommandContext("workspace", kernel),
              );
            }}
          >
            New Session
          </Button>
          <Button
            size="sm"
            type="button"
            variant="ghost"
            onClick={() => {
              homeView.open();
            }}
          >
            Start
          </Button>
        </div>
      </TooltipProvider>
    );
  }

  const sessionState = userSolvePhase && userSolvePhase !== "awaiting_user_solve"
    ? formatRuntimeUserSolvePhaseLabel(userSolvePhase)
    : mounted ? formatRuntimeStateLabel(runtimeState, sessionResourceStatus) : "loading";
  const sessionName = mounted
    ? readString(sessionStatusName, "session unavailable")
    : "—";
  const activeBuild = femMeshActive
    ? readRecord(meshBuildCurrent.data?.active_build)
    : null;
  const mesh = buildStatusBarMeshModel({
    activeBuildStatus:
      typeof activeBuild?.status === "string" ? activeBuild.status : null,
    domainGenerationId: mounted ? domainGenerationId : null,
    manifestSourceSceneRevision: mounted
      ? (femMeshActive
          ? (meshManifest.data?.validated_for_scene_revision ??
              meshManifest.data?.source_scene_revision ??
              domainSourceSceneRevision)
          : domainSourceSceneRevision)
      : null,
    meshBuildRevision: mounted ? meshBuildRevision : null,
    meshRevision: mounted ? meshRevision : null,
    sceneRevision: mounted ? sceneRevision : null,
  });
  const runtimeVersion = mounted
    ? formatRuntimeBundleVersionLabel(
        readString(runtimeBundleVersion, "runtime unavailable"),
      )
    : "—";
  const statusFreshness = mounted ? sessionResourceStatus : "loading";
  const realtimeLabel = formatRealtimeConnectionLabel(
    realtimeConnection.status,
    realtimeConnection.disrupted,
  );

  const freshnessLabel = formatStatusFreshnessLabel(statusFreshness);
  const connection = buildStatusBarConnectionModel({
    apiErrorMessage: apiErrorDetails?.errorMessage ?? null,
    apiStatus: statusFreshness,
    realtimeDisrupted: realtimeConnection.disrupted,
    realtimeStatus: realtimeConnection.status,
  });

  /* Everything about the session in full for the details popover. The bar
     itself stays minimal and quiet while keeping every diagnostic value one
     click away here. */
  const details: Array<{
    label: string;
    value: string;
    state?: string;
    title?: string;
  }> = [
    { label: "State", value: sessionState, state: statusFreshness },
    { label: "Session", value: sessionName },
    ...(isAnalyze
      ? [
          {
            label: "Analyze",
            value: `${activeModuleLabel} · ${formatActiveAnalysisSourceSummary(activeAnalysisSource)}`,
          },
        ]
      : []),
    {
      label: "Local API",
      value: freshnessLabel,
      state: statusFreshness,
      title: apiErrorDetails
        ? `${apiErrorDetails.errorMessage} (${apiErrorDetails.apiBase})`
        : kernel.api?.getBaseUrl?.() ?? "",
    },
    {
      label: "Realtime",
      value: realtimeLabel,
      state: realtimeConnection.status,
    },
    { label: "Mesh", value: mesh.label, state: mesh.state, title: mesh.title },
    ...(preparationSummary
      ? [
          {
            label: "Preparation",
            value: preparationSummary.label,
            state: preparationSummary.tone === "failed" ? "error" : preparationSummary.tone,
            title: preparationSummary.title,
          },
        ]
      : []),
    {
      label: "Engine",
      value: `${engine.label} — ${engine.detail}`,
      state: engine.state,
      title: engine.title,
    },
    ...(gpuReservation?.gpu_uuid
      ? [
          {
            label: "GPU Lease",
            value: `${gpuReservation.gpu_name ?? gpuReservation.gpu_uuid}`,
            state: "resolved" as const,
            title: `Reserved for session (${gpuReservation.gpu_uuid})`,
          },
        ]
      : []),
    {
      label: "Method",
      value: method.label,
      state: method.state,
      title: method.title,
    },
    { label: "Runtime", value: runtimeVersion },
  ];

  return (
    <TooltipProvider delayDuration={300}>
      <div
        className="fm-status-bar"
        data-workspace-session-mode={sessionMode}
        role="group"
        aria-label="Session status"
      >
        <span
          className="fm-status-bar__dot"
          data-status={statusFreshness}
          aria-hidden="true"
        />
        <StatusTip content={`Session state: ${sessionState} (${sessionName})`}>
          <button
            type="button"
            className="fm-status-bar__button fm-status-bar__item fm-status-bar__item--clickable fm-status-bar__item--state"
            onClick={() => handleItemClick("telemetry")}
          >
            {sessionState}
          </button>
        </StatusTip>
        <span
          className="fm-status-bar__sep"
          data-priority="low"
          aria-hidden="true"
        />
        <StatusTip content={`${mesh.label}\n${mesh.title}`}>
          <button
            type="button"
            className="fm-status-bar__button fm-status-bar__item fm-status-bar__item--clickable fm-status-bar__mesh"
            data-priority="low"
            data-state={mesh.state}
            aria-label={mesh.label}
            onClick={() => handleItemClick("operations")}
          >
            {mesh.shortLabel}
          </button>
        </StatusTip>
        <SimulationPreparationStatusEntry />
        <span className="fm-status-bar__spacer" aria-hidden="true" />
        <StatusTip content={compactExecution.title}>
          <button
            type="button"
            className="fm-status-bar__button fm-status-bar__engine fm-status-bar__engine--clickable"
            data-state={compactExecution.state}
            data-tone={compactExecution.tone}
            data-method={method.method ?? "unresolved"}
            aria-label="Simulation method"
            onClick={() => handleItemClick("diagnostics")}
          >
            <span className="fm-status-bar__engine-label">
              {compactExecution.label}
            </span>
            {compactExecution.detail ? (
              <span className="fm-status-bar__engine-detail">
                {compactExecution.detail}
              </span>
            ) : null}
          </button>
        </StatusTip>
        <StatusTip content={connection.title}>
          <button
            type="button"
            className="fm-status-bar__button fm-status-bar__connection"
            data-state={connection.state}
            data-has-label={connection.showLabel ? "true" : undefined}
            aria-label={connection.ariaLabel}
            aria-haspopup={apiErrorDetails ? "dialog" : "menu"}
            aria-expanded={apiErrorDetails ? apiDialogOpen : detailsOpen}
            onClick={() => {
              if (apiErrorDetails) {
                openApiErrorDialog();
              } else {
                setDetailsOpen((prev) => !prev);
              }
            }}
          >
            <span
              className="fm-status-bar__connection-dot"
              data-state={connection.state}
              aria-hidden="true"
            />
            {connection.showLabel ? (
              <span className="fm-status-bar__connection-label">
                {connection.shortLabel}
              </span>
            ) : null}
          </button>
        </StatusTip>
        <Popover open={detailsOpen} onOpenChange={setDetailsOpen}>
          <StatusTip content="Session status details">
            <PopoverTrigger asChild>
              <button
                type="button"
                aria-label="Session status details"
                className="fm-status-bar__button fm-status-bar__details-trigger"
              >
                <Info aria-hidden="true" size={13} />
              </button>
            </PopoverTrigger>
          </StatusTip>
          <PopoverContent
            align="end"
            aria-label="Session status details"
            className="fm-status-bar__details"
            side="top"
            sideOffset={8}
          >
            <dl className="fm-status-bar__details-list">
              {details.map(({ label, state, title, value }) => (
                <div
                  className="fm-status-bar__details-row"
                  data-state={state}
                  key={label}
                >
                  <dt>{label}</dt>
                  <dd>
                    {value}
                    {title ? (
                      <small className="fm-status-bar__details-note">
                        {title}
                      </small>
                    ) : null}
                  </dd>
                </div>
              ))}
            </dl>
            <div className="fm-status-bar__details-actions">
              {apiErrorDetails ? (
                <Button
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() => {
                    setDetailsOpen(false);
                    openApiErrorDialog();
                  }}
                >
                  API Error
                </Button>
              ) : null}
              {preparationSummary ? (
                <Button
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() => {
                    setDetailsOpen(false);
                    simulationPreparationWindow.open();
                  }}
                >
                  Preparation
                </Button>
              ) : null}
              <Button
                size="sm"
                type="button"
                variant="ghost"
                onClick={() => handleItemClick("telemetry")}
              >
                Telemetry
              </Button>
              <Button
                size="sm"
                type="button"
                variant="ghost"
                onClick={() => handleItemClick("operations")}
              >
                Operations
              </Button>
              <Button
                size="sm"
                type="button"
                variant="ghost"
                onClick={() => handleItemClick("diagnostics")}
              >
                Diagnostics
              </Button>
            </div>
          </PopoverContent>
        </Popover>
        <ApiConnectionErrorDialog
          details={apiErrorDetails}
          onOpenChange={onApiDialogOpenChange}
          onRetry={sessionStatusRefetch ?? noopRefetch}
          open={apiDialogOpen}
        />
      </div>
    </TooltipProvider>
  );
}

function StatusTip({
  children,
  content,
}: {
  children: ReactNode;
  content: string;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      <TooltipContent side="top">{content}</TooltipContent>
    </Tooltip>
  );
}

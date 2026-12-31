"use client";

import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";

import {
  ANALYZE_VIEWPORT_MODULE_ID,
  useAnalysisContextSelector,
} from "@/kernel/analysis";
import { Button } from "@/shared/ui/Button";
import { ToastHost } from "@/shared/ui/Toast";

import { createCommandContext } from "../commands/commandContext";
import { useKernel } from "../KernelContext";
import { SessionAssembly } from "./SessionAssembly";
import {
  isDesktopSplashHosted,
  startupSplashBridge,
  useDesktopSplashHosted,
  useStartupSplashState,
} from "./startupSplashBridge";
import {
  notifyDesktopStartupStage,
  revealDesktopWindow,
} from "../runtime/useDesktopWindow";
import { StlImportLimitDialogHost } from "./StlImportLimitDialogHost";
import { WorkspaceRenderProfiler } from "../performance/reactRenderProfiler";
import { useProjectDocumentSnapshot } from "../persistence/ProjectDocumentStatus";
import { useRealtimeConnection } from "../realtime/useRealtimeConnection";
import {
  usePlatformHealthResource,
  usePlatformRuntimeServiceResource,
} from "../resources/runtimeExplorerResources";
import {
  sessionRequestScopeKey,
  sessionResourceIdentityKey,
} from "../resources/sessionResourceIdentity";
import { useStageExecutionResource } from "../resources/studyRuntimeResources";
import {
  StageRecoveryResourceContext,
  useStageRecoveryResource,
  type StageRecoveryResourceState,
} from "../resources/stageRecoveryResources";
import { useSessionCollection } from "../resources/useSessionCollection";
import {
  useSessionBootstrapStatus,
  useSessionResourceIdentity,
  useSessionStatusSelector,
} from "../resources/useSessionStatus";
import { useSavedResultsPlaybackSelection } from "../saved-results/useSavedResultsPlayback";
import { useSavedRunSelection } from "../saved-results/useSavedRun";
import { analyzeShellState, useAnalyzeShellState } from "./analyzeShellState";
import {
  analyzeSessionTabs,
  useActiveAnalyzeSessionTab,
} from "./analyzeSessionTabs";
import { setBottomDockExpanded } from "./bottomDockPreference";
import { CommandFeedbackPresenter } from "./CommandFeedbackPresenter";
import { homeView, useHomeViewOpen } from "./homeView";
import { KernelNotificationBridge } from "./KernelNotificationBridge";
import {
  SimulationStartupOverlayView,
  useSimulationStartupOverlayState,
} from "./SimulationStartupOverlay";
import { StageRecoveryDialogHost } from "./StageRecoveryDialog";
import { SlotHost } from "./SlotHost";
import { useSessionTabAddress } from "./useSessionTabAddress";
import { WorkspaceContentScopeProvider } from "./WorkspaceContentScope";
import { WorkspaceDockLayout } from "./WorkspaceDockLayout";
import {
  resolveWorkspaceSessionMode,
  type WorkspaceSessionMode,
} from "./workspaceSessionMode";

const DeleteObjectImpactDialogHost = lazy(() =>
  import("@/modules/inspector/public").then((mod) => ({
    default: mod.DeleteObjectImpactDialogHost,
  })),
);
const ImportStlDialogHost = lazy(() =>
  import("@/modules/inspector/public").then((mod) => ({
    default: mod.ImportStlDialogHost,
  })),
);
const ScriptAuthoringSessionBridge = lazy(() =>
  import("@/modules/script-editor/public").then((mod) => ({
    default: mod.ScriptAuthoringSessionBridge,
  })),
);

function stageRecoveryStateEqual(
  prev: StageRecoveryResourceState | null,
  next: StageRecoveryResourceState | null,
): boolean {
  if (prev === next) return true;
  if (!prev || !next) return false;
  return (
    prev.activeRunId === next.activeRunId &&
    prev.data === next.data &&
    prev.error === next.error &&
    prev.revision === next.revision &&
    prev.sessionIdentityKey === next.sessionIdentityKey &&
    prev.status === next.status
  );
}

export function WorkspaceShellClient() {
  const kernel = useKernel();
  const [stageRecovery, setStageRecovery] =
    useState<StageRecoveryResourceState | null>(null);
  const handleStageRecoveryChange = useCallback(
    (next: StageRecoveryResourceState | null) => {
      setStageRecovery((prev) =>
        stageRecoveryStateEqual(prev, next) ? prev : next,
      );
    },
    [],
  );
  const savedPlayback = useSavedResultsPlaybackSelection();
  const savedRun = useSavedRunSelection();
  const sessions = useSessionCollection();
  const project = useProjectDocumentSnapshot();
  const sessionTabAddress = useSessionTabAddress();
  const homeOpen = useHomeViewOpen();
  const activeAnalysisSource = useAnalysisContextSelector(
    (state) => state.activeSource,
    { store: kernel.analysisContext },
  );
  const emptySessionAnalyzeActive = useAnalyzeShellState(
    (state) => state.emptySessionAnalyzeActive,
  );
  const activeAnalyzeTab = useActiveAnalyzeSessionTab();

  // Wire layout.openSavedResults() to dispatch analyze.openForSource cleanly
  // and let analyzeSessionTabs restore the live viewport tab when returning.
  useEffect(() => {
    kernel.layout.setCommandExecutor((commandId, input) =>
      kernel.commands.execute(
        commandId,
        createCommandContext("workspace", kernel, { input }),
      ),
    );
    const unbindAnalysisContext = kernel.analysisContext
      ? analyzeSessionTabs.bindAnalysisContext(kernel.analysisContext)
      : () => {};
    const unbindAnalyzeWorkspace = kernel.analyzeWorkspace
      ? analyzeSessionTabs.bindAnalyzeWorkspace(kernel.analyzeWorkspace)
      : () => {};
    const unbindViewport = analyzeSessionTabs.bindViewportRestore(
      () => kernel.layout.get().activeViewportMainModuleId,
      (moduleId) => kernel.layout.setActiveViewportMainModule(moduleId),
    );
    return () => {
      unbindAnalysisContext();
      unbindAnalyzeWorkspace();
      unbindViewport();
      kernel.layout.setCommandExecutor(null);
    };
  }, [kernel]);

  const sessionStatus = useSessionBootstrapStatus({
    collection: sessions.resource.data,
    enabled: sessions.state === "ready",
  });
  const identity = sessionStatus.identity;
  const statusError =
    sessions.state === "ready" &&
    sessionStatus.status === "error" &&
    !identity;
  const statusInconsistent =
    sessions.state === "ready" &&
    sessionStatus.status === "ready" &&
    (sessions.resource.data?.sessions.length ?? 0) > 0 &&
    !identity;
  const sessionState = statusError
    ? "status-error"
    : statusInconsistent
      ? "status-inconsistent"
      : sessions.state === "ready" && !identity
        ? "loading"
        : sessions.state;
  const sessionScopeKey = sessionRequestScopeKey(identity);

  const workspaceSessionMode = activeAnalyzeTab
    ? activeAnalyzeTab.mode
    : resolveWorkspaceSessionMode({
        sessionReady: sessionState === "ready",
        // Never flicker into read-only Analyze mode while a live session is loading or replacing.
        projectReady: project.state === "ready" && sessionState !== "loading",
        hasSavedRun: Boolean(savedRun),
        hasStandaloneSavedPlayback: Boolean(
          savedPlayback && !savedPlayback.studyResult,
        ),
        activeAnalysisSource,
        emptySessionAnalyzeActive,
      });

  const startOwnsPage = workspaceSessionMode === null;
  const platformHealth = usePlatformHealthResource({ enabled: startOwnsPage });
  const refetchSessions = sessions.resource.refetch;
  const refetchStatus = sessionStatus.refetch;
  const collectionStatus = sessions.resource.status;

  // Realtime starts only after a session identity is confirmed. While no
  // session is confirmed, discover launcher sessions and recover transient
  // collection failures without relaxing the no-session creation guard.
  useEffect(() => {
    if (
      (sessions.state !== "no-session" && sessions.state !== "error") ||
      (collectionStatus !== "ready" && collectionStatus !== "error")
    ) {
      return;
    }
    let refreshStarted = false;
    let timer: number | null = null;
    const refreshVisibleCollection = () => {
      if (refreshStarted || document.visibilityState !== "visible") return;
      refreshStarted = true;
      if (timer !== null) window.clearTimeout(timer);
      refetchSessions();
    };
    timer = window.setTimeout(refreshVisibleCollection, 5_000);
    document.addEventListener("visibilitychange", refreshVisibleCollection);
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      document.removeEventListener(
        "visibilitychange",
        refreshVisibleCollection,
      );
    };
  }, [collectionStatus, refetchSessions, sessions.state]);

  const retryStatusAndCollection = useCallback(() => {
    refetchSessions();
    refetchStatus();
  }, [refetchSessions, refetchStatus]);
  const onRetry =
    sessionState === "status-error"
      ? refetchStatus
      : sessionState === "status-inconsistent"
        ? retryStatusAndCollection
        : sessionState === "loading" && sessions.state === "ready"
          ? refetchStatus
          : refetchSessions;

  // The overlay is a visit, not a mode: starting or opening something, or the
  // workspace going away, ends it so it cannot reappear on top of the next one.
  // A session confirmed during initial discovery is not a visit ending: a /home
  // address may have opened Home while an existing session was still loading.
  const shownScopeKey = useRef<string | null>(null);
  const initialDiscoverySettled = useRef(false);
  useEffect(() => {
    const previous = shownScopeKey.current;
    shownScopeKey.current = sessionScopeKey;

    if (sessionState === "no-session") {
      initialDiscoverySettled.current = true;
      // Discovery confirmed there is no existing session: clear any
      // speculative Home overlay opened before the collection answered,
      // unless a standalone Analyze workspace already owns the shell.
      if (startOwnsPage || previous !== null) {
        homeView.closeForActiveSession(identity?.sessionId);
      }
      return;
    }

    if (previous === null && sessionScopeKey !== null) {
      if (!initialDiscoverySettled.current) {
        // Route sync may have opened /home/<section> before the first
        // collection request. Confirming that initial session does not count
        // as changing a previously visible workspace.
        initialDiscoverySettled.current = true;
        return;
      }
      homeView.closeForActiveSession(identity?.sessionId);
      return;
    }

    if (previous !== sessionScopeKey) {
      initialDiscoverySettled.current = true;
      homeView.closeForActiveSession(identity?.sessionId);
    }
  }, [identity?.sessionId, sessionScopeKey, sessionState, startOwnsPage]);

  // If a live session connects while the user was in empty-session Analyze, clear the empty flag.
  useEffect(() => {
    if (sessionState === "ready" && emptySessionAnalyzeActive) {
      analyzeShellState.closeEmptySessionAnalyze();
    }
  }, [emptySessionAnalyzeActive, sessionState]);

  // The static shell has no address until hydration. Keep it neutral until
  // the address is known, or a requested session is confirmed or ruled out.
  const awaitingSession =
    !homeOpen && sessionTabAddress !== false && sessionState !== "no-session";
  const homeState = sessionState === "ready" ? "loading" : sessionState;
  const externallyHostedSplash = startupSplashBridge.isExternallyHosted();
  const desktopSplashHosted = useDesktopSplashHosted();
  const externalSplash = useStartupSplashState();
  const [localPresented, setLocalPresented] = useState(false);
  const [initialSessionCheckDone, setInitialSessionCheckDone] = useState(false);
  if (!initialSessionCheckDone && (!startOwnsPage || homeState !== "loading")) {
    setInitialSessionCheckDone(true);
  }
  const reveal = useCallback(() => setLocalPresented(true), []);
  const presented =
    desktopSplashHosted || (externallyHostedSplash ? externalSplash.presented : localPresented);
  const connecting = startOwnsPage && awaitingSession;
  const splashTarget = connecting ? "session" : startOwnsPage ? "home" : "workspace";
  const splashChecking = startOwnsPage && homeState === "loading" && !initialSessionCheckDone;
  const splashCollectionReady = sessions.state === "ready";
  const splashError =
    !connecting || homeState === "loading" || homeState === "no-session"
      ? null
      : homeState;

  useEffect(() => {
    if (!externallyHostedSplash) return;
    startupSplashBridge.publishFromShell({
      target: splashTarget,
      checking: splashChecking,
      collectionReady: splashCollectionReady,
      error: splashError,
      onRetry,
    });
  }, [
    externallyHostedSplash,
    onRetry,
    splashChecking,
    splashCollectionReady,
    splashError,
    splashTarget,
  ]);

  useEffect(() => {
    if (!isDesktopSplashHosted()) return;
    void notifyDesktopStartupStage("mounting-ui", 80, "Mounting Control Room…");
  }, []);

  const readyToRevealDesktop = (!splashChecking && !connecting) || Boolean(splashError);
  useEffect(() => {
    if (!isDesktopSplashHosted() || !readyToRevealDesktop) return;
    if (typeof document === "undefined") {
      void revealDesktopWindow();
      return;
    }
    const hasPendingSlot = () => Boolean(document.querySelector("[data-fm-slot-loading]"));
    if (!hasPendingSlot()) {
      void revealDesktopWindow();
      return;
    }
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      observer?.disconnect();
      window.clearTimeout(fallbackTimer);
      void revealDesktopWindow();
    };
    const observer =
      typeof MutationObserver !== "undefined" && document.body
        ? new MutationObserver(() => {
            if (!hasPendingSlot()) finish();
          })
        : null;
    if (observer && document.body) {
      observer.observe(document.body, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["data-fm-slot-loading"],
      });
    }
    const fallbackTimer = window.setTimeout(finish, 1500);
    return () => {
      settled = true;
      observer?.disconnect();
      window.clearTimeout(fallbackTimer);
    };
  }, [readyToRevealDesktop]);

  return (
    <StageRecoveryResourceContext.Provider value={stageRecovery}>
      {!externallyHostedSplash && !desktopSplashHosted && !presented && (
        <SessionAssembly
          target={splashTarget}
          collectionReady={splashCollectionReady}
          checking={splashChecking}
          error={splashError}
          onRetry={onRetry}
          onPresented={reveal}
        />
      )}
      {workspaceSessionMode !== null ? (
        <UnifiedWorkspaceShell
          key={
            activeAnalyzeTab
              ? `analyze-tab:${activeAnalyzeTab.id}`
              : `workspace-live:${identity?.sessionId ?? "current"}`
          }
          mode={workspaceSessionMode}
          presented={presented}
          onStageRecoveryChange={handleStageRecoveryChange}
        />
      ) : (
        <>
          <SlotHost slotId="app-menu" />
          {awaitingSession ? (
            <>
              <RuntimeDegradedBanner compact />
              <SessionConnectionStatus error={splashError} onRetry={onRetry} />
            </>
          ) : (
            <HomeShell
              state={homeState}
              onRetry={onRetry}
              platformHealth={platformHealth}
            />
          )}
        </>
      )}
      <KernelNotificationBridge
        bus={kernel.bus}
        connectionStatusVisible={startOwnsPage && homeState !== "no-session"}
        runtimeStatusVisible={startOwnsPage && platformHealth.data?.status === "degraded"}
      />
      <CommandFeedbackPresenter />
      <ToastHost />
    </StageRecoveryResourceContext.Provider>
  );
}

function LiveSimulationStartupOverlayHost({
  children,
  presented,
  onStageRecoveryChange,
}: {
  readonly children?: ReactNode;
  readonly presented: boolean;
  readonly onStageRecoveryChange?: (
    state: StageRecoveryResourceState | null,
  ) => void;
}) {
  const startupState = useSimulationStartupOverlayState();
  const stageExecution = useStageExecutionResource();
  const sessionIdentity = useSessionResourceIdentity();
  const sessionIdentityKey = sessionIdentity
    ? sessionResourceIdentityKey(sessionIdentity)
    : null;
  const hasFailedStage = Boolean(
    stageExecution.data?.stages.some((stage) => stage.status === "failed"),
  );
  const hasPreparationFailure = Boolean(
    startupState.failure && startupState.preparation,
  );
  const [recoverySessionKey, setRecoverySessionKey] = useState<string | null>(null);
  const recoveryEnabled = Boolean(
    sessionIdentityKey &&
      (hasFailedStage ||
        hasPreparationFailure ||
        recoverySessionKey === sessionIdentityKey),
  );
  const nextRecoverySessionKey = recoveryEnabled ? sessionIdentityKey : null;
  if (recoverySessionKey !== nextRecoverySessionKey) {
    setRecoverySessionKey(nextRecoverySessionKey);
  }
  const failureRevision = hasFailedStage && stageExecution.data
    ? JSON.stringify(["execution", stageExecution.data.run_id, stageExecution.data.revision])
    : hasPreparationFailure && startupState.preparation
      ? JSON.stringify(["preparation", startupState.preparation.preparation_id, startupState.preparation.revision])
      : null;
  const stageRecovery = useStageRecoveryResource(sessionIdentity, recoveryEnabled, failureRevision);
  useEffect(() => {
    onStageRecoveryChange?.(stageRecovery);
  }, [onStageRecoveryChange, stageRecovery]);
  useEffect(() => {
    return () => {
      onStageRecoveryChange?.(null);
    };
  }, [onStageRecoveryChange]);
  const managedRecoveryActive = Boolean(stageRecovery.data?.notice);
  const stageRecoverySettled =
    stageRecovery.sessionIdentity === null ||
    ["ready", "stale", "error"].includes(stageRecovery.status);
  return (
    <StageRecoveryResourceContext.Provider value={stageRecovery}>
      <SimulationStartupOverlayView
        managedRecoveryActive={managedRecoveryActive}
        managedRecoveryResolved={stageRecoverySettled}
        state={startupState}
      />
      {/* Load recovery data under the startup cover. Mount the alert only when
          its safe action can receive focus outside the native modal dialog. */}
      {presented ? (
        <StageRecoveryDialogHost
          preparation={startupState.preparation}
          refetchPreparation={startupState.refetchPreparation}
          resource={stageRecovery}
          stageExecution={stageExecution}
        />
      ) : null}
      {children}
    </StageRecoveryResourceContext.Provider>
  );
}

/**
 * Single unified WorkspaceShell parameterized by `workspaceSessionMode`
 * (`live-session | empty-session | project-readonly | standalone-folder`).
 *
 * Retires the crippled `SavedResultsWorkspaceShell` and dead `ProjectWorkspaceShell`
 * ("Field preview is not available yet") so all 4 modes render full `AnalyzeStudioHost`,
 * contextual Mauve rails, `Inspector`, bottom dock, and `StatusBarModule`.
 */
function UnifiedWorkspaceShell({
  mode,
  presented,
  onStageRecoveryChange,
}: {
  readonly mode: WorkspaceSessionMode;
  readonly presented: boolean;
  readonly onStageRecoveryChange?: (
    state: StageRecoveryResourceState | null,
  ) => void;
}) {
  const kernel = useKernel();
  const homeOpen = useHomeViewOpen();
  const savedPlayback = useSavedResultsPlaybackSelection();
  const savedRun = useSavedRunSelection();

  // In non-live modes, activate Analyze Studio immediately, keep Live tabs disabled,
  // and fold the empty live telemetry bottom dock so Analyze charts get full height.
  // When returning to a live session after a non-live mode forced Analyze Studio,
  // restore 3D View as the default live viewport surface.
  useEffect(() => {
    if (mode !== "live-session") {
      if (kernel.layout.get().activeViewportMainModuleId !== ANALYZE_VIEWPORT_MODULE_ID) {
        kernel.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
      }
      analyzeShellState.setForcedAnalyzeByNonLiveMode(true);
      analyzeShellState.setLeftDrawerView("analyze-tree");
      setBottomDockExpanded(false, { persist: false });
      return;
    }
    if (analyzeShellState.getSnapshot().forcedAnalyzeByNonLiveMode) {
      analyzeShellState.setForcedAnalyzeByNonLiveMode(false);
      if (kernel.layout.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID) {
        kernel.layout.setActiveViewportMainModule("viewport-3d");
      }
    }
  }, [kernel.layout, mode]);

  // Bridge legacy workspace.open-results-folder / savedPlayback into AnalysisContextStore.
  useEffect(() => {
    if (!savedPlayback || savedPlayback.studyResult || !kernel.analysisContext) {
      return;
    }
    const sourceId = `saved-run:workspace-item:${savedPlayback.itemId}`;
    if (kernel.analysisContext.get().activeSource?.id === sourceId) return;
    kernel.analysisContext.applyOpenTarget({
      source: {
        kind: "saved-run",
        id: sourceId,
        runId: savedPlayback.itemId,
        workspaceItemId: savedPlayback.itemId,
        label: savedPlayback.name,
      },
      moduleId: "analysis.runs",
    });
  }, [kernel.analysisContext, savedPlayback]);

  // Bridge legacy workspace.open-saved-run into AnalysisContextStore.
  useEffect(() => {
    if (!savedRun || !kernel.analysisContext) return;
    const sourceId = `saved-run:${savedRun.projectId}:${savedRun.runId}`;
    if (kernel.analysisContext.get().activeSource?.id === sourceId) return;
    kernel.analysisContext.applyOpenTarget({
      source: {
        kind: "saved-run",
        id: sourceId,
        runId: savedRun.runId,
        projectId: savedRun.projectId,
        label: savedRun.runId,
      },
      moduleId: "analysis.runs",
    });
  }, [kernel.analysisContext, savedRun]);

  const contentScope = mode === "project-readonly" ? "project" : "session";

  return (
    <WorkspaceContentScopeProvider scope={contentScope} sessionMode={mode}>
      <SlotHost slotId="app-menu" />
      <SlotHost slotId="ribbon" />
      <RuntimeDegradedBanner hasWorkspaceDiagnostics={mode === "live-session"} />
      <WorkspaceRenderProfiler id="WorkspaceDockLayout">
        <WorkspaceDockLayout />
      </WorkspaceRenderProfiler>
      <SlotHost slotId="status-bar" />
      {homeOpen ? <HomeOverlay /> : null}
      <div className="fm-workspace-overlay-host">
        <SlotHost slotId="overlay" />
        {mode === "live-session" ? (
          <LiveSimulationStartupOverlayHost
            presented={presented}
            onStageRecoveryChange={onStageRecoveryChange}
          >
            <Suspense fallback={null}>
              <DeleteObjectImpactDialogHost />
              <ImportStlDialogHost />
              <ScriptAuthoringSessionBridge />
            </Suspense>
            <StlImportLimitDialogHost />
          </LiveSimulationStartupOverlayHost>
        ) : null}
      </div>
    </WorkspaceContentScopeProvider>
  );
}

function HomeShell({
  state,
  onRetry,
  platformHealth,
}: {
  readonly platformHealth: ReturnType<typeof usePlatformHealthResource>;
  readonly state:
    | "loading"
    | "error"
    | "status-error"
    | "status-inconsistent"
    | "no-session";
  readonly onRetry: () => void;
}) {
  const sessionUnavailable = state !== "no-session";
  const runtimeUnavailable = platformHealth.data?.status === "degraded";
  const startScreenFallback = (
    <StartScreenLoadingFallback
      mode={
        runtimeUnavailable
          ? "runtime-unavailable"
          : sessionUnavailable
            ? "reconnecting"
            : "empty"
      }
    />
  );

  return (
    <div
      className="fm-start-host"
      data-state={
        state === "no-session" ? "no-session" : "home-session-reconnecting"
      }
    >
      {sessionUnavailable ? (
        <div
          className="fm-start-session-status"
          data-session-connection={
            runtimeUnavailable ? "runtime-unavailable" : "reconnecting"
          }
          role="status"
        >
          <span>
            {runtimeUnavailable
              ? "Runtime execution is unavailable. Home, Analyze Studio, and diagnostics remain available."
              : "Session services are reconnecting. Home and Analyze Studio remain available."}
          </span>
          <Button
            size="sm"
            type="button"
            variant="ghost"
            onClick={() => {
              platformHealth.refetch();
              onRetry();
            }}
          >
            {runtimeUnavailable ? "Refresh status" : "Retry"}
          </Button>
        </div>
      ) : null}
      <RuntimeDegradedBanner compact />
      <SlotHost loadingFallback={startScreenFallback} slotId="start-screen" />
      <div className="fm-workspace-overlay-host">
        <SlotHost slotId="overlay" />
      </div>
    </div>
  );
}

function SessionConnectionStatus({
  error,
  onRetry,
}: {
  readonly error: "error" | "status-error" | "status-inconsistent" | null;
  readonly onRetry: () => void;
}) {
  const detail = error === "status-inconsistent"
    ? "The session changed while it was opening. Refresh its status or choose another session."
    : error === "status-error"
      ? "Fullmag found the session but could not read its status."
      : error
        ? "Fullmag could not reach the session service. Check the connection and try again."
        : "Waiting for Fullmag to confirm the active session.";
  return (
    <main
      className="grid h-full min-h-0 place-content-center gap-3 bg-fm-app p-8 text-center text-fm-primary"
      data-session-connection-status=""
      id="fm-main-content"
    >
      <div role={error ? "alert" : "status"}>
        <h1 className="m-0 font-fm-ui text-fm-lg font-semibold">
          {error ? "Couldn’t open the session" : "Connecting to session"}
        </h1>
        <p className="m-0 text-fm-secondary">{detail}</p>
      </div>
      <div className="flex justify-center gap-2">
        <Button type="button" variant="ghost" onClick={() => homeView.open("home")}>Home</Button>
        {error && <Button type="button" variant="primary" onClick={onRetry}>Retry</Button>}
      </div>
    </main>
  );
}

function StartScreenLoadingFallback({
  mode,
}: {
  readonly mode: "reconnecting" | "runtime-unavailable" | "empty" | "overlay";
}) {
  const detail =
    mode === "runtime-unavailable"
      ? "Runtime execution is unavailable. Home and diagnostics remain available."
      : mode === "reconnecting"
        ? "Session services are reconnecting. Home remains available."
        : mode === "empty"
          ? "Start from an empty FDM or FEM problem, open Analyze Studio, or open a project archive."
          : "Home remains available while its module finishes loading.";
  return (
    <main
      className="grid h-full min-h-0 place-content-center gap-2 bg-fm-app p-8 text-center text-fm-primary"
      data-start-screen-fallback={mode}
      id="fm-main-content"
    >
      <h1 className="m-0 font-fm-ui text-fm-lg font-semibold">
        Welcome to Fullmag
      </h1>
      <p className="m-0 text-fm-secondary">{detail}</p>
    </main>
  );
}

export function ActiveWorkspaceShell({
  mode = "live-session",
}: {
  readonly mode?: WorkspaceSessionMode;
} = {}) {
  const kernel = useKernel();
  const [stageRecovery, setStageRecovery] =
    useState<StageRecoveryResourceState | null>(null);
  const handleStageRecoveryChange = useCallback(
    (next: StageRecoveryResourceState | null) => {
      setStageRecovery((prev) =>
        stageRecoveryStateEqual(prev, next) ? prev : next,
      );
    },
    [],
  );
  return (
    <StageRecoveryResourceContext.Provider value={stageRecovery}>
      <UnifiedWorkspaceShell
        mode={mode}
        presented
        onStageRecoveryChange={handleStageRecoveryChange}
      />
      <KernelNotificationBridge bus={kernel.bus} />
      <CommandFeedbackPresenter />
      <ToastHost />
    </StageRecoveryResourceContext.Provider>
  );
}
function RuntimeDiagnostics({
  children,
  compact,
}: {
  readonly children: ReactNode;
  readonly compact: boolean;
}) {
  if (!compact) return <>{children}</>;
  return (
    <details className="fm-runtime-degraded-banner__details">
      <summary>Runtime diagnostics</summary>
      <div
        aria-label="Runtime failure details"
        className="fm-runtime-degraded-banner__body"
        role="region"
        tabIndex={0}
      >
        {children}
      </div>
    </details>
  );
}

function RuntimeDegradedBanner({
  hasWorkspaceDiagnostics = false,
  compact = false,
}: {
  readonly compact?: boolean;
  readonly hasWorkspaceDiagnostics?: boolean;
}) {
  const kernel = useKernel();
  // An idle healthy workspace issues no periodic requests. Health is read on
  // mount, again whenever the realtime connection changes or the page becomes
  // visible, and polled only while the runtime is already degraded.
  const health = usePlatformHealthResource();
  const degraded = health.data?.status === "degraded";
  const realtime = useRealtimeConnection();
  const refetchHealth = health.refetch;
  useEffect(() => {
    refetchHealth();
  }, [realtime.status, realtime.disrupted, refetchHealth]);
  useEffect(() => {
    const refreshVisible = () => {
      if (document.visibilityState === "visible") refetchHealth();
    };
    document.addEventListener("visibilitychange", refreshVisible);
    return () => {
      document.removeEventListener("visibilitychange", refreshVisible);
    };
  }, [refetchHealth]);
  useEffect(() => {
    if (!degraded) return;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") refetchHealth();
    }, 5_000);
    return () => {
      clearInterval(timer);
    };
  }, [degraded, refetchHealth]);
  const runtimeService = usePlatformRuntimeServiceResource({
    enabled: degraded,
    pollIntervalMs: degraded ? 5_000 : 0,
  });
  const taskState = useSessionStatusSelector(
    (status) => status.data?.solver.state ?? null,
    { enabled: hasWorkspaceDiagnostics },
  );
  const runId = useSessionStatusSelector(
    (status) => status.data?.run?.run_id ?? null,
    { enabled: hasWorkspaceDiagnostics },
  );
  const taskFailed =
    hasWorkspaceDiagnostics &&
    (taskState === "error" || taskState === "failed");
  const stageExecution = useStageExecutionResource({ enabled: taskFailed });
  // The hook fences session/request identity. Also require the current run;
  // a cached stage from another run must never explain this task's failure.
  const failedStage =
    stageExecution.status === "ready" &&
    runId !== null &&
    stageExecution.data?.run_id === runId
      ? stageExecution.data.stages.find((stage) => stage.status === "failed")
      : undefined;

  if (!degraded && !taskFailed) return null;

  const service = runtimeService.data;
  const reasonCode = service?.reason.code.trim();
  const reasonMessage = service?.reason.message.trim();
  return (
    <div
      aria-label={
        degraded ? "Native runtime degraded" : "Simulation task failed"
      }
      className="fm-runtime-degraded-banner"
      data-runtime-state={health.data?.status ?? "unavailable"}
      data-task-state={taskFailed ? taskState : undefined}
      role="alert"
    >
      <div className="fm-runtime-degraded-banner__copy">
        <strong>
          {degraded
            ? "Native runtime is degraded. New computation requests are blocked."
            : "Simulation task failed. Inspect its diagnostics before starting another run."}
        </strong>
        <RuntimeDiagnostics compact={compact}>
          {degraded ? (
            <span>
              {reasonMessage ||
                (runtimeService.status === "error"
                  ? "Runtime diagnostics are temporarily unavailable."
                  : "Loading the runtime failure reason.")}
            </span>
          ) : null}
          {degraded && service ? (
            <span className="fm-runtime-degraded-banner__reason">
              Runtime service: {service.state}
              {reasonCode ? ` · Reason: ${reasonCode}` : ""}
            </span>
          ) : null}
          {taskFailed ? (
            <>
              <span className="break-words">
                Task status: {taskState}
                {runId ? ` · Run: ${runId}` : ""}
              </span>
              <span>
                Stage:{" "}
                {failedStage?.label ||
                  failedStage?.stage_id ||
                  (stageExecution.status === "loading"
                    ? "Loading failure stage…"
                    : "Not published for this run")}
              </span>
              <span className="break-words">
                Cause:{" "}
                {failedStage?.state_transition_reason?.trim() ||
                  (stageExecution.status === "loading"
                    ? "Loading failure details…"
                    : "No detailed cause is available; inspect the engine log and command history.")}
              </span>
            </>
          ) : null}
          <span>
            No computation will be rerun automatically. API diagnostics remain
            available; previously loaded results are retained. Inspect the runtime
            logs for the failed stage and cause. A task&apos;s completion status
            is shown separately from API availability.
          </span>
          {hasWorkspaceDiagnostics ? (
            <div
              role="group"
              className="flex flex-wrap gap-2"
              aria-label="Runtime failure diagnostics"
            >
              <Button
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => {
                  homeView.close();
                  kernel.layout.openBottomPanel("engine");
                }}
              >
                Open engine log
              </Button>
              <Button
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => {
                  homeView.close();
                  kernel.layout.openBottomPanel("operations");
                }}
              >
                Inspect commands
              </Button>
            </div>
          ) : (
            <span>
              No workspace is loaded. Inspect the backend container log for
              startup details.
            </span>
          )}
        </RuntimeDiagnostics>
      </div>
    </div>
  );
}

/**
 * The start screen laid over a mounted workspace. Hiding the workspace with
 * visibility (see layout.css) rather than unmounting keeps its WebGL context,
 * drafts and undo history alive while the user looks at Home.
 */
function HomeOverlay() {
  return (
    <div className="fm-home-overlay" data-state="home-overlay">
      <SlotHost
        loadingFallback={<StartScreenLoadingFallback mode="overlay" />}
        slotId="start-screen"
      />
    </div>
  );
}

"use client";

import { useSavedRunSelection } from "./saved-results/useSavedRun";
import { SavedRunController } from "./saved-results/SavedRunController";
import { openSavedRun } from "./saved-results/openSavedRun";
import { SavedResultsPlaybackController } from "./saved-results/SavedResultsPlaybackController";
import { analyzeSessionTabs } from "./layout/analyzeSessionTabs";
import { homeView } from "./layout/homeView";
import { sessionPreviewSelection } from "./layout/sessionPreviewSelection";

import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";

import {
  DIAGNOSTICS_SESSION_ERRORS_PATH,
  MODEL_SCENE_PATH,
  SESSION_CURRENT_PATH,
  SESSIONS_PATH,
  VISUALIZATION_STATE_PATH,
} from "./api/apiPaths";
import { planarMonitorFramePreviewStore } from "./workspace/planarMonitorFramePreview";
import type {
  LiveStatusResource,
  ResourceRevision,
  SessionListResource,
  VisualizationStatePatch,
  VisualizationStateResource,
} from "./api/apiTypes";
import {
  createBinaryDecodeScheduler,
  type BinaryDecodeDiagnosticEvent,
} from "./api/binaryDecodeScheduler";
import { ControlRoomApi, ControlRoomApiError } from "./api/ControlRoomApi";
import {
  canonicalizeApiDiagnosticPath,
  resolveControlRoomApiBase,
  resolveControlRoomWebSocketUrl,
  sessionEventsWsPath,
} from "./api/apiRuntimeTarget";
import { normalizeQuantityIdOrDefault } from "./api/quantityIds";
import { isRequestDiagnosticFailure, RequestDiagnosticsController } from "./api/RequestDiagnosticsController";
import { GEOMETRY_LIFECYCLE_COMMANDS } from "./authoring/geometryLifecycleCommandContributions";
import { MAGNETIZATION_TEXTURE_COMMANDS } from "./authoring/magnetization-texture/commands";
import { REGION_COMMANDS } from "./authoring/regionCommandContributions";
import { createCommandContext } from "./commands/commandContext";
import { CommandRegistry } from "./commands/CommandRegistry";
import { createCommandSessionScopeSource } from "./commands/commandSessionScopeSource";
import {
  dispatchShortcutCommand,
} from "./commands/commandShortcuts";
import { CommandDiagnosticsController } from "./commands/CommandDiagnosticsController";
import { CommandFeedbackController } from "./commands/CommandFeedbackController";
import { createStudyComputeObservationStore } from "./commands/studyComputeObservations";
import { isMeshBuildConfirmCommandId } from "./authoring/meshBuildConfirmation";
import { EventBus } from "./events/EventBus";
import type { KernelEventMap } from "./events/eventTypes";
import {
  performanceDiagnosticsEnabledFromBrowserConfig,
  type BrowserFullmagConfig,
} from "./browserFullmagConfig";
import {
  DIAGNOSTIC_EVENT_NAMES,
  DiagnosticRecorderController,
} from "./performance/diagnostic-recorder/DiagnosticRecorderController";
import { recordDiagnosticBrowserSnapshot } from "./performance/diagnostic-recorder/diagnosticBrowserSnapshot";
import { installDiagnosticConsoleCapture } from "./performance/diagnostic-recorder/diagnosticConsoleCapture";
import { resolveDiagnosticRecorderConfig } from "./performance/diagnostic-recorder/diagnosticRecorderConfig";
import {
  buildSessionErrorScopeKey,
  sessionErrorStore,
} from "./diagnostics/sessionErrorStore";
import { KernelContext } from "./KernelContext";
import { LayoutController } from "./layout/LayoutController";
import { SHELL_COMMANDS } from "./layout/shellCommands";
import { useDomainSetupNavigation } from "./layout/domainSetupNavigation";
import { ModuleRegistry } from "./module/ModuleRegistry";
import { startBrowserActivityDiagnostics } from "./performance/browserActivityDiagnostics";
import { startPerformanceMeasureDiagnostics } from "./performance/performanceMeasureDiagnostics";
import { installPerformanceMeasureGuard } from "./performance/performanceMeasureGuard";
import { RealtimeClient } from "./realtime/RealtimeClient";
import { RealtimeConnectionController } from "./realtime/RealtimeConnectionController";
import { RealtimeInvalidationBridge } from "./realtime/RealtimeInvalidationBridge";
import { useSimulationStartupOverlayVisibility } from "./layout/SimulationStartupOverlay";
import { connectWorkspaceSync } from "./resources/workspaceSync";
import { ResourceInvalidationController } from "./resources/ResourceInvalidationController";
import { sessionScopeKeyFromResourceKey, sharedResourceRuntimeStore } from "./resources/ResourceRuntimeStore";
import { resourceRuntimeKeyForClientScope } from "./resources/resourceClientScope";
import {
  acquireViewport3DWorkerRuntime,
  getViewport3DWorkerRuntimeSnapshot,
  viewport3DFieldUpdateHoldActive,
} from "@/modules/viewport-3d/public";
import {
  createViewport3DInactiveResourcePauseController,
} from "./resources/inactiveViewportResourcePolicy";
import {
  createHiddenDocumentResourcePauseController,
  createHiddenInstanceTabResourcePauseController,
} from "./resources/hiddenInstanceTabResourcePolicy";
import { listenForInstanceTabVisibility } from "./layout/instanceTabVisibility";
import { useRuntimeCommandControlResourceData } from "./resources/studyRuntimeResources";
import {
  confirmedSessionResourceIdentity,
  sessionCollectionTargetScope,
  sessionIdentityRecoveryRevision,
  sessionRequestScopeKey,
  sessionResourceIdentityFromStatus,
  sessionScopedResourceKey,
  type SessionResourceIdentity,
} from "./resources/sessionResourceIdentity";
import { SESSION_STATUS_RESOURCE_KEY, useSessionResourceIdentity } from "./resources/useSessionStatus";
import { useActiveSessionId, useSessionCollection } from "./resources/useSessionCollection";
import { isProjectWorkspaceCommand } from "./commands/projectWorkspaceCommandPolicy";
import { STUDY_RUNTIME_COMMANDS } from "./runtime/studyRuntimeCommandContributions";
import { createBuildStudyCommands } from "./runtime/buildStudyCommands";
import { SelectionController } from "./selection/SelectionController";
import type { KernelApi } from "./types";
import { ChartViewportHandoffController } from "./visualization/ChartViewportHandoffController";
import { CameraRegistryController } from "./visualization/CameraRegistryController";
import { AnalysisFieldOverlayController } from "./visualization/AnalysisFieldOverlayController";
import { ModeCompositionController } from "./visualization/ModeCompositionController";
import {
  buildDerivedDatasetOwnerKey,
  createAnalysisContextStore,
  createAnalyzeOpenIntentCommands,
  createAnalyzeWorkspaceStore,
  createDerivedDatasetRegistry,
  createOpenAnalyzeForSourceCommand,
  createSaveAnalyzeWorkspaceCommand,
  isExplicitNonLiveSourceForBackend,
  isStaleActiveStudySource,
  isStaleSessionBoundSavedRunSource,
} from "./analysis";
import { ANALYSIS_FIELD_OVERLAY_COMMANDS } from "./visualization/analysisFieldOverlayCommandContributions";
import { POSTPROCESSING_DEFINITION_COMMANDS } from "./analysis-modules/postprocessingCommandContributions";
import {
  ObjectVisualizationController,
  type VisualizationTargetPatch,
  type VisualizationTargetRef,
} from "./visualization/ObjectVisualizationController";
import { VisualizationDebugController } from "./visualization/VisualizationDebugController";
import { VisualizationRegistrySyncController } from "./visualization/VisualizationRegistrySyncController";
import { VISUALIZATION_TARGET_COMMANDS } from "./visualization/visualizationCommandContributions";
import { ObjectMoveToolController } from "./authoring/ObjectMoveToolController";
import { AuthoringHistoryController } from "./authoring/AuthoringHistoryController";
import { ObjectEditSessionController } from "./authoring/object-edit/ObjectEditSessionController";
import type { GeometryObjectDraft } from "./authoring/object-edit/objectEditTypes";
import { PendingFormRegistry } from "./authoring/PendingFormRegistry";
import { installPendingFormUnloadGuard } from "./authoring/pendingFormUnloadGuard";
import { exportControlRoomUiState } from "./persistence/controlRoomUiState";
import { exportReport } from "./persistence/skyrmionWorkspace";
import { ProjectDocumentController } from "./persistence/ProjectDocumentController";
import {
  DEFAULT_SERVER_RUNTIME_CONTEXT,
  RuntimeContextController,
  canUseLocalDesktopFs,
  needsSameOriginAuthGate,
} from "./runtime/runtimeContext";
import { RemoteAuthGate } from "./runtime/RemoteAuthGate";
import { createServerFileBrowserBridge } from "./runtime/serverFileBrowserBridge";
import { ServerFileBrowserHost } from "@/shared/files/ServerFileBrowserHost";
import { RunOutcomeConnector } from "./persistence/RunOutcomeConnector";
import { SessionThumbnailConnector } from "./persistence/SessionThumbnailConnector";
import {
  extractSceneRevisionFromResources,
  installFullmagTestHooksIfEnabled,
  readTestHookCodeMirrorView,
  readTestHookViewport3DCamera,
  readTestHookWebGLHealth,
  setTestHookViewport3DCamera,
} from "./testing/installFullmagTestHooks";
import { resolveControlRoomModules } from "@/modules";

installPerformanceMeasureGuard();

export interface KernelConnectionConfig {
  readonly allowLocalAuthoringPin?: boolean;
  readonly allowLocalBridgeCapability?: boolean;
  readonly authToken?: string | null;
  readonly baseUrl?: string;
  readonly credentialsMode?: RequestCredentials;
  readonly expectedApiInstance?: string | null;
  readonly sessionId?: string | null;
}

export interface KernelProviderProps {
  children: ReactNode;
  connection?: KernelConnectionConfig;
  sessionRuntimeEnabled?: boolean;
}

function createKernel(connection?: KernelConnectionConfig): KernelApi {
  const bus = new EventBus<KernelEventMap>();
  const diagnostics = new RequestDiagnosticsController();
  const browserConfig =
    typeof window === "undefined"
      ? undefined
      : (window as Window & { __FULLMAG_CONFIG__?: BrowserFullmagConfig })
          .__FULLMAG_CONFIG__;
  const diagnosticRecorder = new DiagnosticRecorderController({
    config: resolveDiagnosticRecorderConfig(browserConfig),
    diagnostics,
  });
  diagnosticRecorder.mark(DIAGNOSTIC_EVENT_NAMES.kernelCreated);
  const commandDiagnostics = new CommandDiagnosticsController();
  const binaryDecodeScheduler = createBinaryDecodeScheduler({
    onEvent: (event) => {
      recordBinaryDecodeDiagnostic(diagnosticRecorder, event);
    },
  });
  const commands = new CommandRegistry();
  const isExplicitRemote = Boolean(connection?.baseUrl);
  const api = new ControlRoomApi({
    allowLocalAuthoringPin: connection?.allowLocalAuthoringPin ?? !isExplicitRemote,
    allowLocalBridgeCapability: connection?.allowLocalBridgeCapability ?? !isExplicitRemote,
    authToken: connection?.authToken ?? null,
    baseUrl: connection?.baseUrl ?? resolveControlRoomApiBase(),
    binaryDecodeScheduler,
    credentialsMode: connection?.credentialsMode,
    diagnostics,
    ...(isExplicitRemote
      ? { expectedApiInstance: connection?.expectedApiInstance ?? null }
      : connection?.expectedApiInstance !== undefined
        ? { expectedApiInstance: connection.expectedApiInstance }
        : {}),
    getDiagnosticSessionScope: () => commands.getSessionScopeKey() ?? null,
    subscribeSessionScope: (listener) =>
      commands.subscribeSessionScope(() => listener(commands.getSessionScopeKey() ?? null)),
    sessionId: connection?.sessionId ?? null,
  });
  const runtimeContext = new RuntimeContextController({
    api,
    isExplicitRemote,
  });
  const serverFileBrowser = createServerFileBrowserBridge();
  const savedResultsPlayback = new SavedResultsPlaybackController();
  const savedRun = new SavedRunController();
  const projectDocument = new ProjectDocumentController(api, {
    captureWorkspace: () => ({
      ...exportControlRoomUiState({ layout }),
      ...exportReport(api.getActiveSessionId(), true),
    }),
    canUseLocalDesktopFs: () =>
      canUseLocalDesktopFs(runtimeContext.getSnapshot()),
  });
  commands.attachSessionScopeSource(
    createCommandSessionScopeSource(
      sharedResourceRuntimeStore,
      api.resourceCacheScope,
      () => api.getActiveSessionId(),
      (listener) => api.subscribeActiveSessionId(() => listener()),
    ),
  );
  commands.attach(bus);
  commands.attachDiagnostics(commandDiagnostics);
  const commandFeedback = new CommandFeedbackController(bus, {
    getSessionScopeKey: () => commands.getSessionScopeKey(),
    // The mesh build dialog observes and presents mesh run outcomes itself.
    isRunOutcomeSelfPresented: isMeshBuildConfirmCommandId,
    studyComputeObservations: createStudyComputeObservationStore(api.getBaseUrl()),
    subscribeSessionScope: (listener) => commands.subscribeSessionScope(listener),
  });

  const modules = new ModuleRegistry();
  const resources = new ResourceInvalidationController(bus);
  let previousActiveSessionId = api.getActiveSessionId();
  api.subscribeActiveSessionId((nextSessionId) => {
    const prevSessionId = previousActiveSessionId;
    previousActiveSessionId = nextSessionId;
    // Pinning from implicit `null` (`current`) to the exact session already
    // loaded (or advertised as `current` during initial page startup, e.g.
    // after reloading `/session/<id>`) must not discard and double-fetch every
    // cached session resource. Any real session switch or mismatched target
    // still invalidates immediately.
    if (prevSessionId === null && nextSessionId !== null) {
      const status = sharedResourceRuntimeStore.getSnapshot<LiveStatusResource>(
        resourceRuntimeKeyForClientScope(
          SESSION_STATUS_RESOURCE_KEY,
          api.resourceCacheScope,
        ),
      ).data;
      if (status?.session?.session_id === nextSessionId) {
        return;
      }
      if (!status) {
        const collection = sharedResourceRuntimeStore.getSnapshot<SessionListResource>(
          resourceRuntimeKeyForClientScope(SESSIONS_PATH, api.resourceCacheScope),
        ).data;
        const currentSession = collection?.sessions.find(
          (entry) => entry.current && entry.status !== "preview",
        );
        if (currentSession?.session_id === nextSessionId) {
          return;
        }
      }
    }
    const revision = `active-session:${nextSessionId ?? "current"}:${Date.now()}`;
    resources.invalidate(SESSION_STATUS_RESOURCE_KEY, revision);
    resources.invalidatePrefix(SESSION_CURRENT_PATH, revision);
  });
  const authoringHistory = new AuthoringHistoryController(api, resources);
  const objectEditSession = new ObjectEditSessionController<GeometryObjectDraft>();
  const pendingForms = new PendingFormRegistry();
  authoringHistory.subscribe(() => commands.refresh());
  pendingForms.subscribe(() => commands.refresh());
  objectEditSession.subscribe(() => commands.refresh());
  const selection = new SelectionController(bus);
  const layout = new LayoutController(bus);
  const objectMoveTool = new ObjectMoveToolController();
  const chartViewportHandoff = new ChartViewportHandoffController();
  bus.on("session:status-changed", ({ status }) => {
    if (status === "idle") {
      chartViewportHandoff.cancel("Session closed.");
      objectMoveTool.clear();
      authoringHistory.clear();
      objectEditSession.clear();
      pendingForms.clear();
    } else if (status !== "connected") {
      chartViewportHandoff.cancel("Session connection interrupted.");
      objectMoveTool.clear();
    }
  });
  const cameraRegistry = new CameraRegistryController({
    api: api.visualization,
    getSessionScopeKey: () => commands.getSessionScopeKey() ?? null,
  });
  cameraRegistry.setSessionScopeKey(null);
  const analysisFieldOverlay = new AnalysisFieldOverlayController();
  const modeComposition = new ModeCompositionController({
    getActiveModeComposition: (options) =>
      api.visualization.modeComposition.active(options),
    patchActiveModeComposition: (patch, options) =>
      api.visualization.modeComposition.patch(patch, options),
  });
  const visualization = new ObjectVisualizationController();
  const visualizationDebug = new VisualizationDebugController();
  const visualizationSync = new VisualizationRegistrySyncController({
    api: api.visualization,
    resourceCacheScope: api.resourceCacheScope,
    resources,
    onAcknowledgedTargetPatches: (state, _targetIds, transactionIds) =>
      visualization.acknowledgePendingTargetPatches(state, transactionIds),
    onRejectedTargetPatches: (targetIds, transactionIds) =>
      visualization.rejectPendingTargetPatches(targetIds, transactionIds),
  });
  const realtime = new RealtimeInvalidationBridge(resources, {
    bus,
    shouldSuppressInvalidation: (resourceKey, revision) =>
      visualizationSync.shouldSuppressInvalidation(resourceKey, revision) ||
      cameraRegistry.shouldSuppressInvalidation(resourceKey, revision),
  });
  const realtimeConnection = new RealtimeConnectionController();

  for (const cmd of SHELL_COMMANDS) {
    commands.register(cmd);
  }
  for (const cmd of GEOMETRY_LIFECYCLE_COMMANDS) {
    commands.register(cmd);
  }
  for (const cmd of STUDY_RUNTIME_COMMANDS) {
    commands.register(cmd);
  }
  for (const cmd of createBuildStudyCommands(commands)) {
    commands.register(cmd);
  }
  for (const cmd of MAGNETIZATION_TEXTURE_COMMANDS) {
    commands.register(cmd);
  }
  for (const cmd of REGION_COMMANDS) {
    commands.register(cmd);
  }
  for (const cmd of VISUALIZATION_TARGET_COMMANDS) {
    commands.register(cmd);
  }
  for (const cmd of ANALYSIS_FIELD_OVERLAY_COMMANDS) {
    commands.register(cmd);
  }
  for (const cmd of POSTPROCESSING_DEFINITION_COMMANDS) {
    commands.register(cmd);
  }
  const analysisContext = createAnalysisContextStore();
  const analyzeWorkspace = createAnalyzeWorkspaceStore();
  const derivedDatasets = createDerivedDatasetRegistry();
  const analyzeIntentDeps = {
    analysisContext,
    analyzeWorkspace,
    api,
    derivedRegistry: derivedDatasets,
    layout,
  };
  commands.register(createOpenAnalyzeForSourceCommand(analyzeIntentDeps));
  for (const intentCmd of createAnalyzeOpenIntentCommands(analyzeIntentDeps)) {
    commands.register(intentCmd);
  }
  commands.register(createSaveAnalyzeWorkspaceCommand(analyzeIntentDeps));

  commands.register({
    id: "workspace.open-results-folder", title: "Open Saved Results",
    group: "workspace-document", category: "File", scope: "global",
    isEnabled: () => true,
    run: async (context) => {
      const input = context.input as {itemId?: string; name?: string} | undefined;
      if (!input?.itemId || !input.name) return {status: "failed", message: "Select a result folder first."};
      if (objectEditSession.getSnapshot().dirty) {
        return {status: "failed", message: "Apply or cancel the current object edit before opening saved results."};
      }
      const transition = await pendingForms.prepareTransition({applyPendingChanges: false});
      try {
        await api.workspace.playback(input.itemId);
        transition.assertCurrent();
        if (objectEditSession.getSnapshot().dirty) {
          return {status: "failed", message: "Object edits changed while opening saved results."};
        }
        savedResultsPlayback.open({itemId: input.itemId, name: input.name});
        homeView.close();
        return {status: "completed", message: "Saved results opened read only."};
      } finally {
        transition.release();
      }
    },
  });

  commands.register({
    id: "workspace.open-saved-run", title: "Open Saved Run", group: "workspace-document",
    category: "File", scope: "global", requiresInput: true, isEnabled: () => true,
    run: async (context) => {
      const input = context.input as { projectId?: string; runId?: string } | undefined;
      if (!input?.projectId || !input.runId) return { status: "failed", message: "Project ID and run ID are required." };
      await openSavedRun({ savedRun, api, pendingForms, objectEditSession, savedResultsPlayback, visualization, selection, layout }, { projectId: input.projectId, runId: input.runId });
      return { status: "completed", message: "Saved run opened read only." };
    },
  });

  // Register modules and auto-register their contributed commands.
  for (const manifest of resolveControlRoomModules()) {
    modules.register(manifest);
    if (manifest.contributes?.commands) {
      for (const cmd of manifest.contributes.commands) {
        commands.register(cmd);
      }
    }
  }

  return {
    savedRun,
    savedResultsPlayback,
    api,
    analysisContext,
    analyzeWorkspace,
    derivedDatasets,
    analysisFieldOverlay,
    authoringHistory,
    objectEditSession,
    bus,
    chartViewportHandoff,
    cameraRegistry,
    commandDiagnostics,
    commandFeedback,
    commands,
    diagnostics,
    diagnosticRecorder,
    layout,
    modeComposition,
    modules,
    objectMoveTool,
    pendingForms,
    projectDocument,
    runtimeContext,
    hasServerFileBrowserHost: serverFileBrowser.hasHost,
    registerServerFileBrowserHost: serverFileBrowser.registerHost,
    requestServerFileBrowser: serverFileBrowser.request,
    realtime,
    realtimeConnection,
    resources,
    selection,
    visualization,
    visualizationDebug,
    visualizationSync,
  };
}

function recordBinaryDecodeDiagnostic(
  diagnosticRecorder: DiagnosticRecorderController,
  event: BinaryDecodeDiagnosticEvent,
): void {
  diagnosticRecorder.record({
    byteLength: event.payloadBytes,
    detail: {
      decoderKind: event.kind,
      errorName: event.errorName,
      outcome: event.outcome,
      path: event.path,
      queueWaitMs: event.queueWaitMs,
      worker: event.worker,
    },
    droppedCount: 0,
    durationMs: event.durationMs,
    id: "",
    kind: "binary-decode",
    lane: event.worker ? "worker" : "main-thread",
    name:
      event.outcome === "ok"
        ? "binary-decode.finished"
        : "binary-decode.error",
    severity:
      event.outcome === "error" || event.durationMs >= 100
        ? "warning"
        : "info",
    startTimeMs: Math.max(0, event.timestampMs - event.durationMs),
    timestampMs: event.timestampMs,
  });
}

function DiagnosticRecorderConnector({ kernel }: { kernel: KernelApi }) {
  useEffect(() => {
    const diagnosticWindow = window as Window & {
      __FULLMAG_DIAGNOSTIC_RECORDER_EXPORT__?: () => ReturnType<
        KernelApi["diagnosticRecorder"]["exportArtifact"]
      >;
    };
    const exportDiagnosticArtifact = () =>
      kernel.diagnosticRecorder.exportArtifact();
    diagnosticWindow.__FULLMAG_DIAGNOSTIC_RECORDER_EXPORT__ =
      exportDiagnosticArtifact;
    kernel.diagnosticRecorder.drainEarlyRecorder();
    recordDiagnosticBrowserSnapshot((record) => {
      kernel.diagnosticRecorder.record(record);
    });
    const cleanupConsoleCapture = installDiagnosticConsoleCapture({
      record: (record) => {
        kernel.diagnosticRecorder.record(record);
        if ("contextLost" in record) {
          if (record.contextLost) {
            sessionErrorStore.record({
              category: "frontend",
              code: "WEBGL_CONTEXT_LOST",
              detail:
                Object.keys(record.detail ?? {}).length > 0
                  ? JSON.stringify(record.detail, null, 2)
                  : null,
              message: "3D viewport WebGL context was lost.",
              severity: "error",
              source: record.name,
              timestampMs: record.timestampMs,
              title: "WebGL context lost",
            });
          }
          return;
        }
        if (
          (record.kind === "console" && record.level === "error") ||
          record.kind === "page-error" ||
          record.kind === "unhandled-rejection"
        ) {
          sessionErrorStore.record({
            category: "frontend",
            code:
              record.kind === "unhandled-rejection"
                ? "UNHANDLED_REJECTION"
                : record.kind === "page-error"
                  ? "WINDOW_ERROR"
                  : "CONSOLE_ERROR",
            detail:
              Object.keys(record.detail ?? {}).length > 0
                ? JSON.stringify(record.detail, null, 2)
                : null,
            message: record.message,
            path: record.source ?? null,
            severity: "error",
            source: record.name,
            timestampMs: record.timestampMs,
            title:
              record.kind === "unhandled-rejection"
                ? "Unhandled promise rejection"
                : record.kind === "page-error"
                  ? "Uncaught runtime error"
                  : "Console error",
          });
        }
      },
    });
    kernel.diagnosticRecorder.mark(DIAGNOSTIC_EVENT_NAMES.kernelProviderMounted);
    return () => {
      if (
        diagnosticWindow.__FULLMAG_DIAGNOSTIC_RECORDER_EXPORT__ ===
        exportDiagnosticArtifact
      ) {
        delete diagnosticWindow.__FULLMAG_DIAGNOSTIC_RECORDER_EXPORT__;
      }
      cleanupConsoleCapture();
    };
  }, [kernel]);

  return null;
}

function RealtimeConnector({ kernel, sessionIdentity }: { kernel: KernelApi; sessionIdentity: SessionResourceIdentity }) {
  const sessionScopeKey = sessionRequestScopeKey(sessionIdentity);
  const expectedRequestScopeEpoch = sessionIdentity?.requestScopeEpoch ?? null;
  const expectedSessionId = sessionIdentity?.sessionId ?? null;
  useEffect(() => {
    if (!expectedSessionId || !expectedRequestScopeEpoch || controlRoomRealtimeDisabledFromBrowser()) {
      return;
    }

    if (typeof WebSocket === "undefined") {
      return;
    }

    const url = resolveControlRoomWebSocketUrl(
      kernel.api.getBaseUrl(),
      sessionEventsWsPath(expectedSessionId),
      window.location.origin,
    );
    if (!url) {
      return;
    }

    const canResolveLocalBridgeToken =
      !kernel.api.getAuthToken() &&
      typeof kernel.api.isLocalBridgeCapabilityAllowed === "function" &&
      kernel.api.isLocalBridgeCapabilityAllowed() &&
      typeof kernel.api.resolveAuthToken === "function" &&
      wsUrlMatchesApiOrigin(url, kernel.api.getBaseUrl());

    const client = new RealtimeClient({
      authToken: kernel.api.getAuthToken(),
      resolveAuthToken: canResolveLocalBridgeToken
        ? () => kernel.api.resolveAuthToken()
        : undefined,
      beforeConnect: kernel.api.getExpectedApiInstance() ? async () => {
        try {
          await kernel.api.platform.health({
            priority: "low",
            signal: AbortSignal.timeout(3000),
          });
          return true;
        } catch (error) {
          if (error instanceof ControlRoomApiError && error.code === "API_INSTANCE_MISMATCH") return false;
          throw error;
        }
      } : undefined,
      bridge: kernel.realtime,
      diagnostics: kernel.diagnostics,
      expectedRequestScopeEpoch,
      expectedSessionId,
      sessionScopeKey,
      expectedApiInstance: kernel.api.getExpectedApiInstance(),
      onReconnected: () => {
        kernel.realtime.handleReconnect();
      },
      onScopeMismatch: () => {
        kernel.realtime.handleReconnect();
      },
      onStatusChange: (status) => {
        kernel.realtimeConnection.update(status);
        kernel.bus.emit("session:status-changed", { status });
      },
      url,
    });
    client.connect();
    return () => client.close();
  }, [kernel, sessionScopeKey, expectedRequestScopeEpoch, expectedSessionId]);

  return null;
}

function wsUrlMatchesApiOrigin(wsUrl: string, apiBaseUrl: string): boolean {
  try {
    const parsedWs = new URL(wsUrl);
    const parsedApi = new URL(apiBaseUrl);
    const expectedWsProtocol = parsedApi.protocol === "https:" ? "wss:" : "ws:";
    return (
      parsedWs.protocol === expectedWsProtocol &&
      parsedWs.hostname.toLowerCase() === parsedApi.hostname.toLowerCase() &&
      parsedWs.port === parsedApi.port
    );
  } catch {
    return false;
  }
}

function controlRoomRealtimeDisabledFromBrowser(): boolean {
  const auditWindow = window as Window & {
    __FULLMAG_CONFIG__?: { disableRealtime?: boolean };
  };
  return auditWindow.__FULLMAG_CONFIG__?.disableRealtime === true;
}

function CommandShortcutConnector({ kernel }: { kernel: KernelApi }) {
  const startupVisible = useSimulationStartupOverlayVisibility();
  const sessionIdentity = useSessionResourceIdentity();
  const sessionScopeKey = sessionRequestScopeKey(sessionIdentity);
  const runtimeResourceData = useRuntimeCommandControlResourceData({
    enabled: !startupVisible,
  });
  const runtimeResourceDataRef = useRef(runtimeResourceData);

  useEffect(() => {
    runtimeResourceDataRef.current = runtimeResourceData;
  }, [runtimeResourceData]);

  useEffect(() => {
    function handleKeyDown(event: KeyboardEvent): void {
      if (sessionPreviewSelection.getSnapshot() !== null) return;
      const context = createCommandContext("shortcut", kernel, {
        resourceData: runtimeResourceDataRef.current,
        sessionScopeKey,
        sourceDetail: "global",
      });
      dispatchShortcutCommand(kernel.commands, event, context);
    }

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [kernel, sessionScopeKey]);

  return null;
}

function ProjectWorkspaceShortcutConnector({
  kernel,
  canCreateSession,
}: {
  kernel: KernelApi;
  canCreateSession: boolean;
}) {
  useEffect(() => {
    const commands = {
      all: () => kernel.commands.all().filter((command) =>
        isProjectWorkspaceCommand(command.id) &&
        (canCreateSession || command.id !== "workspace.new-problem")),
      isEnabled: (id: string, context: Parameters<typeof kernel.commands.isEnabled>[1]) => kernel.commands.isEnabled(id, context),
      execute: (id: string, context: Parameters<typeof kernel.commands.execute>[1]) => kernel.commands.execute(id, context),
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (sessionPreviewSelection.getSnapshot() !== null) return;
      dispatchShortcutCommand(commands, event, createCommandContext("shortcut", kernel, {
        sessionScopeKey: null,
        sourceDetail: "project-workspace",
      }));
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [kernel, canCreateSession]);
  return null;
}

function SessionRuntimeConnectors({
  kernel,
  suspended = false,
}: {
  kernel: KernelApi;
  suspended?: boolean;
}) {
  if (suspended) return null;
  return <ActiveSessionRuntimeConnectors kernel={kernel} />;
}

function ActiveSessionRuntimeConnectors({ kernel }: { kernel: KernelApi }) {
  const sessions = useSessionCollection();
  const savedRun = useSavedRunSelection();
  return (
    <>
      <SessionErrorConnector kernel={kernel} />
      {savedRun ? (
        <ProjectWorkspaceShortcutConnector kernel={kernel} canCreateSession={false} />
      ) : sessions.state !== "ready" ? (
        <ProjectWorkspaceShortcutConnector kernel={kernel} canCreateSession={sessions.state === "no-session"} />
      ) : (
        <AvailableSessionRuntimeConnectors kernel={kernel} collection={sessions.resource.data} />
      )}
    </>
  );
}

function AvailableSessionRuntimeConnectors({ kernel, collection }: {
  kernel: KernelApi;
  collection: ReturnType<typeof useSessionCollection>["resource"]["data"];
}) {
  const activeSessionId = useActiveSessionId();
  const identity = useSessionResourceIdentity();
  const confirmedIdentity = confirmedSessionResourceIdentity(
    identity,
    collection,
    activeSessionId,
  );
  const scopeKey = sessionRequestScopeKey(confirmedIdentity);
  useLayoutEffect(() => {
    const clearRuntimeSelection = () => {
      if (kernel.selection.get().ref?.type !== "materialized-dataset") kernel.selection.clearForSessionTransition("workspace");
    };
    clearRuntimeSelection();
    return clearRuntimeSelection;
  }, [kernel, scopeKey]);
  // Declared after the clearing effect so a requested Universe selection is
  // applied after the session-transition clear, not wiped by it.
  useDomainSetupNavigation(kernel, confirmedIdentity?.sessionId ?? null, scopeKey);
  if (!confirmedIdentity) return null;
  return (
    <>
      <RealtimeConnector kernel={kernel} sessionIdentity={confirmedIdentity} />
      <CommandShortcutConnector kernel={kernel} />
      <VisualizationRegistrySyncConnector kernel={kernel} />
      <CameraRegistrySyncConnector kernel={kernel} sessionScopeKey={scopeKey!} />
      <RunOutcomeConnector kernel={kernel} sessionIdentity={confirmedIdentity} />
      <SessionThumbnailConnector kernel={kernel} sessionIdentity={confirmedIdentity} />
    </>
  );
}

function PendingFormUnloadGuardConnector({ kernel }: { kernel: KernelApi }) {
  const { pendingForms } = kernel;
  useEffect(
    () => (pendingForms ? installPendingFormUnloadGuard(pendingForms) : undefined),
    [pendingForms],
  );

  return null;
}

function VisualizationRegistrySyncConnector({ kernel }: { kernel: KernelApi }) {
  useEffect(() => {
    kernel.visualizationSync.start();
    return () => kernel.visualizationSync.stop();
  }, [kernel]);

  return null;
}

function CameraRegistrySyncConnector({ kernel, sessionScopeKey }: { kernel: KernelApi; sessionScopeKey: string }) {
  useEffect(() => {
    kernel.cameraRegistry.setSessionScopeKey(sessionScopeKey);
    return () => { kernel.cameraRegistry.stop(); kernel.cameraRegistry.setSessionScopeKey(null); };
  }, [kernel, sessionScopeKey]);
  useEffect(() => {
    kernel.cameraRegistry.start();
    return () => kernel.cameraRegistry.stop();
  }, [kernel, sessionScopeKey]);

  return null;
}

function BrowserAuditConnector({ kernel }: { kernel: KernelApi }) {
  const sessionIdentity = useSessionResourceIdentity();
  const sessionIdentityRef = useRef(sessionIdentity);
  useEffect(() => {
    sessionIdentityRef.current = sessionIdentity;
  }, [sessionIdentity]);
  useEffect(() => {
    // The browser driver is compiled only into the explicitly named audit
    // artifact. Ordinary production bundles never install this mutable hook.
    const auditBuild = process.env.NEXT_PUBLIC_AUDIT_BUILD === "1";
    if (process.env.NODE_ENV === "production" && !auditBuild) return;
    // Audit drivers address resources by their canonical path; the store keys
    // them by the confirmed session scope.
    const auditScopedResourceKey = (resourceKey: string) => {
      const identity = sessionIdentityRef.current;
      return identity && !resourceKey.includes("|")
        ? sessionScopedResourceKey(identity, resourceKey)
        : resourceKey;
    };
    const auditWindow = window as Window & {
      __FULLMAG_CONFIG__?: {
        allowMissingSessionSmoke?: boolean;
        disableRealtime?: boolean;
        enableAuditHooks?: boolean;
      };
      __FULLMAG_CONTROL_ROOM_AUDIT__?: {
        loadHysteresisReplaySnapshot: (input: {
          fieldVal?: number | null;
          fieldRevision?: string | number | null;
          mVal?: number | null;
          measurementAxis?: string | null;
          meshIdentity?: string | null;
          pointId: number;
          snapshotId: string;
          stageId: string;
        }) => void;
        returnHysteresisReplayToLive: (input?: {
          stageId?: string | null;
        }) => Promise<void>;
        setGlobalQuantity: (quantityId: string) => Promise<void>;
        queueGlobalQuantity: (quantityId: string) => void;
        flushVisualization: () => Promise<void>;
        setActiveViewportModule: (moduleId: "field-map" | "viewport-3d") => void;
        patchVisualization: (patch: VisualizationStatePatch) => Promise<void>;
        patchFdmVisualization: (patch: VisualizationTargetPatch) => void;
        readFdmVisualizationSettings: () => ReturnType<
          ObjectVisualizationController["getSettings"]
        >;
        readVisualizationTargetSettings: (
          target: VisualizationTargetRef,
        ) => ReturnType<ObjectVisualizationController["getSettings"]>;
        readVisualizationSyncSnapshot: () => ReturnType<
          VisualizationRegistrySyncController["getSnapshot"]
        >;
        readVisualizationControllerSnapshot: () => ReturnType<
          ObjectVisualizationController["getSnapshot"]
        >;
        readViewport3DFieldUpdateHoldActive: () => boolean;
        readActiveViewportModule: () => string;
        publishVisualizationState: (state: VisualizationStateResource) => void;
        readViewportAuditRuntime: () => {
          listenerCounts: ReturnType<typeof sharedResourceRuntimeStore.listenerCounts>;
          resources: ReturnType<typeof sharedResourceRuntimeStore.stats>;
          visualizationRevision: ResourceRevision | null;
          workers: ReturnType<typeof getViewport3DWorkerRuntimeSnapshot>;
        };
        setPlanarMonitorFrameVisible: (visible: boolean) => void;
        seedPlanarMonitorFramePreview: () => void;
        readViewportAuditResource: (resourceKey: string) => {
          data: unknown;
          error: string | null;
          revision: ResourceRevision | null;
          status: string;
        };
        invalidateResource: (
          resourceKey: string,
          revision: ResourceRevision,
        ) => void;
        injectViewportAuditListenerLeak: () => void;
        injectViewportAuditWorkerLeak: () => void;
      };
    };
    const browserConfig = auditWindow.__FULLMAG_CONFIG__;
    if (
      !browserConfig?.allowMissingSessionSmoke &&
      !browserConfig?.enableAuditHooks
    ) {
      return;
    }

    const auditApi = {
      loadHysteresisReplaySnapshot: (input: {
        fieldVal?: number | null;
        fieldRevision?: string | number | null;
        mVal?: number | null;
        measurementAxis?: string | null;
        meshIdentity?: string | null;
        pointId: number;
        snapshotId: string;
        stageId: string;
      }) => {
        const fieldVal = input.fieldVal ?? input.pointId;
        const mVal = input.mVal ?? 0;
        kernel.selection.set(
          {
            kind: "analysis.chart-point",
            label: `Point ${input.pointId} (${fieldVal} mT)`,
            nodeId: `analysis:hysteresis:${input.stageId}:point:${input.pointId}`,
            objectId: null,
            ref: {
              chartId: `hysteresis:${input.stageId}`,
              fieldRevision: input.fieldRevision ?? null,
              kind: "analysis.chart-point",
              measurementAxis: input.measurementAxis ?? null,
              meshIdentity: input.meshIdentity ?? null,
              nodeId: `analysis:hysteresis:${input.stageId}:point:${input.pointId}`,
              pointId: input.pointId,
              quantity: "m",
              quantityId: "m",
              rowIndex: input.pointId,
              seriesId: `hysteresis:${input.stageId}:m`,
              snapshotId: input.snapshotId,
              stageId: input.stageId,
              tableId: `hysteresis:${input.stageId}`,
              targetId: `hysteresis-step:${input.stageId}:${input.pointId}`,
              targetKind: "hysteresis-step",
              type: "analysis-chart-point",
              x: fieldVal,
              y: mVal,
            },
          },
          "analysis-plots",
        );
        kernel.layout.setActiveViewportMainModule("viewport-3d");
        kernel.layout.setFocusedSlot("viewport-main");
      },
      returnHysteresisReplayToLive: async (input?: {
        stageId?: string | null;
      }) => {
        await kernel.commands.execute(
          "hysteresis.return-to-live",
          createCommandContext("analysis-plots", kernel),
          { stageId: input?.stageId ?? null },
        );
      },
      setGlobalQuantity: async (quantityId: string) => {
        auditApi.queueGlobalQuantity(quantityId);
        await kernel.visualizationSync.flushNow();
      },
      queueGlobalQuantity: (quantityId: string) => {
        const activeQuantityId = normalizeQuantityIdOrDefault(quantityId);
        kernel.visualizationSync.queuePatch({
          active_quantity_id: activeQuantityId,
          quantity: { active_quantity_id: activeQuantityId },
        });
      },
      flushVisualization: () => kernel.visualizationSync.flushNow(),
      setActiveViewportModule: (moduleId: "field-map" | "viewport-3d") => {
        kernel.layout.setActiveViewportMainModule(moduleId);
        kernel.layout.setFocusedSlot("viewport-main");
      },
      patchVisualization: async (patch: VisualizationStatePatch) => {
        kernel.visualizationSync.queuePatch(patch);
        await kernel.visualizationSync.flushNow();
      },
      patchFdmVisualization: (patch: VisualizationTargetPatch) => {
        kernel.visualization.patchDefaults("fdm-domain", patch);
      },
       readFdmVisualizationSettings: () =>
         kernel.visualization.getSettings({
           id: "fdm-domain",
           kind: "fdm-domain",
           label: "FDM domain",
         }),
       readVisualizationTargetSettings: (target: VisualizationTargetRef) =>
         kernel.visualization.getSettings(target),
       readVisualizationSyncSnapshot: () => kernel.visualizationSync.getSnapshot(),
       readVisualizationControllerSnapshot: () => kernel.visualization.getSnapshot(),
      readViewport3DFieldUpdateHoldActive: () =>
        viewport3DFieldUpdateHoldActive(),
      readActiveViewportModule: () =>
        kernel.layout.get().activeViewportMainModuleId,
      publishVisualizationState: (state: VisualizationStateResource) => {
        // Runtime resources are keyed by the confirmed session scope; an
        // unscoped publication would never reach the mounted viewport.
        const identity = sessionIdentityRef.current;
        if (!identity) {
          throw new Error("Browser audit publication requires a confirmed session identity.");
        }
        sharedResourceRuntimeStore.updateData(
          resourceRuntimeKeyForClientScope(
            sessionScopedResourceKey(identity, VISUALIZATION_STATE_PATH),
            kernel.api.resourceCacheScope,
          ),
          state,
          state.revision,
        );
      },
      readViewportAuditRuntime: () => {
        const identity = sessionIdentityRef.current;
        return {
          listenerCounts: sharedResourceRuntimeStore.listenerCounts(),
          resources: sharedResourceRuntimeStore.stats(),
          visualizationRevision: identity
            ? sharedResourceRuntimeStore.getSnapshot(
                resourceRuntimeKeyForClientScope(
                  sessionScopedResourceKey(identity, VISUALIZATION_STATE_PATH),
                  kernel.api.resourceCacheScope,
                ),
              ).revision
            : null,
          workers: getViewport3DWorkerRuntimeSnapshot(),
        };
      },
      setPlanarMonitorFrameVisible: (visible: boolean) => {
        planarMonitorFramePreviewStore.setVisible(visible);
      },
      seedPlanarMonitorFramePreview: () => {
        planarMonitorFramePreviewStore.set({
          boundsUvM: [-1e-9, 1e-9, -1e-9, 1e-9],
          monitorId: "audit-planar-monitor",
          normal: [0, 0, 1],
          operator: { kind: "plane_sample" },
          originM: [0, 0, 0],
          selectable: true,
          uAxis: [1, 0, 0],
          vAxis: [0, 1, 0],
          visible: true,
        });
      },
      readViewportAuditResource: (resourceKey: string) => {
        const snapshot = sharedResourceRuntimeStore.getSnapshot(
          resourceRuntimeKeyForClientScope(
            auditScopedResourceKey(resourceKey),
            kernel.api.resourceCacheScope,
          ),
        );
        return {
          data: snapshot.data,
          error: snapshot.error?.message ?? null,
          revision: snapshot.revision,
          status: snapshot.status,
        };
      },
      invalidateResource: (resourceKey: string, revision: ResourceRevision) => {
        kernel.resources.invalidate(auditScopedResourceKey(resourceKey), revision);
      },
      injectViewportAuditListenerLeak: () => {
        // Deliberately retained only when an audit asks for a negative control.
        sharedResourceRuntimeStore.subscribe(
          resourceRuntimeKeyForClientScope(
            VISUALIZATION_STATE_PATH,
            kernel.api.resourceCacheScope,
          ),
          () => {},
        );
      },
      injectViewportAuditWorkerLeak: () => {
        // Deliberately retained only when an audit asks for a negative control.
        acquireViewport3DWorkerRuntime();
      },
    };
    auditWindow.__FULLMAG_CONTROL_ROOM_AUDIT__ = auditApi;
    return () => {
      if (auditWindow.__FULLMAG_CONTROL_ROOM_AUDIT__ === auditApi) {
        delete auditWindow.__FULLMAG_CONTROL_ROOM_AUDIT__;
      }
    };
  }, [kernel]);

  return null;
}

function FullmagTestHooksConnector({ kernel }: { kernel: KernelApi }) {
  useEffect(() => {
    const runtimeKey = (resourceKey: string) =>
      resourceRuntimeKeyForClientScope(
        resourceKey,
        kernel.api.resourceCacheScope,
      );
    const resolveConfirmedIdentity = (): SessionResourceIdentity | null => {
      const collection =
        sharedResourceRuntimeStore.getSnapshot<SessionListResource>(
          runtimeKey(SESSIONS_PATH),
        ).data;
      if (!collection || collection.sessions.length === 0) return null;
      const status =
        sharedResourceRuntimeStore.getSnapshot<LiveStatusResource>(
          runtimeKey(SESSION_STATUS_RESOURCE_KEY),
        ).data;
      return confirmedSessionResourceIdentity(
        sessionResourceIdentityFromStatus(status),
        collection,
        kernel.api.getActiveSessionId(),
      );
    };

    return installFullmagTestHooksIfEnabled(window, {
      isDev: process.env.NODE_ENV === "development",
      getSessionScope: () => {
        const identity = resolveConfirmedIdentity();
        if (!identity) return null;
        return {
          session_id: identity.sessionId,
          session_epoch: identity.sessionEpoch,
          request_scope_epoch: identity.requestScopeEpoch,
        };
      },
      getSceneRevision: () => {
        const identity = resolveConfirmedIdentity();
        if (!identity) return null;
        const sceneData = sharedResourceRuntimeStore.getSnapshot(
          runtimeKey(sessionScopedResourceKey(identity, MODEL_SCENE_PATH)),
        ).data;
        const statusData =
          sharedResourceRuntimeStore.getSnapshot<LiveStatusResource>(
            runtimeKey(SESSION_STATUS_RESOURCE_KEY),
          ).data;
        return extractSceneRevisionFromResources(sceneData, statusData);
      },
      getViewport3DCamera: readTestHookViewport3DCamera,
      setViewport3DCamera: setTestHookViewport3DCamera,
      getWebGLHealth: readTestHookWebGLHealth,
      getCodeMirrorView: readTestHookCodeMirrorView,
    });
  }, [kernel]);

  return null;
}

function PerformanceDiagnosticsConnector({ kernel }: { kernel: KernelApi }) {
  useEffect(
    () => {
      if (!performanceDiagnosticsEnabledFromBrowserConfig()) {
        return;
      }
      const stopMeasures = startPerformanceMeasureDiagnostics({
        diagnostics: kernel.diagnostics,
      });
      const stopBrowserActivity = startBrowserActivityDiagnostics({
        diagnostics: kernel.diagnostics,
      });
      return () => {
        stopMeasures();
        stopBrowserActivity();
      };
    },
    [kernel.diagnostics],
  );

  return null;
}

function Viewport3DResourceLifecycleConnector({
  kernel,
}: {
  kernel: KernelApi;
}) {
  useEffect(
    () =>
      createViewport3DInactiveResourcePauseController({
        layout: kernel.layout,
      }),
    [kernel.layout],
  );

  return null;
}

/**
 * Pauses this page's background work while its instance tab is hidden
 * (ADR 0069), and its live data plane while the browser tab is hidden.
 */
function InstanceTabVisibilityConnector() {
  useEffect(() => listenForInstanceTabVisibility(window), []);
  useEffect(() => createHiddenInstanceTabResourcePauseController(), []);
  useEffect(
    () => createHiddenDocumentResourcePauseController({ visibility: document }),
    [],
  );

  return null;
}

function SessionErrorConnector({ kernel }: { kernel: KernelApi }) {
  const sessionIdentity = useSessionResourceIdentity();
  const sessionScopeKey = sessionRequestScopeKey(sessionIdentity);
  const errorScopeKey = buildSessionErrorScopeKey(
    kernel.api.getBaseUrl(),
    sessionScopeKey,
  );
  const activeErrorScopeKeyRef = useRef<string | null>(null);
  const seenCommandIdsRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    activeErrorScopeKeyRef.current = errorScopeKey;
    sessionErrorStore.setSessionScope(sessionIdentity?.sessionId ?? null, errorScopeKey);
  }, [sessionIdentity?.sessionId, errorScopeKey]);

  useEffect(() => {
    return () => {
      sessionErrorStore.clearSessionScopeIfActive(activeErrorScopeKeyRef.current);
    };
  }, []);

  // react-doctor-disable-next-line react-doctor/effect-needs-cleanup -- appendTimer, abortController, bus subscriptions, and DOM listeners are all torn down in the cleanup return.
  useEffect(() => {
    const sessionId = sessionIdentity?.sessionId;
    if (!sessionId || !sessionScopeKey || !errorScopeKey) return;
    const abortController = new AbortController();
    const requestOptions = {
      priority: "low" as const,
      sessionScopeKey,
      signal: abortController.signal,
    };
    let active = true;
    let running = false;
    let rerun = false;
    let refreshRequested = true;
    let appendTimer: ReturnType<typeof setTimeout> | undefined;
    let consecutiveFailures = 0;
    let nextAllowedSyncAt = 0;
    const BASE_SYNC_BACKOFF_MS = 2_000;
    const MAX_SYNC_BACKOFF_MS = 30_000;

    const synchronize = async (): Promise<void> => {
      if (!active) return;
      if (running) {
        rerun = true;
        return;
      }
      const refresh = refreshRequested;
      refreshRequested = false;
      if (
        !refresh &&
        !sessionErrorStore.hasPendingClear(errorScopeKey) &&
        !sessionErrorStore.getAppendBatch(errorScopeKey)
      ) return;
      running = true;
      try {
        if (navigator.onLine === false) throw new Error("Browser is offline");
        sessionErrorStore.markSyncing(errorScopeKey);
        if (refresh) {
          const history = await kernel.api.diagnostics.sessionErrors(requestOptions);
          if (!active) return;
          sessionErrorStore.applyResource(errorScopeKey, history);
        }

        if (sessionErrorStore.hasPendingClear(errorScopeKey)) {
          try {
            const cleared = await kernel.api.diagnostics.clearSessionErrors(requestOptions);
            if (!active) return;
            sessionErrorStore.acknowledgeClear(errorScopeKey, cleared);
          } catch {
            if (!active) return;
            // A clear may have committed even if its response was lost. Read the
            // authoritative generation before deciding whether to retry it.
            const history = await kernel.api.diagnostics.sessionErrors(requestOptions);
            if (!active) return;
            sessionErrorStore.applyResource(errorScopeKey, history);
            if (sessionErrorStore.hasPendingClear(errorScopeKey)) {
              sessionErrorStore.markSyncFailed(errorScopeKey);
              return;
            }
          }
        }

        let recoveredClearGenerationConflict = false;
        while (active && !sessionErrorStore.hasPendingClear(errorScopeKey)) {
          const batch = sessionErrorStore.getAppendBatch(errorScopeKey);
          if (!batch) break;
          try {
            const resource = await kernel.api.diagnostics.appendSessionErrors(batch, requestOptions);
            if (!active) return;
            const acknowledged = sessionErrorStore.acknowledgeAppend(
              errorScopeKey,
              batch.events.map((event) => event.eventId),
              resource,
            );
            if (!acknowledged) {
              sessionErrorStore.markSyncFailed(errorScopeKey);
              return;
            }
          } catch (error) {
            if (active && error instanceof ControlRoomApiError &&
              error.code === "session_error_history_cleared" && !recoveredClearGenerationConflict) {
              recoveredClearGenerationConflict = true;
              sessionErrorStore.markGenerationUnknown(errorScopeKey);
              const history = await kernel.api.diagnostics.sessionErrors(requestOptions);
              if (!active) return;
              sessionErrorStore.applyResource(errorScopeKey, history);
              const nextBatch = sessionErrorStore.getAppendBatch(errorScopeKey);
              const stillSameBatch = nextBatch?.clearGeneration === batch.clearGeneration &&
                batch.events.some((event) => nextBatch.events.some((next) => next.eventId === event.eventId));
              if (stillSameBatch) {
                sessionErrorStore.markSyncFailed(errorScopeKey);
                return;
              }
              continue;
            }
            throw error;
          }
        }
        consecutiveFailures = 0;
        nextAllowedSyncAt = 0;
        if (active) sessionErrorStore.markSyncReady(errorScopeKey);
      } catch {
        consecutiveFailures += 1;
        const backoffMs = Math.min(
          BASE_SYNC_BACKOFF_MS * Math.pow(2, consecutiveFailures - 1),
          MAX_SYNC_BACKOFF_MS,
        );
        nextAllowedSyncAt = Date.now() + backoffMs;
        if (active) sessionErrorStore.markSyncFailed(errorScopeKey);
      } finally {
        running = false;
        if (active && rerun) {
          rerun = false;
          if (Date.now() >= nextAllowedSyncAt) {
            void synchronize();
          } else {
            scheduleAppend();
          }
        }
      }
    };

    const schedule = (refresh: boolean, resetBackoff = false) => {
      if (resetBackoff) {
        consecutiveFailures = 0;
        nextAllowedSyncAt = 0;
      }
      if (refresh && appendTimer !== undefined) {
        clearTimeout(appendTimer);
        appendTimer = undefined;
      }
      refreshRequested = refreshRequested || refresh;
      void synchronize();
    };
    const scheduleAppend = () => {
      if (appendTimer !== undefined) return;
      const delayMs = Math.max(200, nextAllowedSyncAt - Date.now());
      appendTimer = setTimeout(() => {
        appendTimer = undefined;
        schedule(false);
      }, delayMs);
    };
    const onOnline = () => schedule(true, true);
    const onFocus = () => {
      if (document.visibilityState !== "hidden" && Date.now() >= nextAllowedSyncAt) {
        schedule(true);
      }
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === "visible" && Date.now() >= nextAllowedSyncAt) {
        schedule(true);
      }
    };
    const unsubscribeOutbox = sessionErrorStore.subscribeOutbox(scheduleAppend);
    const unsubscribeConnection = kernel.bus.on("session:status-changed", ({ status }) => {
      if (status === "connected") schedule(true, true);
    });
    window.addEventListener("online", onOnline);
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibilityChange);
    schedule(true);

    return () => {
      active = false;
      abortController.abort();
      clearTimeout(appendTimer);
      unsubscribeOutbox();
      unsubscribeConnection();
      window.removeEventListener("online", onOnline);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [kernel, sessionIdentity?.sessionId, sessionScopeKey, errorScopeKey]);

  useEffect(() => {
    const apiBaseUrl = kernel.api.getBaseUrl();
    const unsubscribeRequests = kernel.diagnostics.subscribeRecords((entry) => {
      const diagnosticPath = canonicalizeApiDiagnosticPath(entry.path);
      if (diagnosticPath === DIAGNOSTICS_SESSION_ERRORS_PATH) return;
      if (!isRequestDiagnosticFailure(entry)) return;
      if ((entry.sessionScopeKey ?? null) !== (kernel.commands.getSessionScopeKey() ?? null)) return;
      const statusLabel =
        entry.status !== null ? `HTTP ${entry.status}` : entry.outcome;
      sessionErrorStore.recordForScope(
        buildSessionErrorScopeKey(apiBaseUrl, entry.sessionScopeKey ?? null),
        {
          category: "api",
          code:
            entry.status !== null
              ? `HTTP_${entry.status}`
              : entry.channel === "websocket"
                ? "WS_ERROR"
                : "NETWORK_ERROR",
          detail: [
            `Channel: ${entry.channel}`,
            `Method: ${entry.method}`,
            `Path: ${entry.path}`,
            entry.status !== null ? `Status: ${entry.status}` : null,
            entry.durationMs !== null ? `Duration: ${Math.round(entry.durationMs)} ms` : null,
            entry.detail ? `Detail: ${entry.detail}` : null,
          ]
            .filter(Boolean)
            .join("\n"),
          message:
            entry.detail ??
            `${entry.method} ${entry.path} failed (${statusLabel}).`,
          path: `${entry.method} ${entry.path}`,
          requestId: entry.requestId,
          severity: "error",
          source: entry.channel === "websocket" ? "websocket" : "http",
          timestampMs: entry.timestampMs,
          title: `${entry.channel === "websocket" ? "WebSocket" : "API"} ${statusLabel}`,
        },
      );
    });

    const unsubscribeResourceFailures = kernel.bus.on(
      "resource:load-failed",
      (payload) => {
        if (canonicalizeApiDiagnosticPath(payload.resourceKey) === DIAGNOSTICS_SESSION_ERRORS_PATH) {
          return;
        }
        const activeScopeKey = kernel.commands.getSessionScopeKey() ?? null;
        const originScopeKey = sessionScopeKeyFromResourceKey(payload.resourceKey) ?? activeScopeKey;
        if (originScopeKey !== activeScopeKey) return;
        sessionErrorStore.recordForScope(
          buildSessionErrorScopeKey(apiBaseUrl, originScopeKey),
          {
            category: "api",
            code:
              payload.status !== null && payload.status !== undefined
                ? `HTTP_${payload.status}`
                : payload.errorName || "RESOURCE_LOAD_FAILED",
            detail: [
              `Resource: ${payload.resourceKey}`,
              payload.situation ? `Situation: ${payload.situation}` : null,
              payload.revision !== null ? `Revision: ${String(payload.revision)}` : null,
              payload.cause ? `Cause: ${payload.cause}` : null,
            ]
              .filter(Boolean)
              .join("\n"),
            message:
              payload.cause ||
              payload.situation ||
              `Failed to load ${payload.resourceKey}.`,
            path: payload.resourceKey,
            requestId: null,
            severity: "error",
            source: payload.source,
            title: `Resource load failed (${payload.resourceKey})`,
          },
        );
      },
    );

    const recordFailedCommands = () => {
      const seen = seenCommandIdsRef.current;
      for (const entry of kernel.commandDiagnostics.listNewestFirst()) {
        const originScopeKey = entry.sessionScopeKey ?? null;
        if (entry.status !== "failed" || originScopeKey !== (kernel.commands.getSessionScopeKey() ?? null)) continue;
        if (seen.has(entry.id)) continue;
        seen.add(entry.id);
        sessionErrorStore.recordForScope(
          buildSessionErrorScopeKey(apiBaseUrl, originScopeKey),
          {
            category: "backend",
            code: "COMMAND_FAILED",
            detail: [
              `Command: ${entry.commandId}`,
              entry.backendCommandId ? `Backend ID: ${entry.backendCommandId}` : null,
              `Source: ${entry.source}${entry.sourceDetail ? ` (${entry.sourceDetail})` : ""}`,
              entry.message ? `Message: ${entry.message}` : null,
            ]
              .filter(Boolean)
              .join("\n"),
            message: entry.message ?? `Command ${entry.commandId} failed.`,
            path: entry.backendCommandId ?? entry.commandId,
            requestId: entry.backendCommandId ?? null,
            severity: "error",
            source: `command:${entry.source}`,
            timestampMs: entry.timestampMs,
            title: `Command failed: ${entry.commandId}`,
          },
        );
      }
    };
    recordFailedCommands();
    const unsubscribeCommands = kernel.commandDiagnostics.subscribe(recordFailedCommands);

    return () => {
      unsubscribeRequests();
      unsubscribeResourceFailures();
      unsubscribeCommands();
    };
  }, [kernel]);

  return null;
}

const KernelActivityControlContext = createContext<((suspended: boolean) => void) | null>(null);

export function useSetLocalActivitySuspended(): ((suspended: boolean) => void) | null {
  return useContext(KernelActivityControlContext);
}

const NOOP_RUNTIME_CONTEXT_SUBSCRIBE = () => () => undefined;
const DEFAULT_RUNTIME_CONTEXT_READER = () => DEFAULT_SERVER_RUNTIME_CONTEXT;

export function KernelProvider({
  children,
  connection,
  sessionRuntimeEnabled = true,
}: KernelProviderProps) {
  const [kernel] = useState(() => createKernel(connection));
  useEffect(() => connectWorkspaceSync(kernel.api, kernel.resources), [kernel]);
  const [localActivitySuspended, setLocalActivitySuspended] = useState(false);
  const runtimeContextController = kernel.runtimeContext;
  const runtimeContextSnapshot = useSyncExternalStore(
    runtimeContextController?.subscribe ?? NOOP_RUNTIME_CONTEXT_SUBSCRIBE,
    runtimeContextController?.getSnapshot ?? DEFAULT_RUNTIME_CONTEXT_READER,
    runtimeContextController?.getServerSnapshot ?? DEFAULT_RUNTIME_CONTEXT_READER,
  );
  const authGateBlocking = Boolean(
    runtimeContextController && needsSameOriginAuthGate(runtimeContextSnapshot),
  );

  useEffect(() => {
    if (!sessionRuntimeEnabled || !runtimeContextController) {
      return;
    }
    const controller = new AbortController();
    void runtimeContextController.refresh(controller.signal);
    return () => {
      controller.abort();
    };
  }, [runtimeContextController, sessionRuntimeEnabled]);

  useEffect(() => {
    let previousSessionId: string | null = kernel.api.getActiveSessionId();
    let lastConfirmedScopeKey: string | null = kernel.api.getSessionScopeKey();
    const isExplicitRemote = Boolean(connection?.baseUrl);
    const sessionsKey = resourceRuntimeKeyForClientScope(
      SESSIONS_PATH,
      kernel.api.resourceCacheScope,
    );
    const statusKey = resourceRuntimeKeyForClientScope(
      SESSION_STATUS_RESOURCE_KEY,
      kernel.api.resourceCacheScope,
    );

    const reconcileSessionAnalysisState = (options: {
      readonly nextScopeKey?: string | null;
      readonly transition: boolean;
      readonly confirmedNoSession?: boolean;
    }) => {
      const effectiveScopeKey =
        options.nextScopeKey !== undefined
          ? options.nextScopeKey
          : kernel.api.getSessionScopeKey();
      const apiBaseUrl = kernel.api.getBaseUrl();
      const activeSessionId = kernel.api.getActiveSessionId();

      if (
        options.transition ||
        effectiveScopeKey !== null ||
        options.confirmedNoSession
      ) {
        kernel.derivedDatasets?.pruneForSessionTransition(
          buildDerivedDatasetOwnerKey({
            api: kernel.api,
            ...(effectiveScopeKey !== undefined
              ? { sessionScopeKey: effectiveScopeKey }
              : {}),
          }),
        );
      }

      const retainedDatasetIds = new Set(
        kernel.derivedDatasets?.listAll().map((dataset) => dataset.id) ?? [],
      );

      analyzeSessionTabs.reconcileLiveSessionScope({
        apiBaseUrl,
        sessionId: activeSessionId,
        sessionScopeKey: effectiveScopeKey,
        confirmedNoSession: options.confirmedNoSession,
        isRemote: isExplicitRemote,
      });

      // An Analyze tab owns its drafts and selection even when the background
      // simulation changes. Its live references were reconciled above.
      if (kernel.analyzeWorkspace?.get().documentOwnerKey?.startsWith("analyze-tab:")) return;
      const activeSource = kernel.analysisContext?.get().activeSource ?? null;
      if (isExplicitNonLiveSourceForBackend(activeSource, apiBaseUrl)) {
        // Preserve explicit project saved-run (`project-readonly`) and disk sources
        // across live-session switches while bumping resetGeneration and clearing
        // stale live-session compare pins or pruned datasets.
        if (options.transition) {
          kernel.analysisContext?.clearLiveSessionArtifacts({
            retainedDatasetIds,
          });
        }
        return;
      }

      const staleActiveStudy = isStaleActiveStudySource(activeSource, {
        apiBaseUrl,
        sessionId: activeSessionId,
        sessionScopeKey: effectiveScopeKey,
        confirmedNoSession: options.confirmedNoSession,
      });
      const staleSessionSavedRun = isStaleSessionBoundSavedRunSource(activeSource, {
        apiBaseUrl,
        sessionId: activeSessionId,
        confirmedNoSession: options.confirmedNoSession,
      });
      if (options.transition || staleActiveStudy || staleSessionSavedRun) {
        kernel.analysisContext?.reset();
        const nextOwnerKey =
          buildDerivedDatasetOwnerKey({
            api: kernel.api,
            ...(effectiveScopeKey !== undefined
              ? { sessionScopeKey: effectiveScopeKey }
              : {}),
          }) ?? null;
        kernel.analyzeWorkspace?.switchDocumentOwner(nextOwnerKey);
      }
    };

    const reconcileCollectionAgainstStatus = () => {
      const collection =
        sharedResourceRuntimeStore.getSnapshot<SessionListResource>(sessionsKey).data;
      if (!collection) return;
      const status =
        sharedResourceRuntimeStore.getSnapshot<LiveStatusResource>(statusKey).data;
      const statusIdentity = sessionResourceIdentityFromStatus(status);
      const activeId = kernel.api.getActiveSessionId();
      const recoveryRevision = sessionIdentityRecoveryRevision(
        statusIdentity,
        collection,
        activeId,
      );
      if (recoveryRevision) {
        kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, recoveryRevision);
      }
      const liveSessions = collection.sessions.filter(
        (session) => session.status !== "preview",
      );
      if (liveSessions.length === 0) {
        const hadScope = lastConfirmedScopeKey !== null;
        lastConfirmedScopeKey = null;
        reconcileSessionAnalysisState({
          nextScopeKey: null,
          transition: hadScope,
          confirmedNoSession: true,
        });
        return;
      }
      const listTargetScope = sessionCollectionTargetScope(collection, activeId);
      if (listTargetScope !== null) {
        const scopeChanged =
          lastConfirmedScopeKey !== null && listTargetScope !== lastConfirmedScopeKey;
        const firstConfirmed = lastConfirmedScopeKey === null;
        lastConfirmedScopeKey = listTargetScope;
        if (scopeChanged || firstConfirmed) {
          reconcileSessionAnalysisState({
            nextScopeKey: listTargetScope,
            transition: scopeChanged,
          });
        }
      }
    };

    const unsubSessionId = kernel.api.subscribeActiveSessionId((nextSessionId) => {
      const activeSource = kernel.analysisContext?.get().activeSource ?? null;
      const sessionChanged =
        previousSessionId !== null && previousSessionId !== nextSessionId;
      const staleForNextSession =
        nextSessionId !== null &&
        ((activeSource?.kind === "active-study" && activeSource.sessionId !== nextSessionId) ||
          isStaleSessionBoundSavedRunSource(activeSource, {
            apiBaseUrl: kernel.api.getBaseUrl(),
            sessionId: nextSessionId,
          }));
      if (previousSessionId !== nextSessionId) {
        lastConfirmedScopeKey = kernel.api.getSessionScopeKey();
      }
      previousSessionId = nextSessionId;
      if (sessionChanged || staleForNextSession) {
        reconcileSessionAnalysisState({
          nextScopeKey: kernel.api.getSessionScopeKey(),
          transition: sessionChanged,
        });
      }
    });
    const unsubSessionScope = kernel.api.subscribeSessionScope((nextScopeKey) => {
      if (nextScopeKey === null) {
        reconcileCollectionAgainstStatus();
        return;
      }
      const scopeChanged =
        lastConfirmedScopeKey !== null && lastConfirmedScopeKey !== nextScopeKey;
      const firstConfirmed = lastConfirmedScopeKey === null;
      lastConfirmedScopeKey = nextScopeKey;
      if (scopeChanged || firstConfirmed) {
        reconcileSessionAnalysisState({
          nextScopeKey,
          transition: scopeChanged,
        });
      }
    });
    const unsubSessionsList = sharedResourceRuntimeStore.subscribe(
      sessionsKey,
      reconcileCollectionAgainstStatus,
    );

    // Reconcile immediately on mount if a confirmed scope or sessions list is already cached
    // (e.g. purging stale `active-study` tabs restored from `sessionStorage`).
    if (lastConfirmedScopeKey !== null) {
      reconcileSessionAnalysisState({
        nextScopeKey: lastConfirmedScopeKey,
        transition: false,
      });
    } else {
      reconcileCollectionAgainstStatus();
    }

    return () => {
      unsubSessionId();
      unsubSessionScope();
      unsubSessionsList();
    };
  }, [connection?.baseUrl, kernel]);

  useEffect(() => {
    if (connection?.sessionId !== undefined) {
      kernel.api.setActiveSessionId(connection.sessionId);
    }
  }, [connection?.sessionId, kernel]);

  const connectorsSuspended =
    localActivitySuspended || !sessionRuntimeEnabled || authGateBlocking;

  useEffect(() => {
    if (connectorsSuspended) {
      kernel.commands.attachWorkspaceAbortSignal(undefined);
      return;
    }
    const controller = new AbortController();
    kernel.commands.attachWorkspaceAbortSignal(controller.signal);
    return () => {
      controller.abort();
      if (kernel.commands.getWorkspaceAbortSignal() === controller.signal) {
        kernel.commands.attachWorkspaceAbortSignal(undefined);
      }
    };
  }, [connectorsSuspended, kernel]);

  return (
    <KernelActivityControlContext.Provider value={setLocalActivitySuspended}>
      <KernelContext.Provider value={kernel}>
        <SessionRuntimeConnectors kernel={kernel} suspended={connectorsSuspended} />
        {connectorsSuspended ? null : <BrowserAuditConnector kernel={kernel} />}
        <FullmagTestHooksConnector kernel={kernel} />
        {!localActivitySuspended && sessionRuntimeEnabled ? (
          <DiagnosticRecorderConnector kernel={kernel} />
        ) : null}
        <PerformanceDiagnosticsConnector kernel={kernel} />
        <Viewport3DResourceLifecycleConnector kernel={kernel} />
        <InstanceTabVisibilityConnector />
        <PendingFormUnloadGuardConnector kernel={kernel} />
        {authGateBlocking && runtimeContextController ? (
          <RemoteAuthGate
            context={runtimeContextSnapshot}
            controller={runtimeContextController}
          />
        ) : (
          <>
            {children}
            <ServerFileBrowserHost kernel={kernel} />
          </>
        )}
      </KernelContext.Provider>
    </KernelActivityControlContext.Provider>
  );
}

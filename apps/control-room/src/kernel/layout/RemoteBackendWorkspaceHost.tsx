"use client";

import { useEffect, useMemo, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  FileArchive,
  FolderOpen,
  Globe,
  Layers,
  Loader2,
  Plus,
  RefreshCw,
  Server,
  Unplug,
  X,
} from "lucide-react";

import { SESSIONS_PATH } from "@/kernel/api/apiPaths";
import type { OutputStorageSettings, PlatformCapabilitiesResource } from "@/kernel/api/apiTypes";
import { KernelProvider, type KernelConnectionConfig } from "@/kernel/KernelProvider";
import { useKernel } from "@/kernel/KernelContext";
import {
  remoteBackends,
  resolveRemoteBackendViewMode,
  type RemoteBackendConnection,
} from "@/kernel/remote/remoteBackends";
import { useRuntimeContext } from "@/kernel/runtime/useRuntimeContext";
import { usePlatformCapabilitiesResource } from "@/kernel/resources/runtimeExplorerResources";
import { useSessionCollection } from "@/kernel/resources/useSessionCollection";
import { useSessionBootstrapStatus } from "@/kernel/resources/useSessionStatus";
import { useWorkspaceItems } from "@/modules/start/model/useWorkspaceItems";
import { newSimulationStorage, simulationTimestamp, suggestedProjectFolder } from "./newProblemStorage";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { ActiveWorkspaceShell } from "./WorkspaceShellClient";

export interface RemoteBackendWorkspaceHostProps {
  readonly connection: RemoteBackendConnection;
}

export interface RemoteLobbyExecutionOptions {
  readonly availableDevices: { readonly cpu: boolean; readonly gpu: boolean };
  readonly availablePrecisions: { readonly double: boolean; readonly single: boolean };
  readonly defaultDevice: "cpu" | "gpu";
  readonly effectiveDevice: "cpu" | "gpu";
  readonly effectivePrecision: "double" | "single";
  readonly gpuUnavailableReason: string | null;
  readonly precisionUnavailableReason: string | null;
  readonly canCreate: boolean;
}

function engineMatchesDevice(
  engineDevice: string,
  device: "cpu" | "gpu",
): boolean {
  const normalized = engineDevice.toLowerCase();
  return device === "gpu"
    ? normalized === "gpu" || normalized.startsWith("cuda")
    : normalized === "cpu";
}

export function resolveRemoteLobbyExecutionOptions({
  backend,
  requestedDevice,
  requestedPrecision,
  capabilities,
  capabilitiesStatus,
}: {
  readonly backend: "fdm" | "fem";
  readonly requestedDevice: "cpu" | "gpu" | null;
  readonly requestedPrecision: "double" | "single";
  readonly capabilities: PlatformCapabilitiesResource | null | undefined;
  readonly capabilitiesStatus?: "idle" | "loading" | "ready" | "stale" | "error";
}): RemoteLobbyExecutionOptions {
  const engines = capabilities?.engines;
  const hasEngineMatrix = Array.isArray(engines) && engines.length > 0;

  if (!hasEngineMatrix) {
    const gpuUnavailableReason =
      capabilitiesStatus === "loading"
        ? "Checking remote GPU solver availability…"
        : `GPU solver availability is not confirmed for ${backend.toUpperCase()} on this remote backend.`;
    const precisionUnavailableReason =
      backend === "fem"
        ? "FEM solvers require Double (f64)."
        : "CPU solver supports Double (f64) only.";
    return {
      availableDevices: { cpu: true, gpu: false },
      availablePrecisions: { double: true, single: false },
      defaultDevice: "cpu",
      effectiveDevice: "cpu",
      effectivePrecision: "double",
      gpuUnavailableReason,
      precisionUnavailableReason,
      canCreate: true,
    };
  }

  const matchesBackend = (engine: PlatformCapabilitiesResource["engines"][number]) =>
    engine.backend.toLowerCase() === backend;
  const isAvailable = (engine: PlatformCapabilitiesResource["engines"][number]) =>
    engine.status.toLowerCase() === "available";

  const gpuAvailable = engines.some(
    (engine) =>
      matchesBackend(engine) &&
      engineMatchesDevice(engine.device, "gpu") &&
      isAvailable(engine),
  );
  const cpuAvailable = engines.some(
    (engine) =>
      matchesBackend(engine) &&
      engineMatchesDevice(engine.device, "cpu") &&
      isAvailable(engine),
  );
  const defaultDevice: "cpu" | "gpu" = gpuAvailable ? "gpu" : "cpu";

  let effectiveDevice: "cpu" | "gpu";
  if (requestedDevice === null) {
    effectiveDevice = defaultDevice;
  } else if (requestedDevice === "gpu") {
    effectiveDevice = gpuAvailable ? "gpu" : "cpu";
  } else {
    effectiveDevice = cpuAvailable ? "cpu" : defaultDevice;
  }

  const doubleAvailable = engines.some(
    (engine) =>
      matchesBackend(engine) &&
      engineMatchesDevice(engine.device, effectiveDevice) &&
      engine.precision.toLowerCase() === "double" &&
      isAvailable(engine),
  );
  const singleAvailable = engines.some(
    (engine) =>
      matchesBackend(engine) &&
      engineMatchesDevice(engine.device, effectiveDevice) &&
      engine.precision.toLowerCase() === "single" &&
      isAvailable(engine),
  );

  const effectivePrecision: "double" | "single" =
    requestedPrecision === "single" && singleAvailable
      ? "single"
      : doubleAvailable
        ? "double"
        : singleAvailable
          ? "single"
          : "double";

  const unavailableGpuEntry = engines.find(
    (engine) =>
      matchesBackend(engine) &&
      engineMatchesDevice(engine.device, "gpu") &&
      !isAvailable(engine),
  );
  const gpuUnavailableReason = gpuAvailable
    ? null
    : unavailableGpuEntry?.status_reason?.trim() ||
      `${backend.toUpperCase()} GPU solver is unavailable on this remote backend.`;

  const unavailableSingleEntry = engines.find(
    (engine) =>
      matchesBackend(engine) &&
      engineMatchesDevice(engine.device, effectiveDevice) &&
      engine.precision.toLowerCase() === "single" &&
      !isAvailable(engine),
  );
  const precisionUnavailableReason = singleAvailable
    ? null
    : unavailableSingleEntry?.status_reason?.trim() ||
      (backend === "fem"
        ? "FEM solvers require Double (f64)."
        : effectiveDevice === "cpu"
          ? "CPU solver supports Double (f64) only."
          : `Single (f32) is unavailable for ${backend.toUpperCase()} on ${effectiveDevice.toUpperCase()}.`);

  const deviceSelectedAvailable =
    effectiveDevice === "gpu" ? gpuAvailable : cpuAvailable;
  const precisionSelectedAvailable =
    effectivePrecision === "double" ? doubleAvailable : singleAvailable;

  return {
    availableDevices: { cpu: cpuAvailable, gpu: gpuAvailable },
    availablePrecisions: { double: doubleAvailable, single: singleAvailable },
    defaultDevice,
    effectiveDevice,
    effectivePrecision,
    gpuUnavailableReason,
    precisionUnavailableReason,
    canCreate: deviceSelectedAvailable && precisionSelectedAvailable,
  };
}

/**
 * Iframe-free remote backend host. Mounts a dedicated KernelProvider bound to
 * the remote backend's baseUrl, auth token, and OAuth credentials mode.
 * Only mounted while its remote tab is active so inactive tabs keep 0 WebGL
 * contexts and 0 WebSocket connections.
 */
export function RemoteBackendWorkspaceHost({
  connection,
}: RemoteBackendWorkspaceHostProps) {
  const kernelConnection = useMemo<KernelConnectionConfig>(
    () => ({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      authToken: connection.authToken ?? null,
      baseUrl: connection.baseUrl,
      credentialsMode: connection.useCredentials ? "include" : undefined,
      expectedApiInstance: null,
      sessionId: connection.activeSessionId ?? null,
    }),
    [
      connection.activeSessionId,
      connection.authToken,
      connection.baseUrl,
      connection.useCredentials,
    ],
  );

  const authSummary = [
    connection.authToken ? "Bearer" : null,
    connection.useCredentials ? "OAuth cookies" : null,
  ]
    .filter(Boolean)
    .join(" + ") || "No auth";

  const viewMode = resolveRemoteBackendViewMode(connection);

  return (
    <div
      className="flex h-full min-h-0 flex-col bg-fm-app"
      data-remote-view-mode={viewMode}
      data-remote-workspace-host={connection.id}
    >
      <header
        aria-label="Remote backend connection"
        className="flex flex-wrap items-center justify-between gap-2 border-b border-teal-500/40 bg-teal-950/60 px-3 py-1.5 text-fm-xs text-teal-100"
        data-remote-banner="true"
      >
        <div className="flex flex-wrap items-center gap-2 min-w-0">
          <span className="inline-flex items-center gap-1 rounded bg-teal-500/20 px-1.5 py-0.5 font-semibold tracking-wide text-teal-300">
            <Globe aria-hidden="true" size={12} />
            REMOTE API
          </span>
          <strong className="truncate font-semibold text-teal-50">
            {connection.label}
          </strong>
          <span className="truncate font-mono text-[11px] text-teal-200/80" title={connection.baseUrl}>
            {connection.baseUrl}
          </span>
          <span className="rounded border border-teal-500/30 px-1.5 py-0.5 text-[10px] text-teal-200">
            {authSummary}
          </span>
        </div>
        <div className="flex items-center gap-1.5">
          {viewMode !== "lobby" ? (
            <Button
              onClick={() => remoteBackends.returnToLobby(connection.id)}
              size="sm"
              type="button"
              variant="ghost"
            >
              <ArrowLeft aria-hidden="true" size={13} />
              {viewMode === "live-session" ? "Remote sessions" : "Back to lobby"}
            </Button>
          ) : null}
          <Button
            onClick={() => remoteBackends.remove(connection.id)}
            size="sm"
            type="button"
            variant="ghost"
          >
            <Unplug aria-hidden="true" size={13} />
            Disconnect
          </Button>
        </div>
      </header>
      <div className="relative flex min-h-0 flex-1 flex-col">
        <KernelProvider
          connection={kernelConnection}
          key={connection.id}
          sessionRuntimeEnabled={viewMode === "live-session"}
        >
          <RemoteActiveSessionSync connectionId={connection.id} />
          <RemoteBackendBody connection={connection} />
        </KernelProvider>
      </div>
    </div>
  );
}

function RemoteActiveSessionSync({
  connectionId,
}: {
  readonly connectionId: string;
}) {
  const kernel = useKernel();
  useEffect(() => {
    if (typeof kernel.api.subscribeActiveSessionId !== "function") return;
    return kernel.api.subscribeActiveSessionId((nextSessionId) => {
      remoteBackends.setActiveSessionId(connectionId, nextSessionId);
    });
  }, [connectionId, kernel.api]);
  return null;
}

function RemoteBackendBody({
  connection,
}: {
  readonly connection: RemoteBackendConnection;
}) {
  const kernel = useKernel();
  const viewMode = resolveRemoteBackendViewMode(connection);
  const sessions = useSessionCollection();
  const sessionStatus = useSessionBootstrapStatus({
    collection: sessions.resource.data,
    enabled: viewMode === "live-session" && sessions.state === "ready",
  });

  useEffect(() => {
    const controller = kernel.runtimeContext;
    if (!controller || controller.getSnapshot().status !== "idle") {
      return;
    }
    const abortController = new AbortController();
    void controller.refresh(abortController.signal);
    return () => abortController.abort();
  }, [kernel.runtimeContext]);

  if (viewMode === "lobby") {
    return <RemoteBackendLobby connection={connection} />;
  }

  if (viewMode === "project-workspace") {
    return <RemoteProjectWorkspaceView connection={connection} />;
  }

  if (sessions.state === "loading" || (sessions.state === "ready" && !sessionStatus.identity && sessionStatus.status !== "error")) {
    return (
      <div className="grid h-full min-h-0 place-content-center gap-2 p-8 text-center text-fm-primary" role="status">
        <div className="flex items-center justify-center gap-2 text-teal-300">
          <Loader2 aria-hidden="true" className="animate-spin" size={18} />
          <span className="font-semibold">Connecting to remote simulation…</span>
        </div>
        <p className="m-0 text-fm-xs text-fm-muted">
          Session <code>{connection.activeSessionId}</code> on {connection.label}
        </p>
      </div>
    );
  }

  if (sessions.state === "error" || sessionStatus.status === "error" || !sessionStatus.identity) {
    return (
      <div className="grid h-full min-h-0 place-content-center gap-3 p-8 text-center text-fm-primary" role="alert">
        <h2 className="m-0 text-fm-md font-semibold">Remote session unavailable</h2>
        <p className="m-0 text-fm-xs text-fm-muted">
          Session <code>{connection.activeSessionId}</code> could not be confirmed on {connection.baseUrl}.
        </p>
        <div className="flex justify-center gap-2">
          <Button
            onClick={() => {
              sessions.resource.refetch();
              sessionStatus.refetch();
            }}
            size="sm"
            type="button"
            variant="secondary"
          >
            <RefreshCw aria-hidden="true" size={13} />
            Retry
          </Button>
          <Button
            onClick={() => {
              kernel.api.setActiveSessionId(null);
              remoteBackends.setActiveSessionId(connection.id, null);
            }}
            size="sm"
            type="button"
            variant="primary"
          >
            Back to remote sessions
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="fm-workspace-shell flex min-h-0 flex-1 flex-col">
      <ActiveWorkspaceShell key={connection.activeSessionId} />
    </div>
  );
}

function RemoteProjectWorkspaceView({
  connection,
}: {
  readonly connection: RemoteBackendConnection;
}) {
  const kernel = useKernel();
  const targetPath = connection.activeProjectPath ?? null;
  const targetWorkspaceItemId = connection.activeProjectWorkspaceItemId ?? null;
  const targetKey = `${targetPath ?? ""}::${targetWorkspaceItemId ?? ""}`;
  const controller = kernel.projectDocument;
  const hasTarget = Boolean(controller && (targetPath || targetWorkspaceItemId));
  const existing = controller?.getSnapshot();
  const alreadyLoaded = Boolean(
    existing &&
      existing.state === "ready" &&
      existing.storageLocation?.kind === "server" &&
      existing.storageLocation.path === targetPath,
  );
  const [asyncResult, setAsyncResult] = useState<{
    readonly key: string;
    readonly status: "ready" | "error";
    readonly error: string | null;
  } | null>(null);

  useEffect(() => {
    if (!controller || !hasTarget || alreadyLoaded) {
      return;
    }

    let cancelled = false;
    void controller
      .openFromServerPath({
        path: targetPath,
        workspaceItemId: targetWorkspaceItemId,
      })
      .then(() => {
        if (!cancelled) {
          setAsyncResult({ key: targetKey, status: "ready", error: null });
        }
      })
      .catch((cause: unknown) => {
        if (!cancelled) {
          setAsyncResult({
            key: targetKey,
            status: "error",
            error:
              cause instanceof Error
                ? cause.message
                : "Could not open remote project.",
          });
        }
      });

    return () => {
      cancelled = true;
    };
  }, [alreadyLoaded, controller, hasTarget, targetKey, targetPath, targetWorkspaceItemId]);

  const loadState: {
    readonly status: "loading" | "ready" | "error";
    readonly error: string | null;
  } = !hasTarget
    ? { status: "error", error: "No remote project path was selected." }
    : alreadyLoaded
      ? { status: "ready", error: null }
      : asyncResult && asyncResult.key === targetKey
        ? { status: asyncResult.status, error: asyncResult.error }
        : { status: "loading", error: null };

  if (loadState.status === "loading") {
    return (
      <div
        className="grid h-full min-h-0 place-content-center gap-2 p-8 text-center text-fm-primary"
        data-remote-project-workspace-loading="true"
        role="status"
      >
        <div className="flex items-center justify-center gap-2 text-teal-300">
          <Loader2 aria-hidden="true" className="animate-spin" size={18} />
          <span className="font-semibold">Opening remote project…</span>
        </div>
        {targetPath ? (
          <p className="m-0 font-mono text-fm-xs text-fm-muted">{targetPath}</p>
        ) : null}
      </div>
    );
  }

  if (loadState.status === "error") {
    return (
      <div
        className="grid h-full min-h-0 place-content-center gap-3 p-8 text-center text-fm-primary"
        role="alert"
      >
        <h2 className="m-0 text-fm-md font-semibold">
          Could not open remote project
        </h2>
        <p className="m-0 text-fm-xs text-fm-muted">
          {loadState.error ?? "The selected .fms project could not be read."}
        </p>
        <div className="flex justify-center gap-2">
          <Button
            onClick={() => remoteBackends.returnToLobby(connection.id)}
            size="sm"
            type="button"
            variant="primary"
          >
            Back to lobby
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div
      className="fm-workspace-shell flex min-h-0 flex-1 flex-col"
      data-remote-project-workspace="ready"
    >
      <ActiveWorkspaceShell
        key={targetPath ?? targetWorkspaceItemId ?? "project-workspace"}
        mode="project-readonly"
      />
    </div>
  );
}

function RemoteBackendLobby({
  connection,
}: {
  readonly connection: RemoteBackendConnection;
}) {
  const kernel = useKernel();
  const runtimeContext = useRuntimeContext();
  const sessions = useSessionCollection();
  const workspaceItems = useWorkspaceItems();
  const platformCapabilities = usePlatformCapabilitiesResource();
  const [name, setName] = useState("Remote Simulation");
  const [backend, setBackend] = useState<"fdm" | "fem">("fdm");
  const [requestedDevice, setRequestedDevice] = useState<"cpu" | "gpu" | null>(null);
  const [precision, setPrecision] = useState<"double" | "single">("double");
  const [outputDir, setOutputDir] = useState("");
  const [creating, setCreating] = useState(false);
  const [closingId, setClosingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const canBrowseServer = Boolean(
    kernel.hasServerFileBrowserHost?.() && kernel.requestServerFileBrowser,
  );
  const recentProjectsAndResults = useMemo(() => {
    if (workspaceItems.state.kind !== "ready") return [];
    return workspaceItems.state.list.items
      .filter((item) => item.kind === "project" || item.kind === "result")
      .slice(0, 8);
  }, [workspaceItems.state]);

  const execution = useMemo(
    () =>
      resolveRemoteLobbyExecutionOptions({
        backend,
        capabilities: platformCapabilities.data,
        capabilitiesStatus: platformCapabilities.status,
        requestedDevice,
        requestedPrecision: precision,
      }),
    [backend, platformCapabilities.data, platformCapabilities.status, precision, requestedDevice],
  );

  const liveSessions =
    sessions.resource.data?.sessions.filter((entry) => entry.status !== "preview") ?? [];

  const handleOpenSession = (sessionId: string) => {
    kernel.api.setActiveSessionId(sessionId);
    remoteBackends.setActiveSessionId(connection.id, sessionId);
  };

  const handleCloseSession = async (entry: (typeof liveSessions)[number]) => {
    const sessionId = entry.session_id;
    const sessionScopeKey = entry.session_scope?.trim() || undefined;
    setClosingId(sessionId);
    setError(null);
    try {
      await kernel.api.sessions.delete(
        sessionId,
        sessionScopeKey ? { sessionScopeKey } : undefined,
      );
      kernel.resources.invalidate(SESSIONS_PATH, `remote-closed:${sessionId}:${Date.now()}`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "Failed to close remote session.");
    } finally {
      setClosingId(null);
    }
  };

  const handleOpenProjectBrowser = async () => {
    if (!kernel.requestServerFileBrowser) return;
    setError(null);
    try {
      const selection = await kernel.requestServerFileBrowser({
        allowCreateFolder: false,
        allowUpload: true,
        confirmLabel: "Open Project",
        extensions: [".fms"],
        mode: "open-file",
        title: `Open Project on ${connection.label}`,
      });
      if (!selection) return;
      remoteBackends.openProjectWorkspace(connection.id, {
        path: selection.path,
        workspaceItemId: selection.workspaceItemId ?? null,
      });
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : "Failed to open project browser.",
      );
    }
  };

  const handleBrowseServerFiles = async () => {
    if (!kernel.requestServerFileBrowser) return;
    setError(null);
    try {
      await kernel.requestServerFileBrowser({
        allowCreateFolder: true,
        allowUpload: true,
        confirmLabel: "Close",
        mode: "open-file",
        title: `Server Files — ${connection.label}`,
      });
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : "Failed to browse server files.",
      );
    }
  };

  const handlePickOutputDirectory = async () => {
    if (!kernel.requestServerFileBrowser) return;
    setError(null);
    try {
      const selection = await kernel.requestServerFileBrowser({
        allowCreateFolder: true,
        allowUpload: false,
        confirmLabel: "Select Folder",
        initialPath: outputDir.trim() || runtimeContext.dataRoot || null,
        mode: "select-dir",
        title: "Choose Output Directory on Server",
      });
      if (selection) {
        setOutputDir(selection.path);
      }
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : "Failed to choose output directory.",
      );
    }
  };

  const handleCreateSession = async () => {
    if (!name.trim() || creating || !execution.canCreate) return;
    setCreating(true);
    setError(null);
    try {
      let outputStorage: OutputStorageSettings | undefined;
      const trimmedOutputDir = outputDir.trim();
      if (trimmedOutputDir) {
        outputStorage = newSimulationStorage(
          {
            cleanup: "on_success",
            data_format: "zarr",
            existing_output: "timestamp",
            output_parent: trimmedOutputDir,
          },
          suggestedProjectFolder(name.trim(), simulationTimestamp(new Date())),
        );
      }
      const created = await kernel.api.sessions.create({
        backend,
        device: execution.effectiveDevice,
        name: name.trim(),
        precision: execution.effectivePrecision,
        create_new_slot: true,
        replace_current: false,
        ...(outputStorage ? { output_storage: outputStorage } : {}),
      });
      kernel.api.setActiveSessionId(created.session_id);
      kernel.resources.invalidate(SESSIONS_PATH, `remote-created:${created.session_id}`);
      remoteBackends.setActiveSessionId(connection.id, created.session_id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "Failed to create remote simulation.");
    } finally {
      setCreating(false);
    }
  };

  return (
    <div className="mx-auto flex w-full max-w-4xl flex-1 flex-col gap-6 overflow-y-auto p-6">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h1 className="m-0 text-fm-lg font-semibold text-fm-primary">
            {connection.label}
          </h1>
          <p className="m-0 text-fm-xs text-fm-muted">
            Open a remote project, browse server files, or attach to / create an FDM/FEM simulation.
          </p>
          {runtimeContext.status === "ready" ? (
            <div
              className="mt-1.5 flex flex-wrap items-center gap-2 text-[11px] text-fm-secondary"
              data-remote-server-context="ready"
            >
              <span className="inline-flex items-center gap-1 rounded border border-teal-500/30 bg-teal-500/10 px-1.5 py-0.5 font-medium text-teal-200">
                <Server aria-hidden="true" size={11} />
                {runtimeContext.serverMode}
              </span>
              {runtimeContext.dataRoot ? (
                <span className="font-mono text-fm-muted" title={runtimeContext.dataRoot}>
                  root: {runtimeContext.dataRoot}
                </span>
              ) : null}
            </div>
          ) : null}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {canBrowseServer ? (
            <>
              <Button
                data-remote-action="open-project"
                onClick={() => void handleOpenProjectBrowser()}
                size="sm"
                type="button"
                variant="primary"
              >
                <FileArchive aria-hidden="true" size={13} />
                Open Project (.fms)…
              </Button>
              <Button
                data-remote-action="browse-server-files"
                onClick={() => void handleBrowseServerFiles()}
                size="sm"
                type="button"
                variant="secondary"
              >
                <FolderOpen aria-hidden="true" size={13} />
                Browse Server Files…
              </Button>
            </>
          ) : null}
          <Button
            onClick={() => {
              sessions.resource.refetch();
              workspaceItems.refresh();
            }}
            size="sm"
            type="button"
            variant="secondary"
          >
            <RefreshCw aria-hidden="true" size={13} />
            Refresh
          </Button>
        </div>
      </div>

      {error ? (
        <div className="rounded-md border border-red-500/40 bg-red-500/10 px-3 py-2 text-fm-xs text-red-200" role="alert">
          {error}
        </div>
      ) : null}

      <section className="flex flex-col gap-3 rounded-lg border border-fm-border bg-fm-surface p-4">
        <div className="flex items-center justify-between">
          <h2 className="m-0 text-fm-sm font-semibold text-fm-primary">
            Active remote simulations ({liveSessions.length})
          </h2>
          {sessions.resource.status === "loading" ? (
            <span className="text-fm-xs text-fm-muted">Loading…</span>
          ) : null}
        </div>

        {sessions.resource.status === "error" && !sessions.resource.data ? (
          <p className="m-0 text-fm-xs text-red-300" role="alert">
            Could not load sessions from {connection.baseUrl}. Check network connectivity, CORS, or auth token.
          </p>
        ) : liveSessions.length === 0 ? (
          <p className="m-0 text-fm-xs text-fm-muted">
            No active simulations on this remote backend yet. Create one below.
          </p>
        ) : (
          <div className="flex flex-col gap-2">
            {liveSessions.map((entry) => (
              <div
                className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-fm-border bg-fm-app px-3 py-2"
                data-remote-session-id={entry.session_id}
                key={entry.session_id}
              >
                <div className="min-w-0">
                  <div className="truncate text-fm-sm font-medium text-fm-primary">
                    {entry.name || "Untitled simulation"}
                  </div>
                  <div className="font-mono text-[11px] text-fm-muted">
                    {entry.session_id} · {entry.status}
                  </div>
                </div>
                <div className="flex items-center gap-1.5">
                  <Button
                    onClick={() => handleOpenSession(entry.session_id)}
                    size="sm"
                    type="button"
                    variant="primary"
                  >
                    <ArrowRight aria-hidden="true" size={13} />
                    Open
                  </Button>
                  <Button
                    disabled={closingId === entry.session_id}
                    onClick={() => void handleCloseSession(entry)}
                    size="sm"
                    type="button"
                    variant="ghost"
                  >
                    <X aria-hidden="true" size={13} />
                    Close
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      {recentProjectsAndResults.length > 0 ? (
        <section
          className="flex flex-col gap-3 rounded-lg border border-fm-border bg-fm-surface p-4"
          data-remote-recent-workspace="true"
        >
          <h2 className="m-0 text-fm-sm font-semibold text-fm-primary">
            Recent Projects &amp; Results ({recentProjectsAndResults.length})
          </h2>
          <div className="flex flex-col gap-2">
            {recentProjectsAndResults.map((item) => (
              <div
                className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-fm-border bg-fm-app px-3 py-2"
                data-remote-workspace-item={item.id}
                key={item.id}
              >
                <div className="min-w-0">
                  <div className="truncate text-fm-sm font-medium text-fm-primary">
                    {item.name}
                  </div>
                  <div className="truncate font-mono text-[11px] text-fm-muted" title={item.path}>
                    {item.kind} · {item.path}
                  </div>
                </div>
                {item.kind === "project" ? (
                  <Button
                    data-remote-open-project={item.id}
                    onClick={() =>
                      remoteBackends.openProjectWorkspace(connection.id, {
                        path: item.path,
                        workspaceItemId: item.id,
                      })
                    }
                    size="sm"
                    type="button"
                    variant="secondary"
                  >
                    <FileArchive aria-hidden="true" size={13} />
                    Open Project
                  </Button>
                ) : null}
              </div>
            ))}
          </div>
        </section>
      ) : null}

      <section className="flex flex-col gap-3 rounded-lg border border-teal-500/30 bg-fm-surface p-4">
        <div className="flex items-center gap-2">
          <Layers aria-hidden="true" className="text-teal-400" size={16} />
          <h2 className="m-0 text-fm-sm font-semibold text-fm-primary">
            Create new simulation on {connection.label}
          </h2>
        </div>

        <form
          className="grid gap-3 sm:grid-cols-2"
          onSubmit={(event) => {
            event.preventDefault();
            void handleCreateSession();
          }}
        >
          <label className="flex flex-col gap-1 sm:col-span-2" htmlFor="fm-remote-sim-name">
            <span className="text-fm-xs font-medium text-fm-secondary">Simulation name</span>
            <Input
              disabled={creating}
              id="fm-remote-sim-name"
              maxLength={128}
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </label>

          <div className="flex flex-col gap-1">
            <span className="text-fm-xs font-medium text-fm-secondary">Discretization</span>
            <SegmentedControl
              aria-label="Remote simulation discretization"
              disabled={creating}
              options={[
                { label: "FDM", value: "fdm" },
                { label: "FEM", value: "fem" },
              ]}
              value={backend}
              onValueChange={(value) => {
                const nextBackend = value as "fdm" | "fem";
                setBackend(nextBackend);
                setRequestedDevice(null);
                if (nextBackend === "fem") {
                  setPrecision("double");
                }
              }}
            />
          </div>

          <div className="flex flex-col gap-1">
            <span className="text-fm-xs font-medium text-fm-secondary">Compute device</span>
            <SegmentedControl
              aria-label="Remote simulation device"
              disabled={creating}
              options={[
                { label: "GPU", value: "gpu", disabled: !execution.availableDevices.gpu },
                { label: "CPU", value: "cpu", disabled: !execution.availableDevices.cpu },
              ]}
              value={execution.effectiveDevice}
              onValueChange={(value) => {
                const nextDevice = value as "cpu" | "gpu";
                setRequestedDevice(nextDevice);
                if (nextDevice === "cpu") {
                  setPrecision("double");
                }
              }}
            />
            {execution.gpuUnavailableReason ? (
              <span className="text-[11px] text-fm-muted">
                {execution.gpuUnavailableReason}
              </span>
            ) : null}
          </div>

          <div className="flex flex-col gap-1">
            <span className="text-fm-xs font-medium text-fm-secondary">Precision</span>
            <SegmentedControl
              aria-label="Remote simulation precision"
              disabled={creating}
              options={[
                {
                  label: "Double (f64)",
                  value: "double",
                  disabled: !execution.availablePrecisions.double,
                },
                {
                  label: "Single (f32)",
                  value: "single",
                  disabled: !execution.availablePrecisions.single,
                },
              ]}
              value={execution.effectivePrecision}
              onValueChange={(value) => setPrecision(value as "double" | "single")}
            />
            {execution.precisionUnavailableReason ? (
              <span className="text-[11px] text-fm-muted">
                {execution.precisionUnavailableReason}
              </span>
            ) : null}
          </div>

          <div className="flex flex-col gap-1 sm:col-span-2">
            <label className="text-fm-xs font-medium text-fm-secondary" htmlFor="fm-remote-sim-output-dir">
              Output storage directory (optional, on server)
            </label>
            <div className="flex items-center gap-2">
              <Input
                className="min-w-0 flex-1 font-mono text-fm-xs"
                disabled={creating}
                id="fm-remote-sim-output-dir"
                placeholder={runtimeContext.dataRoot ? `${runtimeContext.dataRoot}/results` : "Server default output directory"}
                value={outputDir}
                onChange={(event) => setOutputDir(event.target.value)}
              />
              {canBrowseServer ? (
                <Button
                  disabled={creating}
                  onClick={() => void handlePickOutputDirectory()}
                  size="sm"
                  type="button"
                  variant="secondary"
                >
                  <FolderOpen aria-hidden="true" size={13} />
                  Browse…
                </Button>
              ) : null}
            </div>
          </div>

          <div className="flex items-end justify-end sm:col-span-2">
            <Button disabled={!name.trim() || creating || !execution.canCreate} size="sm" type="submit">
              {creating ? (
                <>
                  <Loader2 aria-hidden="true" className="animate-spin" size={14} />
                  Creating…
                </>
              ) : (
                <>
                  <Plus aria-hidden="true" size={14} />
                  Create &amp; Open Simulation
                </>
              )}
            </Button>
          </div>
        </form>
      </section>
    </div>
  );
}

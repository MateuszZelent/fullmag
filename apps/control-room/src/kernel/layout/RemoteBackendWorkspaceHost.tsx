"use client";

import { useMemo, useState } from "react";
import { ArrowLeft, ArrowRight, Globe, Layers, Loader2, Plus, RefreshCw, Unplug, X } from "lucide-react";

import { SESSIONS_PATH } from "@/kernel/api/apiPaths";
import { KernelProvider, type KernelConnectionConfig } from "@/kernel/KernelProvider";
import { useKernel } from "@/kernel/KernelContext";
import {
  remoteBackends,
  type RemoteBackendConnection,
} from "@/kernel/remote/remoteBackends";
import { useSessionCollection } from "@/kernel/resources/useSessionCollection";
import { useSessionBootstrapStatus } from "@/kernel/resources/useSessionStatus";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { ActiveWorkspaceShell } from "./WorkspaceShellClient";

export interface RemoteBackendWorkspaceHostProps {
  readonly connection: RemoteBackendConnection;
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

  return (
    <div
      className="flex h-full min-h-0 flex-col bg-fm-app"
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
          {connection.activeSessionId ? (
            <Button
              onClick={() => remoteBackends.setActiveSessionId(connection.id, null)}
              size="sm"
              type="button"
              variant="ghost"
            >
              <ArrowLeft aria-hidden="true" size={13} />
              Remote sessions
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
        <KernelProvider connection={kernelConnection} key={connection.id}>
          <RemoteBackendBody connection={connection} />
        </KernelProvider>
      </div>
    </div>
  );
}

function RemoteBackendBody({
  connection,
}: {
  readonly connection: RemoteBackendConnection;
}) {
  const kernel = useKernel();
  const sessions = useSessionCollection();
  const sessionStatus = useSessionBootstrapStatus({
    collection: sessions.resource.data,
    enabled: Boolean(connection.activeSessionId) && sessions.state === "ready",
  });

  if (!connection.activeSessionId) {
    return <RemoteBackendLobby connection={connection} />;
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

function RemoteBackendLobby({
  connection,
}: {
  readonly connection: RemoteBackendConnection;
}) {
  const kernel = useKernel();
  const sessions = useSessionCollection();
  const [name, setName] = useState("Remote Simulation");
  const [backend, setBackend] = useState<"fdm" | "fem">("fdm");
  const [device, setDevice] = useState<"cpu" | "gpu">("gpu");
  const [precision, setPrecision] = useState<"double" | "single">("double");
  const [creating, setCreating] = useState(false);
  const [closingId, setClosingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const liveSessions =
    sessions.resource.data?.sessions.filter((entry) => entry.status !== "preview") ?? [];

  const handleOpenSession = (sessionId: string) => {
    kernel.api.setActiveSessionId(sessionId);
    remoteBackends.setActiveSessionId(connection.id, sessionId);
  };

  const handleCloseSession = async (sessionId: string) => {
    setClosingId(sessionId);
    setError(null);
    try {
      await kernel.api.sessions.delete(sessionId);
      kernel.resources.invalidate(SESSIONS_PATH, `remote-closed:${sessionId}:${Date.now()}`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "Failed to close remote session.");
    } finally {
      setClosingId(null);
    }
  };

  const handleCreateSession = async () => {
    if (!name.trim() || creating) return;
    setCreating(true);
    setError(null);
    try {
      const effectivePrecision = backend === "fem" ? "double" : precision;
      const created = await kernel.api.sessions.create({
        backend,
        device,
        name: name.trim(),
        precision: effectivePrecision,
        create_new_slot: true,
        replace_current: false,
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
            Select an active remote simulation or create a new FDM/FEM session on this backend.
          </p>
        </div>
        <Button
          onClick={() => sessions.resource.refetch()}
          size="sm"
          type="button"
          variant="secondary"
        >
          <RefreshCw aria-hidden="true" size={13} />
          Refresh
        </Button>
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
                    onClick={() => void handleCloseSession(entry.session_id)}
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
                { label: "GPU", value: "gpu" },
                { label: "CPU", value: "cpu" },
              ]}
              value={device}
              onValueChange={(value) => setDevice(value as "cpu" | "gpu")}
            />
          </div>

          <div className="flex flex-col gap-1">
            <span className="text-fm-xs font-medium text-fm-secondary">Precision</span>
            <SegmentedControl
              aria-label="Remote simulation precision"
              disabled={creating}
              options={[
                { label: "Double (f64)", value: "double" },
                { label: "Single (f32)", value: "single", disabled: backend === "fem" },
              ]}
              value={backend === "fem" ? "double" : precision}
              onValueChange={(value) => setPrecision(value as "double" | "single")}
            />
          </div>

          <div className="flex items-end justify-end sm:col-span-2">
            <Button disabled={!name.trim() || creating} size="sm" type="submit">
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

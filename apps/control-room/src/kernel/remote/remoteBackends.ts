"use client";

import { useSyncExternalStore } from "react";

import { ControlRoomApi, ControlRoomApiError } from "../api/ControlRoomApi";
import {
  awaitLocalBridgeProbe,
  normalizeControlRoomApiBase,
  parseRemoteBackendUrl,
  subscribeBridgedDesktopOrigin,
} from "../api/apiRuntimeTarget";
import type { SessionListResource } from "../api/apiTypes";
import { microLabModule } from "./microLabModule";

export { parseRemoteBackendUrl };

export type RemoteBackendSessionSummary = SessionListResource["sessions"][number];

export type RemoteBackendKind = "direct" | "microlab";

export type RemoteBackendViewMode = "lobby" | "project-workspace" | "live-session";

export interface RemoteBackendConnection {
  readonly id: string;
  readonly kind: RemoteBackendKind;
  readonly label: string;
  readonly baseUrl: string;
  readonly authToken?: string;
  readonly microLabWorker?: boolean;
  readonly useCredentials: boolean;
  readonly activeSessionId?: string | null;
  readonly viewMode?: RemoteBackendViewMode;
  readonly activeProjectPath?: string | null;
  readonly activeProjectWorkspaceItemId?: string | null;
}

export function resolveRemoteBackendViewMode(
  connection: Pick<
    RemoteBackendConnection,
    "activeSessionId" | "viewMode" | "activeProjectPath"
  >,
): RemoteBackendViewMode {
  if (connection.activeSessionId) {
    return "live-session";
  }
  if (
    connection.viewMode === "project-workspace" ||
    Boolean(connection.activeProjectPath)
  ) {
    return "project-workspace";
  }
  return "lobby";
}

export type RemoteLaunchTarget = "headless" | "remote-controlled" | number;

export interface RemoteBackendsSnapshot {
  readonly connections: readonly RemoteBackendConnection[];
  readonly activeRemoteId: string | null;
  readonly activationGeneration: number;
  readonly dialogOpen: boolean;
  readonly launchTarget?: RemoteLaunchTarget;
}

export interface RemoteBackendTestResult {
  readonly ok: boolean;
  readonly latencyMs: number;
  readonly normalizedBaseUrl?: string;
  readonly sessionCount?: number;
  readonly sessions?: readonly RemoteBackendSessionSummary[];
  readonly status?: number;
  readonly error?: string;
}

const STORAGE_KEY = "fullmag.remoteBackends.v1";

const SERVER_SNAPSHOT: RemoteBackendsSnapshot = {
  connections: [],
  activeRemoteId: null,
  activationGeneration: 0,
  dialogOpen: false,
};

let snapshot: RemoteBackendsSnapshot = SERVER_SNAPSHOT;
let publicSnapshot: RemoteBackendsSnapshot = SERVER_SNAPSHOT;
let hydrated = false;
const listeners = new Set<() => void>();

function isConnectionKindEnabled(kind: RemoteBackendKind): boolean {
  return kind !== "microlab" || microLabModule.getSnapshot();
}

function firstAvailableConnection(
  connections: readonly RemoteBackendConnection[],
): RemoteBackendConnection | undefined {
  return connections.find((connection) => isConnectionKindEnabled(connection.kind));
}

function refreshPublicSnapshot(): void {
  const connections = snapshot.connections.filter((connection) =>
    isConnectionKindEnabled(connection.kind),
  );
  const active = connections.some((connection) => connection.id === snapshot.activeRemoteId)
    ? snapshot.activeRemoteId
    : null;
  publicSnapshot = { ...snapshot, connections, activeRemoteId: active };
}

function emit(): void {
  refreshPublicSnapshot();
  for (const listener of listeners) {
    listener();
  }
}

function readSessionStorage(): RemoteBackendConnection[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.sessionStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    const valid: RemoteBackendConnection[] = [];
    for (const item of parsed) {
      if (!item || typeof item !== "object") continue;
      const rec = item as Record<string, unknown>;
      if (
        typeof rec.id !== "string" ||
        !rec.id.trim() ||
        typeof rec.baseUrl !== "string" ||
        typeof rec.label !== "string"
      ) {
        continue;
      }
      const authToken =
        typeof rec.authToken === "string" && rec.authToken.trim()
          ? rec.authToken.trim()
          : undefined;
      const useCredentials = rec.useCredentials === true;
      const validatedUrl = parseRemoteBackendUrl(rec.baseUrl, {
        hasAuthToken: Boolean(authToken),
        useCredentials,
      });
      if (!validatedUrl.ok) {
        continue;
      }
      const kind: RemoteBackendKind = rec.kind === "microlab" ? "microlab" : "direct";
      const activeSessionId =
        typeof rec.activeSessionId === "string" && rec.activeSessionId.trim()
          ? rec.activeSessionId.trim()
          : null;
      const activeProjectPath =
        typeof rec.activeProjectPath === "string" && rec.activeProjectPath.trim()
          ? rec.activeProjectPath.trim()
          : null;
      const activeProjectWorkspaceItemId =
        typeof rec.activeProjectWorkspaceItemId === "string" &&
        rec.activeProjectWorkspaceItemId.trim()
          ? rec.activeProjectWorkspaceItemId.trim()
          : null;
      const rawViewMode = rec.viewMode;
      const viewMode: RemoteBackendViewMode =
        rawViewMode === "live-session" ||
        rawViewMode === "project-workspace" ||
        rawViewMode === "lobby"
          ? rawViewMode
          : activeSessionId
            ? "live-session"
            : activeProjectPath
              ? "project-workspace"
              : "lobby";
      valid.push({
        id: rec.id.trim(),
        kind,
        label: rec.label,
        baseUrl: validatedUrl.normalizedBaseUrl,
        authToken,
        useCredentials,
        activeSessionId,
        viewMode,
        activeProjectPath,
        activeProjectWorkspaceItemId,
      });
    }
    return valid;
  } catch {
    return [];
  }
}

function writeSessionStorage(connections: readonly RemoteBackendConnection[]): void {
  if (typeof window === "undefined") return;
  try {
    // A worker grant belongs to one login and one allocation. Reattach through
    // MicroLab on reload instead of persisting it in tab storage.
    window.sessionStorage.setItem(STORAGE_KEY, JSON.stringify(connections.filter(
      (connection) => !connection.microLabWorker,
    )));
  } catch {
    // sessionStorage persistence is best-effort
  }
}

function ensureHydrated(): void {
  if (hydrated || typeof window === "undefined") return;
  hydrated = true;
  const stored = readSessionStorage();
  if (stored.length > 0) {
    snapshot = { ...snapshot, connections: stored };
    refreshPublicSnapshot();
  }
}

function pruneDisallowedBridgedConnections(): void {
  if (snapshot.connections.length === 0) return;
  const remaining = snapshot.connections.filter((conn) =>
    parseRemoteBackendUrl(conn.baseUrl, {
      hasAuthToken: Boolean(conn.authToken),
      useCredentials: conn.useCredentials,
    }).ok,
  );
  if (remaining.length === snapshot.connections.length) return;
  writeSessionStorage(remaining);
  const activeStillPresent =
    snapshot.activeRemoteId !== null &&
    remaining.some((conn) => conn.id === snapshot.activeRemoteId);
  const nextActive = activeStillPresent
    ? snapshot.activeRemoteId
    : firstAvailableConnection(remaining)?.id ?? null;
  const activeChanged = nextActive !== snapshot.activeRemoteId;
  snapshot = {
    ...snapshot,
    connections: remaining,
    activeRemoteId: nextActive,
    activationGeneration: activeChanged
      ? snapshot.activationGeneration + 1
      : snapshot.activationGeneration,
  };
  emit();
}

subscribeBridgedDesktopOrigin(pruneDisallowedBridgedConnections);

export function deriveRemoteBackendLabel(baseUrl: string, kind: RemoteBackendKind): string {
  const normalized = normalizeControlRoomApiBase(baseUrl) ?? baseUrl.trim();
  const fallback = kind === "microlab" && microLabModule.getSnapshot()
    ? "MicroLab backend"
    : "Remote backend";
  try {
    const url = new URL(normalized);
    const segments = url.pathname.split("/").filter(Boolean);
    const tail = segments.at(-1);
    if (tail) {
      return tail;
    }
    return url.host || fallback;
  } catch {
    return fallback;
  }
}

function makeRemoteId(): string {
  const random =
    globalThis.crypto?.randomUUID?.() ??
    `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  return `remote-${random}`;
}

export const remoteBackends = {
  subscribe(listener: () => void): () => void {
    ensureHydrated();
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },

  getSnapshot(): RemoteBackendsSnapshot {
    ensureHydrated();
    return publicSnapshot;
  },

  getServerSnapshot(): RemoteBackendsSnapshot {
    return SERVER_SNAPSHOT;
  },

  openDialog(launchTarget?: RemoteLaunchTarget): void {
    ensureHydrated();
    if (snapshot.dialogOpen) return;
    snapshot = { ...snapshot, dialogOpen: true, launchTarget };
    emit();
  },

  closeDialog(): void {
    ensureHydrated();
    if (!snapshot.dialogOpen) return;
    snapshot = { ...snapshot, dialogOpen: false, launchTarget: undefined };
    emit();
  },

  setDialogOpen(open: boolean): void {
    ensureHydrated();
    if (snapshot.dialogOpen === open) return;
    snapshot = { ...snapshot, dialogOpen: open, launchTarget: undefined };
    emit();
  },

  connect(input: {
    readonly kind: RemoteBackendKind;
    readonly baseUrl: string;
    readonly label?: string;
    readonly authToken?: string;
    readonly microLabWorker?: boolean;
    readonly useCredentials: boolean;
    readonly activeSessionId?: string | null;
  }): RemoteBackendConnection {
    if (!isConnectionKindEnabled(input.kind)) {
      throw new Error("This connection type is disabled in Settings.");
    }
    ensureHydrated();
    const authToken = input.authToken?.trim() || undefined;
    const parsedUrl = parseRemoteBackendUrl(input.baseUrl, {
      hasAuthToken: Boolean(authToken),
      useCredentials: input.useCredentials,
    });
    if (!parsedUrl.ok) {
      throw new Error(parsedUrl.error);
    }
    const normalizedBaseUrl = parsedUrl.normalizedBaseUrl;
    const label = input.label?.trim() || deriveRemoteBackendLabel(normalizedBaseUrl, input.kind);
    const activeSessionId = input.activeSessionId ?? null;
    const connection: RemoteBackendConnection = {
      id: makeRemoteId(),
      kind: input.kind,
      ...(input.microLabWorker ? { microLabWorker: true } : {}),
      label,
      baseUrl: normalizedBaseUrl,
      authToken,
      useCredentials: input.useCredentials,
      activeSessionId,
      viewMode: activeSessionId ? "live-session" : "lobby",
      activeProjectPath: null,
      activeProjectWorkspaceItemId: null,
    };
    const nextConnections = [...snapshot.connections, connection];
    writeSessionStorage(nextConnections);
    snapshot = {
      connections: nextConnections,
      activeRemoteId: connection.id,
      activationGeneration: snapshot.activationGeneration + 1,
      dialogOpen: false,
    };
    emit();
    return connection;
  },

  activate(id: string | null): void {
    ensureHydrated();
    if (snapshot.activeRemoteId === id) return;
    if (id !== null) {
      const target = snapshot.connections.find((connection) => connection.id === id);
      if (!target || !isConnectionKindEnabled(target.kind)) return;
    }
    snapshot = {
      ...snapshot,
      activeRemoteId: id,
      activationGeneration: snapshot.activationGeneration + 1,
    };
    emit();
  },

  setActiveSessionId(remoteId: string, sessionId: string | null): void {
    ensureHydrated();
    const target = snapshot.connections.find((connection) => connection.id === remoteId);
    if (!target || !isConnectionKindEnabled(target.kind)) return;
    let changed = false;
    const nextViewMode: RemoteBackendViewMode = sessionId ? "live-session" : "lobby";
    const nextConnections = snapshot.connections.map((conn) => {
      if (conn.id !== remoteId) return conn;
      if (
        (conn.activeSessionId ?? null) === sessionId &&
        (conn.viewMode ?? (conn.activeSessionId ? "live-session" : "lobby")) === nextViewMode &&
        (sessionId !== null || (conn.activeProjectPath ?? null) === null)
      ) {
        return conn;
      }
      changed = true;
      return {
        ...conn,
        activeSessionId: sessionId,
        viewMode: nextViewMode,
        ...(sessionId === null
          ? { activeProjectPath: null, activeProjectWorkspaceItemId: null }
          : {}),
      };
    });
    if (!changed) return;
    writeSessionStorage(nextConnections);
    snapshot = { ...snapshot, connections: nextConnections };
    emit();
  },

  /**
   * Transitions a remote connection into sessionless `project-workspace` view
   * (ADR 0033 / ADR 0039) without starting or selecting any runtime session.
   */
  openProjectWorkspace(
    remoteId: string,
    targetProject: {
      readonly path: string;
      readonly workspaceItemId?: string | null;
    },
  ): void {
    ensureHydrated();
    const target = snapshot.connections.find((connection) => connection.id === remoteId);
    if (!target || !isConnectionKindEnabled(target.kind)) return;
    const normalizedPath = targetProject.path.trim();
    if (!normalizedPath) return;
    const workspaceItemId = targetProject.workspaceItemId?.trim() || null;
    let changed = false;
    const nextConnections = snapshot.connections.map((conn) => {
      if (conn.id !== remoteId) return conn;
      if (
        conn.viewMode === "project-workspace" &&
        conn.activeSessionId === null &&
        conn.activeProjectPath === normalizedPath &&
        (conn.activeProjectWorkspaceItemId ?? null) === workspaceItemId
      ) {
        return conn;
      }
      changed = true;
      return {
        ...conn,
        activeSessionId: null,
        viewMode: "project-workspace" as const,
        activeProjectPath: normalizedPath,
        activeProjectWorkspaceItemId: workspaceItemId,
      };
    });
    if (!changed) return;
    writeSessionStorage(nextConnections);
    snapshot = { ...snapshot, connections: nextConnections };
    emit();
  },

  returnToLobby(remoteId: string): void {
    this.setActiveSessionId(remoteId, null);
  },

  remove(id: string): void {
    ensureHydrated();
    const index = snapshot.connections.findIndex((conn) => conn.id === id);
    if (index === -1) return;
    if (!isConnectionKindEnabled(snapshot.connections[index]!.kind)) return;
    const nextConnections = snapshot.connections.filter((conn) => conn.id !== id);
    writeSessionStorage(nextConnections);
    const nextActive =
      snapshot.activeRemoteId === id
        ? firstAvailableConnection(nextConnections)?.id ?? null
        : snapshot.activeRemoteId;
    const activeChanged = nextActive !== snapshot.activeRemoteId;
    snapshot = {
      ...snapshot,
      connections: nextConnections,
      activeRemoteId: nextActive,
      activationGeneration: activeChanged
        ? snapshot.activationGeneration + 1
        : snapshot.activationGeneration,
    };
    emit();
  },

  resetForTests(): void {
    hydrated = false;
    snapshot = SERVER_SNAPSHOT;
    if (typeof window !== "undefined") {
      try {
        window.sessionStorage.removeItem(STORAGE_KEY);
      } catch {
        // ignore
      }
    }
    emit();
  },
};

function handleMicroLabSettingChange(): void {
  if (!microLabModule.getSnapshot()) {
    // Drop ephemeral grants even when another tab has focus. Manual connections
    // are still hidden until the module is enabled again.
    snapshot = {
      ...snapshot,
      connections: snapshot.connections.filter((connection) => !connection.microLabWorker),
    };
    const active = snapshot.connections.find(
      (connection) => connection.id === snapshot.activeRemoteId,
    );
    if (snapshot.activeRemoteId !== null && (!active || active.kind === "microlab")) {
      snapshot = {
        ...snapshot,
        activeRemoteId: null,
        activationGeneration: snapshot.activationGeneration + 1,
      };
    }
  }
  emit();
}

microLabModule.subscribe(handleMicroLabSettingChange);

export function useRemoteBackends(): RemoteBackendsSnapshot {
  return useSyncExternalStore(
    remoteBackends.subscribe,
    remoteBackends.getSnapshot,
    remoteBackends.getServerSnapshot,
  );
}

export async function testRemoteBackendConnection(config: {
  readonly baseUrl: string;
  readonly kind?: RemoteBackendKind;
  readonly authToken?: string;
  readonly useCredentials: boolean;
}): Promise<RemoteBackendTestResult> {
  const startedAt = performance.now();
  const kind = config.kind ?? "direct";
  if (!isConnectionKindEnabled(kind)) {
    return {
      ok: false,
      latencyMs: 0,
      error: "This connection type is disabled in Settings.",
    };
  }
  const trimmedToken = config.authToken?.trim() || null;
  const bridgedDesktopOrigin = await awaitLocalBridgeProbe();
  if (!isConnectionKindEnabled(kind)) {
    return {
      ok: false,
      latencyMs: 0,
      error: "This connection type is disabled in Settings.",
    };
  }
  const parsedUrl = parseRemoteBackendUrl(config.baseUrl, {
    bridgedDesktopOrigin,
    hasAuthToken: Boolean(trimmedToken),
    useCredentials: config.useCredentials,
  });
  if (!parsedUrl.ok) {
    return {
      ok: false,
      latencyMs: 0,
      error: parsedUrl.error,
    };
  }
  const normalized = parsedUrl.normalizedBaseUrl;

  const api = new ControlRoomApi({
    allowLocalAuthoringPin: false,
    allowLocalBridgeCapability: false,
    authToken: trimmedToken,
    baseUrl: normalized,
    credentialsMode: config.useCredentials ? "include" : undefined,
    expectedApiInstance: null,
    maxGetRetries: 0,
  });

  try {
    const list = await api.sessions.list({
      signal: typeof AbortSignal !== "undefined" && "timeout" in AbortSignal
        ? AbortSignal.timeout(8_000)
        : undefined,
    });
    const latencyMs = Math.max(1, Math.round(performance.now() - startedAt));
    if (!isConnectionKindEnabled(kind)) {
      return {
        ok: false,
        latencyMs,
        error: "This connection type is disabled in Settings.",
      };
    }
    const liveSessions = list.sessions.filter((entry) => entry.status !== "preview");
    return {
      ok: true,
      latencyMs,
      normalizedBaseUrl: normalized,
      sessionCount: liveSessions.length,
      sessions: liveSessions,
    };
  } catch (error) {
    const latencyMs = Math.max(1, Math.round(performance.now() - startedAt));
    if (error instanceof ControlRoomApiError) {
      return {
        ok: false,
        latencyMs,
        status: error.status,
        error:
          error.status === 401 || error.status === 403
            ? `Authentication failed (HTTP ${error.status}). Check your Bearer token or OAuth cookie setting.`
            : `HTTP ${error.status}: ${error.message}`,
      };
    }
    return {
      ok: false,
      latencyMs,
      error: error instanceof Error ? error.message : "Could not reach remote backend.",
    };
  }
}

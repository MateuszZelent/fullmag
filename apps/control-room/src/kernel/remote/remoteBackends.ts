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

export { parseRemoteBackendUrl };

export type RemoteBackendSessionSummary = SessionListResource["sessions"][number];

export type RemoteBackendKind = "direct" | "microlab";

export interface RemoteBackendConnection {
  readonly id: string;
  readonly kind: RemoteBackendKind;
  readonly label: string;
  readonly baseUrl: string;
  readonly authToken?: string;
  readonly useCredentials: boolean;
  readonly activeSessionId?: string | null;
}

export interface RemoteBackendsSnapshot {
  readonly connections: readonly RemoteBackendConnection[];
  readonly activeRemoteId: string | null;
  readonly activationGeneration: number;
  readonly dialogOpen: boolean;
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
let hydrated = false;
const listeners = new Set<() => void>();

function emit(): void {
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
      valid.push({
        id: rec.id.trim(),
        kind,
        label: rec.label,
        baseUrl: validatedUrl.normalizedBaseUrl,
        authToken,
        useCredentials,
        activeSessionId:
          typeof rec.activeSessionId === "string" && rec.activeSessionId.trim()
            ? rec.activeSessionId.trim()
            : null,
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
    window.sessionStorage.setItem(STORAGE_KEY, JSON.stringify(connections));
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
    : remaining[0]?.id ?? null;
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
  try {
    const url = new URL(normalized);
    const segments = url.pathname.split("/").filter(Boolean);
    const tail = segments.at(-1);
    if (tail) {
      return tail;
    }
    return url.host || (kind === "microlab" ? "Microlab backend" : "Remote backend");
  } catch {
    return kind === "microlab" ? "Microlab backend" : "Remote backend";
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
    return snapshot;
  },

  getServerSnapshot(): RemoteBackendsSnapshot {
    return SERVER_SNAPSHOT;
  },

  openDialog(): void {
    ensureHydrated();
    if (snapshot.dialogOpen) return;
    snapshot = { ...snapshot, dialogOpen: true };
    emit();
  },

  closeDialog(): void {
    ensureHydrated();
    if (!snapshot.dialogOpen) return;
    snapshot = { ...snapshot, dialogOpen: false };
    emit();
  },

  setDialogOpen(open: boolean): void {
    ensureHydrated();
    if (snapshot.dialogOpen === open) return;
    snapshot = { ...snapshot, dialogOpen: open };
    emit();
  },

  connect(input: {
    readonly kind: RemoteBackendKind;
    readonly baseUrl: string;
    readonly label?: string;
    readonly authToken?: string;
    readonly useCredentials: boolean;
    readonly activeSessionId?: string | null;
  }): RemoteBackendConnection {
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
    const connection: RemoteBackendConnection = {
      id: makeRemoteId(),
      kind: input.kind,
      label,
      baseUrl: normalizedBaseUrl,
      authToken,
      useCredentials: input.useCredentials,
      activeSessionId: input.activeSessionId ?? null,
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
    if (id !== null && !snapshot.connections.some((conn) => conn.id === id)) return;
    snapshot = {
      ...snapshot,
      activeRemoteId: id,
      activationGeneration: snapshot.activationGeneration + 1,
    };
    emit();
  },

  setActiveSessionId(remoteId: string, sessionId: string | null): void {
    ensureHydrated();
    let changed = false;
    const nextConnections = snapshot.connections.map((conn) => {
      if (conn.id !== remoteId) return conn;
      if ((conn.activeSessionId ?? null) === sessionId) return conn;
      changed = true;
      return { ...conn, activeSessionId: sessionId };
    });
    if (!changed) return;
    writeSessionStorage(nextConnections);
    snapshot = { ...snapshot, connections: nextConnections };
    emit();
  },

  remove(id: string): void {
    ensureHydrated();
    const index = snapshot.connections.findIndex((conn) => conn.id === id);
    if (index === -1) return;
    const nextConnections = snapshot.connections.filter((conn) => conn.id !== id);
    writeSessionStorage(nextConnections);
    const nextActive =
      snapshot.activeRemoteId === id
        ? nextConnections[Math.min(index, nextConnections.length - 1)]?.id ?? null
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

export function useRemoteBackends(): RemoteBackendsSnapshot {
  return useSyncExternalStore(
    remoteBackends.subscribe,
    remoteBackends.getSnapshot,
    remoteBackends.getServerSnapshot,
  );
}

export async function testRemoteBackendConnection(config: {
  readonly baseUrl: string;
  readonly authToken?: string;
  readonly useCredentials: boolean;
}): Promise<RemoteBackendTestResult> {
  const startedAt = performance.now();
  const trimmedToken = config.authToken?.trim() || null;
  const bridgedDesktopOrigin = await awaitLocalBridgeProbe();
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

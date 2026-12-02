"use client";

import { useCallback, useEffect, useSyncExternalStore } from "react";

import { SESSIONS_PATH } from "../api/apiPaths";
import type { SessionListResource } from "../api/apiTypes";
import { useKernel } from "../KernelContext";

import type { ResourceResult } from "./resourceTypes";
import { useResource } from "./useResource";

export type SessionCollectionState = "error" | "loading" | "no-session" | "ready";

export function resolveSessionCollectionState(
  collection: SessionListResource,
  expectedSessionId?: string | null,
): Exclude<SessionCollectionState, "error" | "loading"> {
  const explicitId = expectedSessionId?.trim();
  if (explicitId && explicitId !== "current") {
    return collection.sessions.some(
      (session) =>
        session.session_id === explicitId && session.status !== "preview",
    )
      ? "ready"
      : "no-session";
  }
  return collection.sessions.some((session) => session.current) ? "ready" : "no-session";
}

/**
 * Keep a confirmed collection authoritative while a later refresh is failing.
 * The resource retains its last data on refresh errors; dropping the shell in
 * that state would turn a transport interruption into a destructive UI reset.
 */
export function resolveSessionCollectionResourceState(
  resource: Pick<ResourceResult<SessionListResource>, "data" | "status">,
  expectedSessionId?: string | null,
): SessionCollectionState {
  if (resource.data) return resolveSessionCollectionState(resource.data, expectedSessionId);
  return resource.status === "error" ? "error" : "loading";
}

const subscribeNoop = () => () => undefined;

export function useActiveSessionId(): string | null {
  const { api } = useKernel();
  return useSyncExternalStore(
    useCallback(
      (listener) =>
        typeof api.subscribeActiveSessionId === "function"
          ? api.subscribeActiveSessionId(listener)
          : subscribeNoop(),
      [api],
    ),
    () => (typeof api.getActiveSessionId === "function" ? api.getActiveSessionId() : null),
    () => null,
  );
}

export function useSessionCollection(): {
  readonly resource: ResourceResult<SessionListResource>;
  readonly state: SessionCollectionState;
} {
  const { api } = useKernel();
  const activeSessionId = useActiveSessionId();
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) => api.sessions.list({ signal }),
    [api],
  );
  const resource = useResource<SessionListResource>({
    load,
    resolveRevision: () => null,
    resourceKey: SESSIONS_PATH,
  });
  const refetch = resource.refetch;
  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const handleRefresh = () => {
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      void refetch();
    };
    window.addEventListener("focus", handleRefresh);
    document.addEventListener("visibilitychange", handleRefresh);
    return () => {
      window.removeEventListener("focus", handleRefresh);
      document.removeEventListener("visibilitychange", handleRefresh);
    };
  }, [refetch]);
  const state = resolveSessionCollectionResourceState(resource, activeSessionId);

  return { resource, state };
}

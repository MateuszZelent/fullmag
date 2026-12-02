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

const FOCUS_REFRESH_DEBOUNCE_MS = 150;

interface FocusRefreshOwner {
  readonly refetchers: Set<() => void>;
  timer: ReturnType<typeof setTimeout> | null;
  readonly handleRefresh: () => void;
}

const focusRefreshOwners = new WeakMap<object, FocusRefreshOwner>();
const inflightSessionLists = new WeakMap<object, Promise<SessionListResource>>();

function loadSessionsShared(
  api: ReturnType<typeof useKernel>["api"],
  signal: AbortSignal,
): Promise<SessionListResource> {
  const existing = inflightSessionLists.get(api);
  if (existing) {
    return existing;
  }
  const request = api.sessions.list({ signal }).finally(() => {
    if (inflightSessionLists.get(api) === request) {
      inflightSessionLists.delete(api);
    }
  });
  inflightSessionLists.set(api, request);
  return request;
}

function registerSessionFocusRefresh(
  api: ReturnType<typeof useKernel>["api"],
  refetch: () => void,
): () => void {
  if (typeof window === "undefined") return () => undefined;
  let owner = focusRefreshOwners.get(api);
  if (!owner) {
    const refetchers = new Set<() => void>();
    const created: FocusRefreshOwner = {
      refetchers,
      timer: null,
      handleRefresh: () => {
        if (typeof document !== "undefined" && document.visibilityState === "hidden") {
          return;
        }
        if (created.timer !== null) {
          clearTimeout(created.timer);
        }
        created.timer = setTimeout(() => {
          created.timer = null;
          if (typeof document !== "undefined" && document.visibilityState === "hidden") {
            return;
          }
          if (inflightSessionLists.has(api)) {
            return;
          }
          const firstRefetch = created.refetchers.values().next().value;
          if (firstRefetch) {
            void firstRefetch();
          }
        }, FOCUS_REFRESH_DEBOUNCE_MS);
      },
    };
    window.addEventListener("focus", created.handleRefresh);
    document.addEventListener("visibilitychange", created.handleRefresh);
    focusRefreshOwners.set(api, created);
    owner = created;
  }
  owner.refetchers.add(refetch);
  return () => {
    const current = focusRefreshOwners.get(api);
    if (!current) return;
    current.refetchers.delete(refetch);
    if (current.refetchers.size === 0) {
      if (current.timer !== null) {
        clearTimeout(current.timer);
        current.timer = null;
      }
      window.removeEventListener("focus", current.handleRefresh);
      document.removeEventListener("visibilitychange", current.handleRefresh);
      focusRefreshOwners.delete(api);
    }
  };
}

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
    ({ signal }: { signal: AbortSignal }) => loadSessionsShared(api, signal),
    [api],
  );
  const resource = useResource<SessionListResource>({
    load,
    resolveRevision: () => null,
    resourceKey: SESSIONS_PATH,
  });
  const refetch = resource.refetch;
  useEffect(
    () => registerSessionFocusRefresh(api, refetch),
    [api, refetch],
  );
  const state = resolveSessionCollectionResourceState(resource, activeSessionId);

  return { resource, state };
}

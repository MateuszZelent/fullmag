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

const COLLECTION_REFRESH_DEBOUNCE_MS = 150;

interface CollectionRefreshOwner {
  readonly refetchers: Set<() => void>;
  timer: ReturnType<typeof setTimeout> | null;
  readonly dispose: () => void;
}

const collectionRefreshOwners = new WeakMap<object, CollectionRefreshOwner>();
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

function registerSessionCollectionRefresh(
  api: ReturnType<typeof useKernel>["api"],
  resources: ReturnType<typeof useKernel>["resources"],
  refetch: () => void,
): () => void {
  if (typeof window === "undefined") return () => undefined;
  let owner = collectionRefreshOwners.get(api);
  if (!owner) {
    const refetchers = new Set<() => void>();
    let waiting = false;
    const refresh = () => {
      created.timer = null;
      if (document.visibilityState === "hidden" || waiting) return;
      const pending = inflightSessionLists.get(api);
      if (pending) {
        // The outstanding response may predate the change. Queue one trailing
        // read even if it fails, without retaining unmounted consumers.
        waiting = true;
        const resume = () => {
          waiting = false;
          if (refetchers.size > 0) schedule();
        };
        void pending.then(resume, resume);
        return;
      }
      refetchers.values().next().value?.();
    };
    const schedule = () => {
      if (document.visibilityState === "hidden" || created.timer !== null || waiting) return;
      created.timer = setTimeout(refresh, COLLECTION_REFRESH_DEBOUNCE_MS);
    };

    // Only local invalidations publish. Peer hints use a manual refetch so
    // they cannot echo, and each tab retains its own active session.
    let channel: BroadcastChannel | undefined;
    if (window.BroadcastChannel && typeof api.getBaseUrl === "function") {
      try {
        channel = new window.BroadcastChannel(`fullmag:sessions:v1:${api.getBaseUrl()}`);
        channel.onmessage = schedule;
      } catch {
        // Restricted browsing contexts can still reconcile on focus.
      }
    }
    const unsubscribe = channel
      ? resources.subscribe(SESSIONS_PATH, () => channel?.postMessage("changed"))
      : undefined;
    const created: CollectionRefreshOwner = {
      refetchers,
      timer: null,
      dispose: () => {
        if (created.timer !== null) clearTimeout(created.timer);
        window.removeEventListener("focus", schedule);
        document.removeEventListener("visibilitychange", schedule);
        unsubscribe?.();
        channel?.close();
      },
    };
    window.addEventListener("focus", schedule);
    document.addEventListener("visibilitychange", schedule);
    collectionRefreshOwners.set(api, created);
    owner = created;
  }
  owner.refetchers.add(refetch);
  return () => {
    const current = collectionRefreshOwners.get(api);
    if (!current) return;
    current.refetchers.delete(refetch);
    if (current.refetchers.size === 0) {
      current.dispose();
      collectionRefreshOwners.delete(api);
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
  const { api, resources } = useKernel();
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
    () => registerSessionCollectionRefresh(api, resources, refetch),
    [api, resources, refetch],
  );
  const state = resolveSessionCollectionResourceState(resource, activeSessionId);

  return { resource, state };
}

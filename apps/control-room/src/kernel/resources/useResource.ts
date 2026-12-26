"use client";

import {
  useCallback,
  useEffect,
  useEffectEvent,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import type { ResourceRevision } from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import type { KernelApi } from "../types";
import { DIAGNOSTIC_EVENT_NAMES } from "../performance/diagnostic-recorder/diagnosticRecorderTypes";
import { errorRetryDelayMs } from "../realtime/communicationPolicy";

import {
  sharedResourceRuntimeStore,
  type ResourceRetryPolicy,
  type ResourceRuntimeSnapshot,
  type ResourceRuntimeStore,
} from "./ResourceRuntimeStore";
import {
  emitResourceLoadFailed,
  normalizeResourceLoadFailure,
} from "./resourceLoadFailure";
import { resourceRuntimeKeyForClientScope } from "./resourceClientScope";
import type { ResourceKey, ResourceResult } from "./resourceTypes";
import { markResourceLoading, type ResourceState } from "./resourceState";

interface LoadContext {
  resourceKey: ResourceKey;
  sessionScopeKey?: string;
  signal: AbortSignal;
}

type ResourceErrorNotificationPolicy =
  | boolean
  | ((error: unknown) => boolean);

interface UseResourceOptions<TData> {
  abortStaleInflight?: boolean;
  enabled?: boolean;
  load: (context: LoadContext) => Promise<TData>;
  minRefetchIntervalMs?: number;
  /** Keep resource state/diagnostics while selecting global error notifications. */
  notifyOnError?: ResourceErrorNotificationPolicy;
  pauseLoad?: boolean;
  retryPolicy?: ResourceRetryPolicy | null;
  resolveRevision?: (data: TData) => ResourceRevision | null;
  resourceKey: ResourceKey;
  /**
   * Key whose invalidation revision drives refetches, when it differs from
   * the data key (e.g. a query-specific key refreshed by a base-path
   * invalidation). Use this instead of embedding `#revision=` in
   * `resourceKey`: a revision-suffixed key creates an empty store entry on
   * every invalidation, which drops the last good data (flicker) and
   * defeats ETag reuse.
   */
  revisionKey?: ResourceKey;
}

interface UseResourceSelectorOptions<TData, TSelected>
  extends UseResourceOptions<TData> {
  isEqual?: (previous: TSelected, next: TSelected) => boolean;
  selector: (resource: ResourceResult<TData>) => TSelected;
}

const NOOP_SUBSCRIBE = () => undefined;
const NOOP_REFETCH = () => undefined;
const NOOP_RESOLVE_REVISION = () => null;
export const DEFAULT_RESOURCE_RETRYABLE_REASON_CODES = [
  "field_materialization_pending",
  "field_pending",
  "field_unmaterialized",
  "materialization_pending",
  "not_ready",
  "pending",
  "temporary_not_found",
  "transient_not_found",
] as const;
const getServerRevision = (): ResourceRevision | null => null;
const SERVER_RUNTIME_SNAPSHOT: ResourceRuntimeSnapshot<unknown> = {
  data: null,
  error: null,
  revision: null,
  settledExternalRevision: null,
  settledResourceKey: null,
  status: "loading",
};

function getServerRuntimeSnapshot<TData>(): ResourceRuntimeSnapshot<TData> {
  return SERVER_RUNTIME_SNAPSHOT as ResourceRuntimeSnapshot<TData>;
}

export function useResource<TData>({
  abortStaleInflight = false,
  enabled = true,
  load,
  minRefetchIntervalMs,
  notifyOnError = true,
  pauseLoad = false,
  retryPolicy,
  resolveRevision,
  resourceKey,
  revisionKey,
}: UseResourceOptions<TData>): ResourceResult<TData> {
  const { api, bus, diagnosticRecorder, resources } = useKernel();
  const runtimeStore = sharedResourceRuntimeStore as ResourceRuntimeStore<TData>;
  const runtimeResourceKey = resourceRuntimeKeyForClientScope(
    resourceKey,
    api.resourceCacheScope,
  );
  const effectiveRetryPolicy = useMemo(
    () => resolveResourceRetryPolicy(retryPolicy),
    [retryPolicy],
  );

  // Stabilize the subscribe callback so useSyncExternalStore doesn't
  // unsubscribe/resubscribe on every render.
  const externalRevisionKey = revisionKey ?? resourceKey;
  const subscribeStable = useCallback(
    (onStoreChange: () => void) =>
      enabled
        ? resources.subscribe(externalRevisionKey, onStoreChange)
        : NOOP_SUBSCRIBE,
    [enabled, resources, externalRevisionKey],
  );
  const getSnapshot = useCallback(
    () => resources.getRevision(externalRevisionKey),
    [resources, externalRevisionKey],
  );

  const externalRevision = useSyncExternalStore(
    subscribeStable,
    getSnapshot,
    getServerRevision,
  );

  const subscribeRuntime = useCallback(
    (onStoreChange: () => void) =>
      enabled
        ? runtimeStore.subscribe(runtimeResourceKey, onStoreChange)
        : NOOP_SUBSCRIBE,
    [enabled, runtimeResourceKey, runtimeStore],
  );
  const getRuntimeSnapshot = useCallback(
    () => runtimeStore.getSnapshot<TData>(runtimeResourceKey),
    [runtimeResourceKey, runtimeStore],
  );
  const state = useSyncExternalStore<ResourceRuntimeSnapshot<TData>>(
    subscribeRuntime,
    getRuntimeSnapshot,
    getServerRuntimeSnapshot,
  );
  const [refreshToken, setRefreshToken] = useState(0);
  const [loadedRefreshToken, setLoadedRefreshToken] = useState(refreshToken);

  // Track consecutive errors to apply backoff before retrying.
  const errorCountRef = useRef(0);

  useResourceLoader({
    abortStaleInflight,
    bus,
    diagnosticRecorder,
    enabled,
    errorCountRef,
    externalRevision,
    load: (context) => load({ ...context, resourceKey }),
    loadedRefreshToken,
    minRefetchIntervalMs,
    notifyOnError,
    pauseLoad,
    retryPolicy: effectiveRetryPolicy,
    refreshToken,
    resolveRevision,
    resourceKey,
    runtimeResourceKey,
    runtimeStore,
    setLoadedRefreshToken,
  });

  const refetch = useCallback(() => {
    errorCountRef.current = 0;
    setRefreshToken((current) => current + 1);
  }, []);

  if (!enabled) {
    return {
      data: null,
      error: null,
      refetch,
      revision: externalRevision,
      status: "idle",
    };
  }

  const visibleState = visibleResourceState({
    externalRevision,
    manualRefreshPending: refreshToken !== loadedRefreshToken,
    pauseLoad,
    resourceKey: runtimeResourceKey,
    state,
  });

  return { ...visibleState, refetch };
}

export function useResourceSelector<TData, TSelected>({
  abortStaleInflight = false,
  enabled = true,
  isEqual = Object.is,
  load,
  minRefetchIntervalMs,
  notifyOnError = true,
  pauseLoad = false,
  retryPolicy,
  resolveRevision,
  resourceKey,
  revisionKey,
  selector,
}: UseResourceSelectorOptions<TData, TSelected>): TSelected {
  const { api, bus, diagnosticRecorder, resources } = useKernel();
  const runtimeStore = sharedResourceRuntimeStore as ResourceRuntimeStore<TData>;
  const runtimeResourceKey = resourceRuntimeKeyForClientScope(
    resourceKey,
    api.resourceCacheScope,
  );
  const effectiveRetryPolicy = useMemo(
    () => resolveResourceRetryPolicy(retryPolicy),
    [retryPolicy],
  );
  const [refreshToken, setRefreshToken] = useState(0);
  const [loadedRefreshToken, setLoadedRefreshToken] = useState(refreshToken);
  const errorCountRef = useRef(0);
  const selectedRef = useRef<{
    resourceKey: ResourceKey;
    selected: TSelected;
  } | null>(null);

  const externalRevisionKey = revisionKey ?? resourceKey;
  const subscribeStable = useCallback(
    (onStoreChange: () => void) =>
      enabled
        ? resources.subscribe(externalRevisionKey, onStoreChange)
        : NOOP_SUBSCRIBE,
    [enabled, resources, externalRevisionKey],
  );
  const getSnapshot = useCallback(
    () => resources.getRevision(externalRevisionKey),
    [resources, externalRevisionKey],
  );

  const externalRevision = useSyncExternalStore(
    subscribeStable,
    getSnapshot,
    getServerRevision,
  );

  const refetch = useCallback(() => {
    errorCountRef.current = 0;
    setRefreshToken((current) => current + 1);
  }, []);

  const serverSelectedSnapshot = useMemo(
    () => selector({
      data: null,
      error: null,
      refetch: NOOP_REFETCH,
      revision: null,
      status: enabled && !pauseLoad ? "loading" : "idle",
    }),
    [enabled, pauseLoad, selector],
  );

  const subscribeRuntime = useCallback(
    (onStoreChange: () => void) =>
      enabled
        ? runtimeStore.subscribe(runtimeResourceKey, onStoreChange)
        : NOOP_SUBSCRIBE,
    [enabled, runtimeResourceKey, runtimeStore],
  );
  const getRuntimeSelectedSnapshot = useCallback(() => {
    const state = runtimeStore.getSnapshot<TData>(runtimeResourceKey);
    const visibleState = visibleResourceResult({
      enabled,
      externalRevision,
      manualRefreshPending: refreshToken !== loadedRefreshToken,
      pauseLoad,
      refetch,
      resourceKey: runtimeResourceKey,
      state,
    });
    const selected = selector(visibleState);
    const previous = selectedRef.current;
    if (
      previous?.resourceKey === runtimeResourceKey &&
      isEqual(previous.selected, selected)
    ) {
      return previous.selected;
    }

    selectedRef.current = { resourceKey: runtimeResourceKey, selected };
    return selected;
  }, [
    enabled,
    externalRevision,
    isEqual,
    loadedRefreshToken,
    pauseLoad,
    refetch,
    runtimeResourceKey,
    refreshToken,
    runtimeStore,
    selector,
  ]);

  const selected = useSyncExternalStore(
    subscribeRuntime,
    getRuntimeSelectedSnapshot,
    () => serverSelectedSnapshot,
  );

  useResourceLoader({
    abortStaleInflight,
    bus,
    diagnosticRecorder,
    enabled,
    errorCountRef,
    externalRevision,
    load: (context) => load({ ...context, resourceKey }),
    loadedRefreshToken,
    minRefetchIntervalMs,
    notifyOnError,
    pauseLoad,
    retryPolicy: effectiveRetryPolicy,
    refreshToken,
    resolveRevision,
    resourceKey,
    runtimeResourceKey,
    runtimeStore,
    setLoadedRefreshToken,
  });

  return selected;
}

function useResourceLoader<TData>({
  abortStaleInflight = false,
  bus,
  diagnosticRecorder,
  enabled,
  errorCountRef,
  externalRevision,
  load,
  loadedRefreshToken,
  minRefetchIntervalMs = 0,
  notifyOnError = true,
  pauseLoad = false,
  retryPolicy,
  refreshToken,
  resolveRevision,
  resourceKey,
  runtimeResourceKey,
  runtimeStore,
  setLoadedRefreshToken,
}: {
  abortStaleInflight?: boolean;
  bus: KernelApi["bus"];
  diagnosticRecorder: KernelApi["diagnosticRecorder"];
  enabled: boolean;
  errorCountRef: { current: number };
  externalRevision: ResourceRevision | null;
  load: (context: LoadContext) => Promise<TData>;
  loadedRefreshToken: number;
  minRefetchIntervalMs?: number;
  notifyOnError?: ResourceErrorNotificationPolicy;
  pauseLoad?: boolean;
  retryPolicy?: ResourceRetryPolicy;
  refreshToken: number;
  resolveRevision?: (data: TData) => ResourceRevision | null;
  resourceKey: ResourceKey;
  runtimeResourceKey: ResourceKey;
  runtimeStore: ResourceRuntimeStore<TData>;
  setLoadedRefreshToken: (token: number) => void;
}): void {
  const loadLatest = useEffectEvent(load);
  const resolveRevisionLatest = useEffectEvent(
    resolveRevision ?? NOOP_RESOLVE_REVISION,
  );
  const retryResourceKey = useRef(runtimeResourceKey);
  const reportDeferredRetry = useRef<(() => void) | null>(null);
  const observeDeferredRetry = enabled && retryPolicy?.keepLoadingWhileRetrying === true;

  useEffect(() => {
    if (!observeDeferredRetry) return;
    const unsubscribe = runtimeStore.subscribe(runtimeResourceKey, () => {
      reportDeferredRetry.current?.();
    });
    return unsubscribe;
  }, [observeDeferredRetry, runtimeResourceKey, runtimeStore]);

  useEffect(() => {
    if (retryResourceKey.current !== runtimeResourceKey) {
      // A failure in one session/client scope must not delay another resource.
      retryResourceKey.current = runtimeResourceKey;
      errorCountRef.current = 0;
    }
    if (!enabled) return;
    const hasManualRefresh = refreshToken !== loadedRefreshToken;
    if (pauseLoad && !hasManualRefresh) {
      runtimeStore.pauseLoad(runtimeResourceKey);
      recordResourceHookDiagnostic({
        action: "stale-skip",
        diagnosticRecorder,
        detail: { reason: "pause-load" },
        resourceKey,
        revision: externalRevision,
      });
      return;
    }
    let cancelled = false;
    let completed = false;
    let started = false;


    const reportSettlement = (snapshot: ResourceRuntimeSnapshot<TData>) => {
      completed = true;
      if (hasManualRefresh) {
        setLoadedRefreshToken(refreshToken);
      }
      if (snapshot.status === "ready") {
        recordResourceHookDiagnostic({
          action: "set",
          diagnosticRecorder,
          detail: { status: snapshot.status },
          resourceKey,
          revision: snapshot.revision,
        });
      }
      if (snapshot.status === "error") {
        const error =
          snapshot.error ??
          new Error("Resource load failed without error detail");
        const failure = normalizeResourceLoadFailure(error);
        if (shouldNotifyResourceLoadFailure(notifyOnError, error)) {
          emitResourceLoadFailed({
            bus,
            error,
            resourceKey,
            revision: externalRevision,
          });
        }
        recordResourceHookDiagnostic({
          action: "miss",
          diagnosticRecorder,
          detail: {
            cause: failure.cause,
            errorName: failure.errorName,
            reason: "load-failed",
            status: failure.status,
          },
          resourceKey,
          revision: externalRevision,
          severity: "warning",
        });
        errorCountRef.current += 1;
      } else {
        errorCountRef.current = 0;
      }
    };

    const reportDeferredSettlement = () => {
      const next = runtimeStore.getSnapshot(runtimeResourceKey);
      if ((next.status !== "ready" && next.status !== "error") ||
          next.settledResourceKey !== runtimeResourceKey ||
          next.settledExternalRevision !== externalRevision) return;
      reportDeferredRetry.current = null;
      reportSettlement(next);
    };

    const snapshotAtEffect = runtimeStore.getSnapshot(runtimeResourceKey);
    const externalRevisionChanged =
      snapshotAtEffect.settledResourceKey === runtimeResourceKey &&
      snapshotAtEffect.settledExternalRevision !== externalRevision;
    if (externalRevisionChanged) {
      runtimeStore.cancelRetry(runtimeResourceKey);
    }

    // If the last attempt failed, wait before retrying to avoid
    // a hot render loop when the backend is unreachable.
    const delay = errorCountRef.current > 0 ? errorRetryDelayMs() : 0;
    const timeoutId = setTimeout(() => {
      started = true;
      const snapshotBeforeLoad = runtimeStore.getSnapshot(runtimeResourceKey);
      recordResourceHookDiagnostic({
        action: resourceSettledForRevision(
          snapshotBeforeLoad,
          runtimeResourceKey,
          externalRevision,
        )
          ? "hit"
          : "miss",
        diagnosticRecorder,
        detail: {
          abortStaleInflight,
          force: hasManualRefresh,
          minRefetchIntervalMs,
        },
        resourceKey,
        revision: externalRevision,
      });
      runtimeStore
        .ensureLoad({
          abortStaleInflight,
          externalRevision,
          force: hasManualRefresh,
          load: loadLatest,
          minRefetchIntervalMs,
          retryPolicy,
          resolveRevision: resolveRevisionLatest,
          resourceKey: runtimeResourceKey,
        })
        .then((snapshot) => {
          if (cancelled) return;
          if (retryPolicy?.keepLoadingWhileRetrying &&
              (snapshot.status === "loading" || snapshot.status === "stale") &&
              runtimeStore.hasPendingLoad(runtimeResourceKey)) {
            reportDeferredRetry.current = reportDeferredSettlement;
            reportDeferredSettlement();
            return;
          }
          reportSettlement(snapshot);
        });
    }, delay);

    return () => {
      cancelled = true;
      if (reportDeferredRetry.current === reportDeferredSettlement) {
        reportDeferredRetry.current = null;
      }
      clearTimeout(timeoutId);
      if (started && !completed) {
        recordResourceHookDiagnostic({
          action: "abort",
          diagnosticRecorder,
          detail: { reason: "effect-cleanup" },
          resourceKey,
          revision: externalRevision,
        });
      }
    };
  }, [
    abortStaleInflight,
    bus,
    diagnosticRecorder,
    enabled,
    errorCountRef,
    externalRevision,
    loadedRefreshToken,
    minRefetchIntervalMs,
    notifyOnError,
    pauseLoad,
    retryPolicy,
    refreshToken,
    resourceKey,
    runtimeResourceKey,
    runtimeStore,
    setLoadedRefreshToken,
  ]);
}

function shouldNotifyResourceLoadFailure(
  policy: ResourceErrorNotificationPolicy,
  error: unknown,
): boolean {
  return typeof policy === "function" ? policy(error) : policy;
}

function resolveResourceRetryPolicy(
  policy: ResourceRetryPolicy | null | undefined,
): ResourceRetryPolicy | undefined {
  if (policy === null) return undefined;
  return (
    policy ?? {
      // Large FEM resources can take longer than five seconds while native
      // preparation shares the backend. Keep a bounded loading state instead
      // of aborting a valid first response before the scene can be displayed.
      deadlineMs: 30_000,
      maxAttempts: 3,
      retryAfterMs: errorRetryDelayMs(),
      retryableReasonCodes: DEFAULT_RESOURCE_RETRYABLE_REASON_CODES,
    }
  );
}

function recordResourceHookDiagnostic({
  action,
  detail,
  diagnosticRecorder,
  resourceKey,
  revision,
  severity = "info",
}: {
  action: "abort" | "hit" | "miss" | "set" | "stale-skip";
  detail: Record<string, boolean | number | string | null>;
  diagnosticRecorder: KernelApi["diagnosticRecorder"];
  resourceKey: ResourceKey;
  revision: ResourceRevision | null;
  severity?: "info" | "warning";
}): void {
  diagnosticRecorder.record({
    byteLength: null,
    cacheAction: action,
    detail,
    droppedCount: 0,
    durationMs: null,
    id: "",
    kind: "resource-hook",
    lane: "resource-cache",
    name:
      action === "set"
        ? DIAGNOSTIC_EVENT_NAMES.resourceCacheSet
        : `resource-hook.${action}`,
    resourceKey,
    revision,
    severity,
    startTimeMs: null,
    timestampMs: Date.now(),
  });
}

function resourceSettledForRevision<TData>(
  snapshot: ResourceRuntimeSnapshot<TData>,
  resourceKey: ResourceKey,
  externalRevision: ResourceRevision | null,
): boolean {
  return (
    snapshot.status === "ready" &&
    snapshot.settledResourceKey === resourceKey &&
    (snapshot.settledExternalRevision === externalRevision ||
      snapshot.revision === externalRevision)
  );
}

function visibleResourceResult<TData>({
  enabled,
  externalRevision,
  manualRefreshPending,
  pauseLoad,
  refetch,
  resourceKey,
  state,
}: {
  enabled: boolean;
  externalRevision: ResourceRevision | null;
  manualRefreshPending: boolean;
  pauseLoad: boolean;
  refetch: () => void;
  resourceKey: ResourceKey;
  state: ResourceRuntimeSnapshot<TData>;
}): ResourceResult<TData> {
  if (!enabled) {
    return {
      data: null,
      error: null,
      refetch,
      revision: externalRevision,
      status: "idle",
    };
  }

  const visibleState = visibleResourceState({
    externalRevision,
    manualRefreshPending,
    pauseLoad,
    resourceKey,
    state,
  });

  return { ...visibleState, refetch };
}

function visibleResourceState<TData>({
  externalRevision,
  manualRefreshPending,
  pauseLoad,
  resourceKey,
  state,
}: {
  externalRevision: ResourceRevision | null;
  manualRefreshPending: boolean;
  pauseLoad: boolean;
  resourceKey: ResourceKey;
  state: ResourceRuntimeSnapshot<TData>;
}): ResourceState<TData> {
  if (resourceSettledForRevision(state, resourceKey, externalRevision)) {
    return state;
  }
  if (
    !manualRefreshPending &&
    state.status === "error" &&
    state.data === null &&
    state.settledResourceKey === resourceKey &&
    state.settledExternalRevision === externalRevision
  ) {
    return state;
  }
  if (pauseLoad && !manualRefreshPending) {
    if (state.status === "error") {
      return state;
    }
    const pausedRefreshError = state.data
      ? state.error ?? state.refreshError ?? null
      : null;
    return {
      ...state,
      error: null,
      refreshError: pausedRefreshError ?? undefined,
      revision: externalRevision,
      status: state.data ? "stale" : "idle",
    };
  }
  return markResourceLoading(state, externalRevision);
}

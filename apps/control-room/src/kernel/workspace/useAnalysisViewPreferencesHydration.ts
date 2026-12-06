"use client";

import { useCallback, useContext, useSyncExternalStore } from "react";

import { SESSIONS_PATH } from "../api/apiPaths";
import type { LiveStatusResource, SessionListResource } from "../api/apiTypes";
import { KernelContext } from "../KernelContext";
import type { KernelApi } from "../types";
import { sharedResourceRuntimeStore } from "../resources/ResourceRuntimeStore";
import { resourceRuntimeKeyForClientScope } from "../resources/resourceClientScope";
import {
  confirmedSessionResourceIdentity,
  sessionResourceIdentityFromStatus,
} from "../resources/sessionResourceIdentity";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import {
  ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY,
  createDefaultAnalysisViewPreferences,
  parseAnalysisViewPreferences,
  parseStoredAnalysisViewPreferences,
  serializeAnalysisViewPreferences,
  ANALYSIS_SUBVIEWS,
  type AnalysisSubview,
  type AnalysisDescriptorPreference,
  type AnalysisSurface,
  type AnalysisViewPreferencesV2,
} from "./analysisViewPreferences";

interface Snapshot { preferences: AnalysisViewPreferencesV2; isHydrated: boolean; }
interface ScopeStore {
  snapshot: Snapshot;
  hydrated: boolean;
  readonly listeners: Set<() => void>;
  readonly storageKey: string;
  readonly persistSelectedDatasetRef: boolean;
}

const SERVER: Snapshot = { isHydrated: false, preferences: createDefaultAnalysisViewPreferences() };
const DEFAULT_SCOPE_KEY = "__default__";
const UNSCOPED_SESSION_SUFFIX = "::__unscoped__";
const scopeStores = new Map<string, ScopeStore>();
const subscribeNoop = () => () => undefined;

function storage(): Storage | null {
  try { return typeof window === "undefined" ? null : window.localStorage; } catch { return null; }
}

function getScopeStore(scopeKey: string): ScopeStore {
  let store = scopeStores.get(scopeKey);
  if (!store) {
    const persistSelectedDatasetRef = !scopeKey.endsWith(UNSCOPED_SESSION_SUFFIX);
    store = {
      snapshot: SERVER,
      hydrated: false,
      listeners: new Set<() => void>(),
      storageKey:
        scopeKey === DEFAULT_SCOPE_KEY
          ? ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY
          : `${ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY}:${scopeKey}`,
      persistSelectedDatasetRef,
    };
    scopeStores.set(scopeKey, store);
  }
  return store;
}

function hydrateScope(store: ScopeStore): void {
  if (store.hydrated || typeof window === "undefined") return;
  store.hydrated = true;
  const local = storage();
  const scopedRaw = local?.getItem(store.storageKey) ?? null;
  if (scopedRaw !== null) {
    const parsed = parseStoredAnalysisViewPreferences(scopedRaw);
    store.snapshot = {
      isHydrated: true,
      preferences: store.persistSelectedDatasetRef
        ? parsed
        : { ...parsed, selectedDatasetRef: null },
    };
    return;
  }
  // When a session-scoped key has no stored entry yet, inherit display-only
  // defaults (activeSurface / subviews / display units) from the legacy base
  // key if present, while NEVER inheriting session-specific selectedDatasetRef.
  const legacyRaw =
    store.storageKey !== ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY
      ? (local?.getItem(ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY) ?? null)
      : null;
  const parsed = parseStoredAnalysisViewPreferences(legacyRaw);
  store.snapshot = {
    isHydrated: true,
    preferences: { ...parsed, selectedDatasetRef: null },
  };
}

function subscribeScope(scopeKey: string, listener: () => void): () => void {
  const store = getScopeStore(scopeKey);
  store.listeners.add(listener);
  hydrateScope(store);
  return () => {
    store.listeners.delete(listener);
  };
}

function getScopeSnapshot(scopeKey: string): Snapshot {
  const store = getScopeStore(scopeKey);
  return store.snapshot;
}

function updateScope(
  scopeKey: string,
  mutator: (current: AnalysisViewPreferencesV2) => AnalysisViewPreferencesV2,
): void {
  const store = getScopeStore(scopeKey);
  hydrateScope(store);
  const preferences = parseAnalysisViewPreferences(mutator(store.snapshot.preferences));
  store.snapshot = { isHydrated: store.hydrated, preferences };
  const serialized = serializeAnalysisViewPreferences(
    store.persistSelectedDatasetRef
      ? preferences
      : { ...preferences, selectedDatasetRef: null },
  );
  try { if (serialized) storage()?.setItem(store.storageKey, serialized); } catch { /* browser persistence is best effort */ }
  store.listeners.forEach((listener) => listener());
}

function normalizeExplicitSessionId(value: string | null | undefined): string | null {
  const trimmed = value?.trim();
  return trimmed && trimmed !== "current" ? trimmed : null;
}

function readConfirmedOrExplicitSessionId(
  api: KernelApi["api"] | null,
): string | null {
  if (!api) return null;
  const explicitSessionId =
    typeof api.getActiveSessionId === "function"
      ? normalizeExplicitSessionId(api.getActiveSessionId())
      : null;
  const resourceCacheScope =
    typeof api.resourceCacheScope === "string" && api.resourceCacheScope.trim()
      ? api.resourceCacheScope.trim()
      : null;
  if (resourceCacheScope) {
    const collection = sharedResourceRuntimeStore.getSnapshot<SessionListResource>(
      resourceRuntimeKeyForClientScope(SESSIONS_PATH, resourceCacheScope),
    ).data;
    const status = sharedResourceRuntimeStore.getSnapshot<LiveStatusResource>(
      resourceRuntimeKeyForClientScope(SESSION_STATUS_RESOURCE_KEY, resourceCacheScope),
    ).data;
    const confirmed = confirmedSessionResourceIdentity(
      sessionResourceIdentityFromStatus(status),
      collection,
      explicitSessionId,
    );
    if (confirmed?.sessionId) {
      return confirmed.sessionId;
    }
  }
  return explicitSessionId;
}

export function useAnalysisViewPreferencesHydration() {
  const kernel = useContext(KernelContext);
  const api = kernel?.api ?? null;
  const resolvedSessionId = useSyncExternalStore(
    useCallback(
      (listener: () => void) => {
        const unsubscribes: Array<() => void> = [];
        if (api && typeof api.subscribeActiveSessionId === "function") {
          unsubscribes.push(api.subscribeActiveSessionId(listener));
        }
        const resourceCacheScope =
          api && typeof api.resourceCacheScope === "string" && api.resourceCacheScope.trim()
            ? api.resourceCacheScope.trim()
            : null;
        if (resourceCacheScope) {
          unsubscribes.push(
            sharedResourceRuntimeStore.subscribe(
              resourceRuntimeKeyForClientScope(SESSIONS_PATH, resourceCacheScope),
              listener,
            ),
          );
          unsubscribes.push(
            sharedResourceRuntimeStore.subscribe(
              resourceRuntimeKeyForClientScope(SESSION_STATUS_RESOURCE_KEY, resourceCacheScope),
              listener,
            ),
          );
        }
        if (unsubscribes.length === 0) return subscribeNoop();
        return () => {
          for (const unsubscribe of unsubscribes) {
            unsubscribe();
          }
        };
      },
      [api],
    ),
    () => readConfirmedOrExplicitSessionId(api),
    () => null,
  );
  const apiBaseUrl = api && typeof api.getBaseUrl === "function" ? api.getBaseUrl() : null;
  const scopeKey = apiBaseUrl
    ? resolvedSessionId
      ? `${apiBaseUrl}::${resolvedSessionId}`
      : `${apiBaseUrl}${UNSCOPED_SESSION_SUFFIX}`
    : DEFAULT_SCOPE_KEY;

  const subscribe = useCallback(
    (listener: () => void) => subscribeScope(scopeKey, listener),
    [scopeKey],
  );
  const getSnapshot = useCallback(() => getScopeSnapshot(scopeKey), [scopeKey]);

  const state = useSyncExternalStore(subscribe, getSnapshot, () => SERVER);
  const setActiveSurface = useCallback(
    (activeSurface: AnalysisSurface) => updateScope(scopeKey, (preferences) => ({ ...preferences, activeSurface })),
    [scopeKey],
  );
  const setActiveSubview = useCallback(
    (surface: AnalysisSurface, activeSubview: AnalysisSubview) =>
      updateScope(scopeKey, (preferences) => (
        (ANALYSIS_SUBVIEWS[surface] as readonly AnalysisSubview[]).includes(activeSubview)
          ? { ...preferences, activeSubviews: { ...preferences.activeSubviews, [surface]: activeSubview } }
          : preferences
      )),
    [scopeKey],
  );
  const setSelectedDatasetRef = useCallback(
    (selectedDatasetRef: string | null) =>
      updateScope(scopeKey, (preferences) => ({ ...preferences, selectedDatasetRef })),
    [scopeKey],
  );
  const setDescriptorPreference = useCallback(
    (descriptorId: string, descriptor: AnalysisDescriptorPreference) =>
      updateScope(scopeKey, (preferences) => ({
        ...preferences,
        descriptorPreferences: { ...preferences.descriptorPreferences, [descriptorId]: descriptor },
      })),
    [scopeKey],
  );
  return { ...state, setActiveSubview, setActiveSurface, setDescriptorPreference, setSelectedDatasetRef };
}

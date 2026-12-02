"use client";

import { useCallback, useContext, useSyncExternalStore } from "react";

import { KernelContext } from "../KernelContext";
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
}

const SERVER: Snapshot = { isHydrated: false, preferences: createDefaultAnalysisViewPreferences() };
const DEFAULT_SCOPE_KEY = "__default__";
const scopeStores = new Map<string, ScopeStore>();
const subscribeNoop = () => () => undefined;

function storage(): Storage | null {
  try { return typeof window === "undefined" ? null : window.localStorage; } catch { return null; }
}

function getScopeStore(scopeKey: string): ScopeStore {
  let store = scopeStores.get(scopeKey);
  if (!store) {
    store = {
      snapshot: SERVER,
      hydrated: false,
      listeners: new Set<() => void>(),
      storageKey:
        scopeKey === DEFAULT_SCOPE_KEY
          ? ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY
          : `${ANALYSIS_VIEW_PREFERENCES_STORAGE_KEY}:${scopeKey}`,
    };
    scopeStores.set(scopeKey, store);
  }
  return store;
}

function hydrateScope(store: ScopeStore): void {
  if (store.hydrated || typeof window === "undefined") return;
  store.hydrated = true;
  const raw = storage()?.getItem(store.storageKey) ?? null;
  store.snapshot = {
    isHydrated: true,
    preferences: parseStoredAnalysisViewPreferences(raw),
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
  const serialized = serializeAnalysisViewPreferences(preferences);
  try { if (serialized) storage()?.setItem(store.storageKey, serialized); } catch { /* browser persistence is best effort */ }
  store.listeners.forEach((listener) => listener());
}

export function useAnalysisViewPreferencesHydration() {
  const kernel = useContext(KernelContext);
  const api = kernel?.api ?? null;
  const activeSessionId = useSyncExternalStore(
    useCallback(
      (listener) =>
        api && typeof api.subscribeActiveSessionId === "function"
          ? api.subscribeActiveSessionId(listener)
          : subscribeNoop(),
      [api],
    ),
    () => (api && typeof api.getActiveSessionId === "function" ? api.getActiveSessionId() : null),
    () => null,
  );
  const apiBaseUrl = api && typeof api.getBaseUrl === "function" ? api.getBaseUrl() : null;
  const scopeKey = apiBaseUrl ? `${apiBaseUrl}::${activeSessionId ?? "current"}` : DEFAULT_SCOPE_KEY;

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

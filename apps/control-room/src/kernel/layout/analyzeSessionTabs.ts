"use client";

import { useSyncExternalStore } from "react";

import {
  AnalysisContextStore,
  analysisContextStore,
  DEFAULT_ANALYSIS_CONTEXT_STATE,
  isStaleActiveStudySource,
  MAX_PINNED_COMPARE_SOURCES,
} from "../analysis/analysisContextStore";
import { normalizeControlRoomApiBase } from "../api/apiRuntimeTarget";
import type {
  AnalysisContextState,
  AnalysisSource,
} from "../analysis/analysisContextTypes";
import {
  analyzeShellState,
  type AnalyzeLeftDrawerView,
} from "./analyzeShellState";
import { homeView } from "./homeView";
import { instanceTabs } from "./instanceTabs";
import { workspaceViewGeneration } from "./localViewGeneration";
import { sessionPreviewSelection } from "./sessionPreviewSelection";

export type AnalyzeSessionTabMode =
  | "empty-session"
  | "standalone-folder"
  | "project-readonly";

export interface AnalyzeSessionTab {
  readonly id: string;
  readonly title: string;
  readonly customTitle: boolean;
  readonly mode: AnalyzeSessionTabMode;
  readonly analysisState: AnalysisContextState;
  readonly leftDrawerView: AnalyzeLeftDrawerView;
  readonly rightAnalyzeToolActive: boolean;
}

export interface AnalyzeSessionTabsSnapshot {
  readonly tabs: readonly AnalyzeSessionTab[];
  readonly activeTabId: string | null;
}

export interface OpenAnalyzeSessionTabInput {
  readonly title?: string;
  readonly mode?: AnalyzeSessionTabMode;
  readonly initialAnalysisState?: Partial<AnalysisContextState>;
  readonly leftDrawerView?: AnalyzeLeftDrawerView;
  readonly rightAnalyzeToolActive?: boolean;
  /** Optional saved-run metadata for legacy saved-run route compatibility. */
  readonly savedRun?: { readonly projectId: string; readonly runId: string } | null;
}

interface LiveSessionAnalysisBackup {
  readonly analysisState: AnalysisContextState;
  readonly leftDrawerView: AnalyzeLeftDrawerView;
  readonly rightAnalyzeToolActive: boolean;
  readonly activeViewportMainModuleId: string | null;
}

interface PersistedAnalyzeSessionTabs {
  readonly tabs: readonly AnalyzeSessionTab[];
}

export const ANALYZE_SESSION_TABS_STORAGE_KEY = "fullmag.analyze-session-tabs.v1";
export const MAX_ANALYZE_SESSION_TABS = 12;

type Listener = () => void;

const EMPTY_SNAPSHOT: AnalyzeSessionTabsSnapshot = {
  tabs: [],
  activeTabId: null,
};

export interface ReconcileAnalyzeTabsLiveScopeInput {
  readonly apiBaseUrl?: string | null;
  readonly sessionId?: string | null;
  readonly sessionScopeKey?: string | null;
  readonly confirmedNoSession?: boolean;
  readonly isRemote?: boolean;
}

const listeners = new Set<Listener>();
let snapshot: AnalyzeSessionTabsSnapshot = EMPTY_SNAPSHOT;
let restored = false;
let swapping = false;
let closedTabId: string | null = null;
let liveSessionBackup: LiveSessionAnalysisBackup | null = null;
let storeSyncUnsubscribe: (() => void) | null = null;
let viewportModuleReader: (() => string | null) | null = null;
let viewportModuleWriter: ((moduleId: string) => void) | null = null;
const lastKnownLiveScopeByBackend = new Map<
  string,
  {
    readonly apiBaseUrl: string | null;
    readonly sessionId: string | null;
    readonly sessionScopeKey: string | null;
    readonly confirmedNoSession: boolean;
  }
>();

function normalizeBackendKey(apiBaseUrl?: string | null): string {
  if (!apiBaseUrl) return "__default__";
  return normalizeControlRoomApiBase(apiBaseUrl) ?? apiBaseUrl.trim();
}

function sanitizeTabForKnownScopes(
  tab: AnalyzeSessionTab,
  allTabs: readonly AnalyzeSessionTab[],
  scopes: Iterable<{
    readonly apiBaseUrl?: string | null;
    readonly sessionId?: string | null;
    readonly sessionScopeKey?: string | null;
    readonly confirmedNoSession?: boolean;
  }>,
): { readonly tab: AnalyzeSessionTab; readonly changed: boolean; readonly detached: boolean } {
  let activeSourceStale = false;
  let nextPinned = tab.analysisState.pinnedCompareSources;
  let pinnedChanged = false;

  for (const scope of scopes) {
    const strictScope = { ...scope, requireExplicitScope: true };
    if (isStaleActiveStudySource(tab.analysisState.activeSource, strictScope)) {
      activeSourceStale = true;
    }
    const filtered = nextPinned.filter(
      (source) => !isStaleActiveStudySource(source, strictScope),
    );
    if (filtered.length !== nextPinned.length) {
      nextPinned = filtered;
      pinnedChanged = true;
    }
  }

  if (activeSourceStale) {
    return {
      changed: true,
      detached: true,
      tab: {
        ...tab,
        mode: "empty-session",
        title: tab.customTitle ? tab.title : defaultUntitledAnalyzeTitle(allTabs, tab.id),
        analysisState: cloneAnalysisState({
          ...DEFAULT_ANALYSIS_CONTEXT_STATE,
          pinnedCompareSources: nextPinned,
        }),
      },
    };
  }

  if (pinnedChanged) {
    return {
      changed: true,
      detached: false,
      tab: {
        ...tab,
        analysisState: cloneAnalysisState({
          ...tab.analysisState,
          pinnedCompareSources: nextPinned,
        }),
      },
    };
  }

  return { tab, changed: false, detached: false };
}

function cloneAnalysisState(state: AnalysisContextState): AnalysisContextState {
  return {
    ...DEFAULT_ANALYSIS_CONTEXT_STATE,
    ...state,
    pinnedCompareSources: [...state.pinnedCompareSources].slice(
      0,
      MAX_PINNED_COMPARE_SOURCES,
    ),
    activeRightToolIdByModule: { ...state.activeRightToolIdByModule },
    focus: state.focus ? { ...state.focus } : null,
  };
}

function buildInitialAnalysisState(
  patch?: Partial<AnalysisContextState>,
): AnalysisContextState {
  if (!patch) return cloneAnalysisState(DEFAULT_ANALYSIS_CONTEXT_STATE);
  return cloneAnalysisState({
    ...DEFAULT_ANALYSIS_CONTEXT_STATE,
    ...patch,
    pinnedCompareSources: patch.pinnedCompareSources ?? [],
    activeRightToolIdByModule: patch.activeRightToolIdByModule ?? {},
  });
}

function inferModeFromSource(
  source: AnalysisSource | null,
  fallback: AnalyzeSessionTabMode = "empty-session",
): AnalyzeSessionTabMode {
  if (!source) return fallback;
  if (source.kind === "standalone-file" || source.kind === "folder-batch") {
    return "standalone-folder";
  }
  if (source.kind === "saved-run") {
    return source.folderPath || source.workspaceItemId
      ? "standalone-folder"
      : "project-readonly";
  }
  return "standalone-folder";
}

function defaultUntitledAnalyzeTitle(
  existingTabs: readonly AnalyzeSessionTab[],
  excludeTabId?: string,
): string {
  const existingTitles = new Set(
    existingTabs
      .filter((tab) => tab.id !== excludeTabId)
      .map((tab) => tab.title),
  );
  if (!existingTitles.has("Analyze Studio")) return "Analyze Studio";
  let index = 2;
  while (existingTitles.has(`Analyze Studio ${index}`)) {
    index += 1;
  }
  return `Analyze Studio ${index}`;
}

function resolveTabTitle(
  source: AnalysisSource | null,
  existingTabs: readonly AnalyzeSessionTab[],
  explicitTitle?: string,
  excludeTabId?: string,
): { readonly title: string; readonly customTitle: boolean } {
  const trimmedExplicit = explicitTitle?.trim();
  if (trimmedExplicit) {
    return { title: trimmedExplicit, customTitle: true };
  }
  const sourceLabel = source?.label?.trim();
  if (sourceLabel) {
    return { title: sourceLabel, customTitle: false };
  }
  return {
    title: defaultUntitledAnalyzeTitle(existingTabs, excludeTabId),
    customTitle: false,
  };
}

function createAnalyzeTabId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return "analyze-" + Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function isValidPersistedTab(value: unknown): value is AnalyzeSessionTab {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Partial<AnalyzeSessionTab>;
  return (
    typeof candidate.id === "string" &&
    /^analyze-[a-z0-9-]+$/i.test(candidate.id) &&
    typeof candidate.title === "string" &&
    candidate.title.trim().length > 0 &&
    (candidate.mode === "empty-session" ||
      candidate.mode === "standalone-folder" ||
      candidate.mode === "project-readonly") &&
    Boolean(candidate.analysisState) &&
    typeof candidate.analysisState === "object"
  );
}

function readStoredTabs(): PersistedAnalyzeSessionTabs | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.sessionStorage.getItem(ANALYZE_SESSION_TABS_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<PersistedAnalyzeSessionTabs>;
    if (!parsed || !Array.isArray(parsed.tabs)) return null;
    const validTabs = parsed.tabs
      .filter(isValidPersistedTab)
      .slice(0, MAX_ANALYZE_SESSION_TABS)
      .map((tab) => ({
        ...tab,
        customTitle: Boolean(tab.customTitle),
        analysisState: buildInitialAnalysisState(tab.analysisState),
        leftDrawerView:
          tab.leftDrawerView === "explorer" ? "explorer" : "analyze-module",
        rightAnalyzeToolActive: Boolean(tab.rightAnalyzeToolActive),
      })) as AnalyzeSessionTab[];
    return { tabs: validTabs };
  } catch {
    return null;
  }
}

function writeStoredTabs(tabs: readonly AnalyzeSessionTab[]): void {
  if (typeof window === "undefined") return;
  try {
    if (tabs.length === 0) {
      window.sessionStorage.removeItem(ANALYZE_SESSION_TABS_STORAGE_KEY);
      return;
    }
    const payload: PersistedAnalyzeSessionTabs = { tabs };
    window.sessionStorage.setItem(
      ANALYZE_SESSION_TABS_STORAGE_KEY,
      JSON.stringify(payload),
    );
  } catch {
    // Storage is a convenience; in-memory tabs still work cleanly.
  }
}

function ensureRestored(): void {
  if (restored || typeof window === "undefined") return;
  restored = true;
  const stored = readStoredTabs();
  if (stored && stored.tabs.length > 0) {
    let restoredTabs = stored.tabs;
    let mutated = false;
    if (lastKnownLiveScopeByBackend.size > 0) {
      const sanitized = restoredTabs.map((tab) =>
        sanitizeTabForKnownScopes(tab, restoredTabs, lastKnownLiveScopeByBackend.values()),
      );
      if (sanitized.some((entry) => entry.changed)) {
        restoredTabs = sanitized.map((entry) => entry.tab);
        mutated = true;
      }
    }
    snapshot = { tabs: restoredTabs, activeTabId: null };
    if (mutated) {
      writeStoredTabs(restoredTabs);
    }
  }
}

function publish(next: AnalyzeSessionTabsSnapshot): void {
  if (
    next.activeTabId === snapshot.activeTabId &&
    next.tabs === snapshot.tabs
  ) {
    return;
  }
  const activeTabChanged = next.activeTabId !== snapshot.activeTabId;
  const tabsChanged = next.tabs !== snapshot.tabs;
  snapshot = next;
  if (activeTabChanged) {
    workspaceViewGeneration.bump();
  }
  if (tabsChanged) {
    writeStoredTabs(next.tabs);
  }
  for (const listener of listeners) {
    listener();
  }
}

let boundAnalysisContext: AnalysisContextStore = analysisContextStore;

function getAnalysisStore(): AnalysisContextStore {
  return boundAnalysisContext;
}

function ensureStoreSyncSubscribed(): void {
  if (storeSyncUnsubscribe) return;
  const syncFromLiveStores = () => {
    if (swapping || snapshot.activeTabId === null) return;
    const activeId = snapshot.activeTabId;
    const index = snapshot.tabs.findIndex((tab) => tab.id === activeId);
    if (index < 0) return;
    const currentTab = snapshot.tabs[index]!;
    const currentAnalysis = getAnalysisStore().get();
    const shell = analyzeShellState.getSnapshot();
    const nextMode = currentAnalysis.activeSource
      ? inferModeFromSource(currentAnalysis.activeSource, currentTab.mode)
      : "empty-session";
    const nextTitle = currentTab.customTitle
      ? currentTab.title
      : currentAnalysis.activeSource?.label?.trim() ||
        (currentTab.analysisState.activeSource
          ? defaultUntitledAnalyzeTitle(snapshot.tabs, currentTab.id)
          : currentTab.title);

    const updatedTab: AnalyzeSessionTab = {
      ...currentTab,
      title: nextTitle,
      mode: nextMode,
      analysisState: cloneAnalysisState(currentAnalysis),
      leftDrawerView: shell.leftDrawerView,
      rightAnalyzeToolActive: shell.rightAnalyzeToolActive,
    };

    const nextTabs = [...snapshot.tabs];
    nextTabs[index] = updatedTab;
    publish({ ...snapshot, tabs: nextTabs });
  };

  const unsubAnalysis = getAnalysisStore().subscribe(syncFromLiveStores);
  const unsubShell = analyzeShellState.subscribe(syncFromLiveStores);
  storeSyncUnsubscribe = () => {
    unsubAnalysis();
    unsubShell();
    storeSyncUnsubscribe = null;
  };
}

function captureCurrentActiveTab(): readonly AnalyzeSessionTab[] {
  if (snapshot.activeTabId === null) {
    const shell = analyzeShellState.getSnapshot();
    liveSessionBackup = {
      analysisState: cloneAnalysisState(getAnalysisStore().get()),
      leftDrawerView: shell.leftDrawerView,
      rightAnalyzeToolActive: shell.rightAnalyzeToolActive,
      activeViewportMainModuleId: viewportModuleReader?.() ?? null,
    };
    return snapshot.tabs;
  }

  const activeId = snapshot.activeTabId;
  const index = snapshot.tabs.findIndex((tab) => tab.id === activeId);
  if (index < 0) return snapshot.tabs;
  const currentTab = snapshot.tabs[index]!;
  const currentAnalysis = getAnalysisStore().get();
  const shell = analyzeShellState.getSnapshot();
  const nextTabs = [...snapshot.tabs];
  nextTabs[index] = {
    ...currentTab,
    analysisState: cloneAnalysisState(currentAnalysis),
    leftDrawerView: shell.leftDrawerView,
    rightAnalyzeToolActive: shell.rightAnalyzeToolActive,
  };
  return nextTabs;
}

function applyTabIntoStores(tab: AnalyzeSessionTab): void {
  swapping = true;
  try {
    getAnalysisStore().replaceState(tab.analysisState);
    analyzeShellState.setLeftDrawerView(tab.leftDrawerView);
    analyzeShellState.setRightAnalyzeToolActive(tab.rightAnalyzeToolActive);
    analyzeShellState.closeEmptySessionAnalyze();
  } finally {
    swapping = false;
  }
}

function restoreLiveSessionFromBackup(): void {
  swapping = true;
  try {
    if (liveSessionBackup) {
      getAnalysisStore().replaceState(liveSessionBackup.analysisState);
      analyzeShellState.setLeftDrawerView(liveSessionBackup.leftDrawerView);
      analyzeShellState.setRightAnalyzeToolActive(
        liveSessionBackup.rightAnalyzeToolActive,
      );
      if (liveSessionBackup.activeViewportMainModuleId) {
        viewportModuleWriter?.(liveSessionBackup.activeViewportMainModuleId);
      }
      analyzeShellState.setForcedAnalyzeByNonLiveMode(false);
      liveSessionBackup = null;
    } else {
      getAnalysisStore().reset();
      analyzeShellState.setLeftDrawerView("analyze-module");
      analyzeShellState.setRightAnalyzeToolActive(false);
    }
    analyzeShellState.closeEmptySessionAnalyze();
  } finally {
    swapping = false;
  }
}

/**
 * First-class independent Analyze Studio session tabs (each with its own
 * isolated `AnalysisContextState`, drawer state, URL `/analyze/<id>`, and
 * close lifecycle — completely separate from `Home` and any live simulation).
 */
export const analyzeSessionTabs = {
  getSnapshot: (): AnalyzeSessionTabsSnapshot => {
    ensureRestored();
    return snapshot;
  },

  getServerSnapshot: (): AnalyzeSessionTabsSnapshot => EMPTY_SNAPSHOT,

  getTab: (tabId: string | null): AnalyzeSessionTab | null => {
    if (!tabId) return null;
    ensureRestored();
    return snapshot.tabs.find((tab) => tab.id === tabId) ?? null;
  },

  /**
   * Registers optional viewport-tab read/write callbacks so switching from a
   * live simulation (`3D View`) to an Analyze tab and back restores `3D View`.
   */
  bindViewportRestore: (
    reader: (() => string | null) | null,
    writer: ((moduleId: string) => void) | null,
  ): (() => void) => {
    viewportModuleReader = reader;
    viewportModuleWriter = writer;
    return () => {
      if (viewportModuleReader === reader) viewportModuleReader = null;
      if (viewportModuleWriter === writer) viewportModuleWriter = null;
    };
  },

  /** Opens a new independent Analyze Studio tab and brings it to the front. */
  openNew: (input: OpenAnalyzeSessionTabInput = {}): AnalyzeSessionTab => {
    ensureRestored();
    ensureStoreSyncSubscribed();
    const preservedTabs = captureCurrentActiveTab();

    const analysisState = buildInitialAnalysisState(input.initialAnalysisState);
    const mode =
      input.mode ?? inferModeFromSource(analysisState.activeSource, "empty-session");
    const { title, customTitle } = resolveTabTitle(
      analysisState.activeSource,
      preservedTabs,
      input.title,
    );

    const id = createAnalyzeTabId();

    const newTab: AnalyzeSessionTab = {
      id,
      title,
      customTitle,
      mode,
      analysisState,
      leftDrawerView: input.leftDrawerView ?? "analyze-module",
      rightAnalyzeToolActive: input.rightAnalyzeToolActive ?? false,
    };

    const nextTabs = [...preservedTabs, newTab].slice(-MAX_ANALYZE_SESSION_TABS);
    applyTabIntoStores(newTab);
    instanceTabs.activate(null);
    sessionPreviewSelection.select(null);
    homeView.close();
    publish({ tabs: nextTabs, activeTabId: newTab.id });
    return newTab;
  },

  /** A pasted address creates an independent copy. Never evict another open tab. */
  importCopy: (tab: AnalyzeSessionTab): string | null => {
    ensureRestored();
    if (snapshot.tabs.length >= MAX_ANALYZE_SESSION_TABS) return null;
    const copy = {
      ...tab,
      id: createAnalyzeTabId(),
      // Derived payloads and their leases belong to the originating window.
      analysisState: buildInitialAnalysisState({
        ...tab.analysisState,
        activeDerivedDatasetId: null,
        parametricCubeDatasetId: null,
        focus: tab.analysisState.activeDerivedDatasetId ? null : tab.analysisState.focus,
      }),
    };
    const checked = sanitizeTabForKnownScopes(copy, snapshot.tabs, lastKnownLiveScopeByBackend.values());
    if (checked.detached) return null;
    publish({ ...snapshot, tabs: [...snapshot.tabs, checked.tab] });
    return checked.tab.id;
  },

  /** Brings an existing Analyze tab to the front, isolating its state from other tabs. */
  activate: (tabId: string): boolean => {
    ensureRestored();
    ensureStoreSyncSubscribed();
    const target = snapshot.tabs.find((tab) => tab.id === tabId);
    if (!target) return false;

    if (snapshot.activeTabId === tabId) {
      instanceTabs.activate(null);
      sessionPreviewSelection.select(null);
      homeView.close();
      return true;
    }

    const preservedTabs = captureCurrentActiveTab();
    let freshTarget =
      preservedTabs.find((tab) => tab.id === tabId) ?? target;
    let nextTabs = preservedTabs;
    if (lastKnownLiveScopeByBackend.size > 0) {
      const sanitized = sanitizeTabForKnownScopes(
        freshTarget,
        preservedTabs,
        lastKnownLiveScopeByBackend.values(),
      );
      if (sanitized.changed) {
        freshTarget = sanitized.tab;
        nextTabs = preservedTabs.map((tab) =>
          tab.id === freshTarget.id ? freshTarget : tab,
        );
      }
    }
    applyTabIntoStores(freshTarget);
    instanceTabs.activate(null);
    sessionPreviewSelection.select(null);
    homeView.close();
    publish({ tabs: nextTabs, activeTabId: freshTarget.id });
    return true;
  },

  /**
   * Leaves the active Analyze tab (e.g. switching to a live simulation tab)
   * without closing it, restoring the live simulation's own Analyze state.
   */
  deactivate: (): void => {
    ensureRestored();
    if (snapshot.activeTabId === null) return;
    const preservedTabs = captureCurrentActiveTab();
    restoreLiveSessionFromBackup();
    publish({ tabs: preservedTabs, activeTabId: null });
  },

  /** Closes an Analyze tab; activates an adjacent Analyze tab or restores the live/Home view. */
  close: (tabId: string): void => {
    ensureRestored();
    const index = snapshot.tabs.findIndex((tab) => tab.id === tabId);
    if (index < 0) return;

    const wasActive = snapshot.activeTabId === tabId;
    const baseTabs = wasActive ? captureCurrentActiveTab() : snapshot.tabs;
    const nextTabs = baseTabs.filter((tab) => tab.id !== tabId);

    if (!wasActive) {
      publish({ ...snapshot, tabs: nextTabs });
      return;
    }

    closedTabId = tabId;
    const fallbackTab = nextTabs[index] ?? nextTabs[index - 1] ?? null;
    if (fallbackTab) {
      applyTabIntoStores(fallbackTab);
      publish({ tabs: nextTabs, activeTabId: fallbackTab.id });
      return;
    }

    restoreLiveSessionFromBackup();
    homeView.close();
    publish({ tabs: nextTabs, activeTabId: null });
  },

  takeClosed: (): string | null => {
    const id = closedTabId;
    closedTabId = null;
    return id;
  },

  subscribe: (listener: Listener): (() => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },

  bindAnalysisContext: (store: AnalysisContextStore): (() => void) => {
    const wasSubscribed = storeSyncUnsubscribe !== null;
    if (wasSubscribed) {
      storeSyncUnsubscribe?.();
    }
    boundAnalysisContext = store;
    if (wasSubscribed) {
      ensureStoreSyncSubscribed();
    }
    if (snapshot.activeTabId !== null) {
      const activeTab = snapshot.tabs.find((tab) => tab.id === snapshot.activeTabId);
      if (activeTab) {
        applyTabIntoStores(activeTab);
      }
    }
    return () => {
      if (boundAnalysisContext !== store) return;
      const subscribed = storeSyncUnsubscribe !== null;
      if (subscribed) {
        storeSyncUnsubscribe?.();
      }
      boundAnalysisContext = analysisContextStore;
      if (subscribed) {
        ensureStoreSyncSubscribed();
      }
    };
  },

  /**
   * Reconciles all Analyze tabs (including tabs restored from `sessionStorage` and
   * the live-session backup) against a confirmed live session scope:
   * - Explicit non-live tabs (`saved-run` `project-readonly`, `standalone-file`,
   *   `folder-batch`) are preserved untouched.
   * - Stale `active-study` tabs whose embedded scope disagrees with the live session
   *   are detached to `empty-session` before analyzers can read them.
   */
  reconcileLiveSessionScope: (input: ReconcileAnalyzeTabsLiveScopeInput): boolean => {
    if (input.isRemote) return false;
    const scopeRecord = {
      apiBaseUrl: input.apiBaseUrl ?? null,
      sessionId: input.sessionId ?? null,
      sessionScopeKey: input.sessionScopeKey ?? null,
      confirmedNoSession: Boolean(input.confirmedNoSession),
    };
    lastKnownLiveScopeByBackend.set(normalizeBackendKey(scopeRecord.apiBaseUrl), scopeRecord);
    ensureRestored();

    if (
      liveSessionBackup &&
      isStaleActiveStudySource(liveSessionBackup.analysisState.activeSource, scopeRecord)
    ) {
      liveSessionBackup = {
        ...liveSessionBackup,
        analysisState: cloneAnalysisState({
          ...DEFAULT_ANALYSIS_CONTEXT_STATE,
          pinnedCompareSources: liveSessionBackup.analysisState.pinnedCompareSources.filter(
            (source) => !isStaleActiveStudySource(source, scopeRecord),
          ),
        }),
      };
    }

    let anyChanged = false;
    let activeUpdatedTab: AnalyzeSessionTab | null = null;
    const nextTabs = snapshot.tabs.map((tab) => {
      const result = sanitizeTabForKnownScopes(tab, snapshot.tabs, [scopeRecord]);
      if (result.changed) {
        anyChanged = true;
        if (tab.id === snapshot.activeTabId) {
          activeUpdatedTab = result.tab;
        }
      }
      return result.tab;
    });

    if (!anyChanged) {
      return false;
    }
    if (activeUpdatedTab) {
      applyTabIntoStores(activeUpdatedTab);
    }
    publish({ ...snapshot, tabs: nextTabs });
    return true;
  },

  resetForTests: (): void => {
    storeSyncUnsubscribe?.();
    storeSyncUnsubscribe = null;
    boundAnalysisContext = analysisContextStore;
    snapshot = EMPTY_SNAPSHOT;
    restored = false;
    swapping = false;
    closedTabId = null;
    liveSessionBackup = null;
    viewportModuleReader = null;
    viewportModuleWriter = null;
    lastKnownLiveScopeByBackend.clear();
    listeners.clear();
    if (typeof window !== "undefined") {
      try {
        window.sessionStorage.removeItem(ANALYZE_SESSION_TABS_STORAGE_KEY);
      } catch {
        // Ignore storage errors in synthetic test DOMs.
      }
    }
  },
};

export function useAnalyzeSessionTabs(): AnalyzeSessionTabsSnapshot {
  return useSyncExternalStore(
    analyzeSessionTabs.subscribe,
    analyzeSessionTabs.getSnapshot,
    analyzeSessionTabs.getServerSnapshot,
  );
}

export function useActiveAnalyzeSessionTab(): AnalyzeSessionTab | null {
  const { tabs, activeTabId } = useAnalyzeSessionTabs();
  if (!activeTabId) return null;
  return tabs.find((tab) => tab.id === activeTabId) ?? null;
}

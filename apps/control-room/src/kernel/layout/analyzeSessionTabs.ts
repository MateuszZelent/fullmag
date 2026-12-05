"use client";

import { useSyncExternalStore } from "react";

import {
  AnalysisContextStore,
  analysisContextStore,
  DEFAULT_ANALYSIS_CONTEXT_STATE,
  MAX_PINNED_COMPARE_SOURCES,
} from "../analysis/analysisContextStore";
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
  readonly nextOrdinal: number;
  readonly tabs: readonly AnalyzeSessionTab[];
}

export const ANALYZE_SESSION_TABS_STORAGE_KEY = "fullmag.analyze-session-tabs.v1";
export const MAX_ANALYZE_SESSION_TABS = 12;

type Listener = () => void;

const EMPTY_SNAPSHOT: AnalyzeSessionTabsSnapshot = {
  tabs: [],
  activeTabId: null,
};

const listeners = new Set<Listener>();
let snapshot: AnalyzeSessionTabsSnapshot = EMPTY_SNAPSHOT;
let nextOrdinal = 1;
let restored = false;
let swapping = false;
let closedTabId: string | null = null;
let liveSessionBackup: LiveSessionAnalysisBackup | null = null;
let storeSyncUnsubscribe: (() => void) | null = null;
let viewportModuleReader: (() => string | null) | null = null;
let viewportModuleWriter: ((moduleId: string) => void) | null = null;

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

function isValidPersistedTab(value: unknown): value is AnalyzeSessionTab {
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
    const highestOrdinal = validTabs.reduce((max, tab) => {
      const match = /^analyze-(\d+)$/.exec(tab.id);
      return match ? Math.max(max, Number(match[1])) : max;
    }, 0);
    const storedNext =
      typeof parsed.nextOrdinal === "number" && Number.isInteger(parsed.nextOrdinal)
        ? parsed.nextOrdinal
        : highestOrdinal + 1;
    return {
      nextOrdinal: Math.max(storedNext, highestOrdinal + 1, 1),
      tabs: validTabs,
    };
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
    const payload: PersistedAnalyzeSessionTabs = { nextOrdinal, tabs };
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
    nextOrdinal = stored.nextOrdinal;
    snapshot = { tabs: stored.tabs, activeTabId: null };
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

    const id = `analyze-${nextOrdinal}`;
    nextOrdinal += 1;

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
    const freshTarget =
      preservedTabs.find((tab) => tab.id === tabId) ?? target;
    applyTabIntoStores(freshTarget);
    instanceTabs.activate(null);
    sessionPreviewSelection.select(null);
    homeView.close();
    publish({ tabs: preservedTabs, activeTabId: freshTarget.id });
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

  resetForTests: (): void => {
    storeSyncUnsubscribe?.();
    storeSyncUnsubscribe = null;
    boundAnalysisContext = analysisContextStore;
    snapshot = EMPTY_SNAPSHOT;
    nextOrdinal = 1;
    restored = false;
    swapping = false;
    closedTabId = null;
    liveSessionBackup = null;
    viewportModuleReader = null;
    viewportModuleWriter = null;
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

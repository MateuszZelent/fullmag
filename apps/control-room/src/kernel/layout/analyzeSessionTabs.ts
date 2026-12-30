"use client";

import { useSyncExternalStore } from "react";

import {
  AnalysisContextStore,
  analysisContextStore,
  DEFAULT_ANALYSIS_CONTEXT_STATE,
  isStaleActiveStudySource,
  MAX_PINNED_COMPARE_SOURCES,
} from "../analysis/analysisContextStore";
import {
  type AnalyzeWorkspaceRuntimeState,
  AnalyzeWorkspaceStore,
  analyzeWorkspaceStore,
  DEFAULT_ANALYZE_WORKSPACE_STATE,
} from "../analysis/workspace/analyzeWorkspaceStore";
import type {
  AnalysisInstance,
  AnalyzeWorkspaceState,
} from "../analysis/workspace/analyzeWorkspaceTypes";
import { normalizeControlRoomApiBase } from "../api/apiRuntimeTarget";
import type {
  AnalysisContextState,
  AnalysisSource,
} from "../analysis/analysisContextTypes";
import {
  analyzeShellState,
  normalizeAnalyzeLeftDrawerView,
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
  readonly workspaceState: AnalyzeWorkspaceState;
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
  readonly initialWorkspaceState?: Partial<AnalyzeWorkspaceState>;
  readonly leftDrawerView?: AnalyzeLeftDrawerView;
  readonly rightAnalyzeToolActive?: boolean;
  /** Optional saved-run metadata for legacy saved-run route compatibility. */
  readonly savedRun?: { readonly projectId: string; readonly runId: string } | null;
}

// These values are scoped to a tab and intentionally excluded from sessionStorage.
type TabRuntime = Pick<AnalyzeWorkspaceRuntimeState,
  "sourceInspections" | "sidecarMeta" | "lastProductBySolverStageKey"
>;
const tabRuntime = new Map<string, TabRuntime>();

function captureTabRuntime(): TabRuntime {
  const { sourceInspections, sidecarMeta, lastProductBySolverStageKey } = getWorkspaceStore().get();
  return { sourceInspections, sidecarMeta, lastProductBySolverStageKey };
}

interface LiveSessionAnalysisBackup {
  readonly runtime: TabRuntime;
  readonly documentOwnerKey: string | null;
  readonly analysisState: AnalysisContextState;
  readonly workspaceState: AnalyzeWorkspaceState;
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

function cloneWorkspaceState(state?: Partial<AnalyzeWorkspaceState> | null): AnalyzeWorkspaceState {
  if (!state) {
    return {
      ...DEFAULT_ANALYZE_WORKSPACE_STATE,
      sources: [],
      sourceRevisions: {},
      folders: [],
      analyticalModels: [],
      instances: [],
      selection: { kind: "none" },
      searchQuery: "",
    };
  }
  return {
    sources: Array.isArray(state.sources) ? state.sources.map((s) => ({ ...s })) : [],
    sourceRevisions: state.sourceRevisions ? { ...state.sourceRevisions } : {},
    folders: Array.isArray(state.folders) ? state.folders.map((f) => ({ ...f })) : [],
    analyticalModels: Array.isArray(state.analyticalModels)
      ? state.analyticalModels.map((m) => ({
          ...m,
          enabledEffects: [...m.enabledEffects],
          draftParams: { ...m.draftParams },
          committedParams: m.committedParams ? { ...m.committedParams } : null,
          activeAttempt: null,
          samplingSpec: { ...m.samplingSpec },
          presentation: { ...m.presentation },
        }))
      : [],
    instances: Array.isArray(state.instances)
      ? state.instances.map((i) => ({
          ...i,
          inputBindings: i.inputBindings.map((b: AnalysisInstance["inputBindings"][number]) => ({ ...b })),
          targetScope: { ...i.targetScope },
          draftParams: { ...i.draftParams },
          committedParams: i.committedParams ? { ...i.committedParams } : null,
          activeAttempt: null,
          views: i.views.map((v: AnalysisInstance["views"][number]) => ({ ...v })),
          analyticalRefs: i.analyticalRefs.map((r: AnalysisInstance["analyticalRefs"][number]) => ({ ...r })),
          presentation: { ...i.presentation },
        }))
      : [],
    selection: state.selection ? { ...state.selection } : { kind: "none" },
    searchQuery: typeof state.searchQuery === "string" ? state.searchQuery : "",
  };
}

function buildInitialWorkspaceState(
  analysisState: AnalysisContextState,
  patch?: Partial<AnalyzeWorkspaceState>,
): AnalyzeWorkspaceState {
  const base = cloneWorkspaceState(patch);
  if (
    analysisState.activeSource &&
    !base.sources.some((s) => s.id === analysisState.activeSource!.id)
  ) {
    return {
      ...base,
      sources: [analysisState.activeSource, ...base.sources],
      selection:
        base.selection.kind === "none"
          ? { kind: "source", sourceId: analysisState.activeSource.id }
          : base.selection,
    };
  }
  return base;
}

function sanitizeWorkspaceForKnownScopes(
  workspaceState: AnalyzeWorkspaceState,
  scopes: Iterable<{
    readonly apiBaseUrl?: string | null;
    readonly sessionId?: string | null;
    readonly sessionScopeKey?: string | null;
    readonly confirmedNoSession?: boolean;
  }>,
): { readonly workspaceState: AnalyzeWorkspaceState; readonly changed: boolean } {
  const staleSourceIds = new Set<string>();
  for (const source of workspaceState.sources) {
    for (const scope of scopes) {
      if (isStaleActiveStudySource(source, { ...scope, requireExplicitScope: true })) {
        staleSourceIds.add(source.id);
        break;
      }
    }
  }
  if (staleSourceIds.size === 0) {
    return { workspaceState, changed: false };
  }
  const nextSources = workspaceState.sources.filter((s) => !staleSourceIds.has(s.id));
  const nextRevisions = { ...workspaceState.sourceRevisions };
  for (const id of staleSourceIds) {
    delete nextRevisions[id];
  }
  const nextSelection =
    (workspaceState.selection.kind === "source" ||
      workspaceState.selection.kind === "solver-result") &&
    staleSourceIds.has(workspaceState.selection.sourceId)
      ? ({ kind: "none" } as const)
      : workspaceState.selection;
  return {
    changed: true,
    workspaceState: {
      ...workspaceState,
      sources: nextSources,
      sourceRevisions: nextRevisions,
      selection: nextSelection,
    },
  };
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

  const sanitizedWorkspace = sanitizeWorkspaceForKnownScopes(tab.workspaceState, scopes);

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
        workspaceState: sanitizedWorkspace.workspaceState,
      },
    };
  }

  if (pinnedChanged || sanitizedWorkspace.changed) {
    return {
      changed: true,
      detached: false,
      tab: {
        ...tab,
        analysisState: cloneAnalysisState({
          ...tab.analysisState,
          pinnedCompareSources: nextPinned,
        }),
        workspaceState: sanitizedWorkspace.workspaceState,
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

// Only configuration survives a page reload. A tab switch within the same
// runtime keeps its payload leases and must not go through this path.
function restoreStoredWorkspace(workspace: AnalyzeWorkspaceState): AnalyzeWorkspaceState {
  function restore<T extends AnalysisInstance | AnalyzeWorkspaceState["analyticalModels"][number]>(item: T): T {
    if (item.status === "draft" || item.status === "failed") return item;
    return {
      ...item,
      activeAttempt: null,
      resultDatasetId: null,
      status: "stale",
      staleReason: item.staleReason ?? "Results are no longer in memory. Compute again to view them.",
    };
  }
  return {
    ...workspace,
    instances: workspace.instances.map(restore),
    analyticalModels: workspace.analyticalModels.map(restore),
  };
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
      .map((tab) => {
        const analysisState = buildInitialAnalysisState(tab.analysisState);
        return {
          ...tab,
          customTitle: Boolean(tab.customTitle),
          analysisState,
          workspaceState: restoreStoredWorkspace(buildInitialWorkspaceState(analysisState, tab.workspaceState)),
          leftDrawerView: normalizeAnalyzeLeftDrawerView(tab.leftDrawerView),
          rightAnalyzeToolActive: Boolean(tab.rightAnalyzeToolActive),
        };
      }) as AnalyzeSessionTab[];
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
let boundAnalyzeWorkspace: AnalyzeWorkspaceStore = analyzeWorkspaceStore;

function getAnalysisStore(): AnalysisContextStore {
  return boundAnalysisContext;
}

function getWorkspaceStore(): AnalyzeWorkspaceStore {
  return boundAnalyzeWorkspace;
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
    const currentWorkspace = getWorkspaceStore().getWorkspaceState();
    const shell = analyzeShellState.getSnapshot();
    const primarySource = currentAnalysis.activeSource ?? currentWorkspace.sources[0] ?? null;
    const nextMode = primarySource
      ? inferModeFromSource(primarySource, currentTab.mode)
      : "empty-session";
    const nextTitle = currentTab.customTitle
      ? currentTab.title
      : primarySource?.label?.trim() ||
        (currentTab.analysisState.activeSource
          ? defaultUntitledAnalyzeTitle(snapshot.tabs, currentTab.id)
          : currentTab.title);

    const updatedTab: AnalyzeSessionTab = {
      ...currentTab,
      title: nextTitle,
      mode: nextMode,
      analysisState: cloneAnalysisState(currentAnalysis),
      workspaceState: cloneWorkspaceState(currentWorkspace),
      leftDrawerView: shell.leftDrawerView,
      rightAnalyzeToolActive: shell.rightAnalyzeToolActive,
    };

    const nextTabs = [...snapshot.tabs];
    nextTabs[index] = updatedTab;
    publish({ ...snapshot, tabs: nextTabs });
  };

  const unsubAnalysis = getAnalysisStore().subscribe(syncFromLiveStores);
  const unsubWorkspace = getWorkspaceStore().subscribe(syncFromLiveStores);
  const unsubShell = analyzeShellState.subscribe(syncFromLiveStores);
  storeSyncUnsubscribe = () => {
    unsubAnalysis();
    unsubWorkspace();
    unsubShell();
    storeSyncUnsubscribe = null;
  };
}

function captureCurrentActiveTab(): readonly AnalyzeSessionTab[] {
  if (snapshot.activeTabId === null) {
    const documentOwnerKey = getWorkspaceStore().get().documentOwnerKey;
    // The kernel can outlive the tab manager during a reload. Only a live-owned
    // workspace may be restored when the user next opens the simulation.
    if (documentOwnerKey?.startsWith("analyze-tab:")) return snapshot.tabs;
    const shell = analyzeShellState.getSnapshot();
    liveSessionBackup = {
      runtime: captureTabRuntime(),
      documentOwnerKey,
      analysisState: cloneAnalysisState(getAnalysisStore().get()),
      workspaceState: cloneWorkspaceState(getWorkspaceStore().getWorkspaceState()),
      leftDrawerView: shell.leftDrawerView,
      rightAnalyzeToolActive: shell.rightAnalyzeToolActive,
      activeViewportMainModuleId: viewportModuleReader?.() ?? null,
    };
    return snapshot.tabs;
  }

  const activeId = snapshot.activeTabId;
  const index = snapshot.tabs.findIndex((tab) => tab.id === activeId);
  if (index < 0) return snapshot.tabs;
  tabRuntime.set(activeId, captureTabRuntime());
  const currentTab = snapshot.tabs[index]!;
  const currentAnalysis = getAnalysisStore().get();
  const currentWorkspace = getWorkspaceStore().getWorkspaceState();
  const shell = analyzeShellState.getSnapshot();
  const nextTabs = [...snapshot.tabs];
  nextTabs[index] = {
    ...currentTab,
    analysisState: cloneAnalysisState(currentAnalysis),
    workspaceState: cloneWorkspaceState(currentWorkspace),
    leftDrawerView: shell.leftDrawerView,
    rightAnalyzeToolActive: shell.rightAnalyzeToolActive,
  };
  return nextTabs;
}

function applyTabIntoStores(tab: AnalyzeSessionTab): void {
  swapping = true;
  try {
    getAnalysisStore().replaceState(tab.analysisState);
    getWorkspaceStore().replaceWorkspaceState(tab.workspaceState, {
      documentOwnerKey: `analyze-tab:${tab.id}`,
      ...tabRuntime.get(tab.id),
    });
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
      getWorkspaceStore().replaceWorkspaceState(liveSessionBackup.workspaceState, {
        documentOwnerKey: liveSessionBackup.documentOwnerKey,
        ...liveSessionBackup.runtime,
      });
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
      getWorkspaceStore().reset("live-session");
      analyzeShellState.setLeftDrawerView("analyze-tree");
      analyzeShellState.setRightAnalyzeToolActive(false);
    }
    analyzeShellState.closeEmptySessionAnalyze();
  } finally {
    swapping = false;
  }
}

/**
 * First-class independent Analyze Studio session tabs — each tab isolates its
 * own `AnalyzeWorkspaceState` (tree, instances, analytical models, selection),
 * `AnalysisContextState`, drawer state, URL `/analyze/<id>`, and close lifecycle
 * completely from `Home`, other tabs, and any live simulation (Spec 36 §5).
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
    const workspaceState = buildInitialWorkspaceState(
      analysisState,
      input.initialWorkspaceState,
    );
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
      workspaceState,
      leftDrawerView: normalizeAnalyzeLeftDrawerView(input.leftDrawerView ?? "analyze-tree"),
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
    const analysisState = buildInitialAnalysisState({
      ...tab.analysisState,
      activeDerivedDatasetId: null,
      parametricCubeDatasetId: null,
      focus: tab.analysisState.activeDerivedDatasetId ? null : tab.analysisState.focus,
    });
    const copy: AnalyzeSessionTab = {
      ...tab,
      id: createAnalyzeTabId(),
      // Derived payloads and their leases belong to the originating window.
      analysisState,
      workspaceState: buildInitialWorkspaceState(analysisState, tab.workspaceState),
      leftDrawerView: normalizeAnalyzeLeftDrawerView(tab.leftDrawerView),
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
    if (snapshot.activeTabId === null) {
      if (getWorkspaceStore().get().documentOwnerKey?.startsWith("analyze-tab:")) {
        restoreLiveSessionFromBackup();
      }
      return;
    }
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
    tabRuntime.delete(tabId);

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

  bindAnalyzeWorkspace: (store: AnalyzeWorkspaceStore): (() => void) => {
    const wasSubscribed = storeSyncUnsubscribe !== null;
    if (wasSubscribed) {
      storeSyncUnsubscribe?.();
    }
    boundAnalyzeWorkspace = store;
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
      if (boundAnalyzeWorkspace !== store) return;
      const subscribed = storeSyncUnsubscribe !== null;
      if (subscribed) {
        storeSyncUnsubscribe?.();
      }
      boundAnalyzeWorkspace = analyzeWorkspaceStore;
      if (subscribed) {
        ensureStoreSyncSubscribed();
      }
    };
  },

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

    if (liveSessionBackup) {
      const staleLive = isStaleActiveStudySource(
        liveSessionBackup.analysisState.activeSource,
        scopeRecord,
      );
      const sanitizedBackupWs = sanitizeWorkspaceForKnownScopes(
        liveSessionBackup.workspaceState,
        [scopeRecord],
      );
      if (staleLive || sanitizedBackupWs.changed) {
        liveSessionBackup = {
          ...liveSessionBackup,
          ...(staleLive
            ? {
                analysisState: cloneAnalysisState({
                  ...DEFAULT_ANALYSIS_CONTEXT_STATE,
                  pinnedCompareSources:
                    liveSessionBackup.analysisState.pinnedCompareSources.filter(
                      (source) => !isStaleActiveStudySource(source, scopeRecord),
                    ),
                }),
              }
            : {}),
          workspaceState: sanitizedBackupWs.workspaceState,
        };
      }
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
    boundAnalyzeWorkspace = analyzeWorkspaceStore;
    snapshot = EMPTY_SNAPSHOT;
    restored = false;
    swapping = false;
    closedTabId = null;
    liveSessionBackup = null;
    viewportModuleReader = null;
    viewportModuleWriter = null;
    tabRuntime.clear();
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

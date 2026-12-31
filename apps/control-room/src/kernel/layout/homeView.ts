import { useSyncExternalStore } from "react";

import { normalizeHomePage } from "./homePages";
import { workspaceViewGeneration } from "./localViewGeneration";

/**
 * Canonical sections of the `/home` workspace hub. Stored here in the layout
 * kernel so `tabRoutes`, `TabRouteSync`, `InstanceTabStrip` and `StartScreen`
 * share one route state without crossing the kernel -> module boundary.
 */
export const HOME_SECTIONS = [
  "home",
  "templates",
  "import",
  "analyze",
  "microlab",
  "learn",
  "docs",
  "settings",
  "about",
] as const;

export type HomeSection = (typeof HOME_SECTIONS)[number];

export function isHomeSection(value: string): value is HomeSection {
  return (HOME_SECTIONS as readonly string[]).includes(value);
}

export const HOME_SECTION_LABELS: Readonly<Record<HomeSection, string>> = {
  home: "Overview",
  templates: "Templates",
  import: "Import",
  analyze: "Analyze Studio",
  microlab: "MicroLab",
  learn: "Learn",
  docs: "Docs",
  settings: "Settings",
  about: "About",
};

/**
 * Whether the start screen is laid over an open workspace, together with its
 * active `/home/<section>` route state. It is a view, not a document reload:
 * the workspace beneath stays mounted, so its viewport, drafts and undo history
 * survive a visit to Home, and unmounting `StartScreen` across shell transitions
 * (`HomeShell` -> `HomeOverlay`) never resets the active section.
 */
type Listener = () => void;
type DocsListener = (page: string) => void;

export type HomeViewTransitionSource = "user" | "system";

export interface HomeViewTransitionOptions {
  readonly source?: HomeViewTransitionSource;
}

export interface HomeViewSnapshot {
  readonly open: boolean;
  readonly section: HomeSection;
  /** Explicit Settings or About selection. A bare section shows its first page. */
  readonly page: string | null;
  readonly docPage: string | null;
}

const SERVER_SNAPSHOT: HomeViewSnapshot = {
  open: false,
  section: "home",
  page: null,
  docPage: null,
};

const listeners = new Set<Listener>();
const permanentListeners = new Set<Listener>();
const docsListeners = new Set<DocsListener>();
let open = false;
let section: HomeSection = "home";
let docPage: string | null = null;
let snapshot: HomeViewSnapshot = SERVER_SNAPSHOT;

function normalizeDocPage(raw: string | null | undefined): string | null {
  const trimmed = raw?.trim() ?? "";
  if (!trimmed || trimmed === "index.html") {
    return null;
  }
  return trimmed;
}

function notifyAll(): void {
  for (const listener of permanentListeners) listener();
  for (const listener of listeners) listener();
}

function updateSnapshot(
  next: {
    readonly open?: boolean;
    readonly section?: HomeSection;
    readonly page?: string | null;
    readonly docPage?: string | null;
  },
  options?: { readonly bumpGeneration?: boolean },
): void {
  const nextOpen = next.open ?? open;
  const nextSection = next.section ?? section;
  const nextDocPage =
    next.docPage !== undefined
      ? nextSection === "docs"
        ? normalizeDocPage(next.docPage)
        : null
      : nextSection === "docs"
        ? docPage
        : null;

  const openChanged = nextOpen !== open;
  const sectionChanged = nextSection !== section;
  const nextPage = next.page !== undefined
    ? normalizeHomePage(nextSection, next.page)
    : sectionChanged ? null : snapshot.page;
  const docPageChanged = nextDocPage !== docPage;
  if (!openChanged && !sectionChanged && !docPageChanged && nextPage === snapshot.page) return;

  open = nextOpen;
  section = nextSection;
  docPage = nextDocPage;
  snapshot = { open, section, page: nextPage, docPage };

  if (options?.bumpGeneration && (openChanged || sectionChanged)) {
    workspaceViewGeneration.bump();
  }
  notifyAll();
}

let restoredAnalysisSession: string | null = null;
/** Sessions left open by a close made from Home; showing one keeps Home. */
let remainingSessions: ReadonlySet<string> | null = null;

export const homeView = {
  restoreAnalysis: (sessionId: string): void => {
    restoredAnalysisSession = sessionId;
    updateSnapshot({ open: true, section: "analyze" });
  },
  isOpen: (): boolean => open,
  getSection: (): HomeSection => section,
  setSection: (nextSection: HomeSection, page?: string | null): void => {
    updateSnapshot({ section: nextSection, page });
  },
  setPage: (page: string | null): void => {
    updateSnapshot({ page });
  },
  getDocPage: (): string | null => docPage,
  setDocPage: (nextDocPage: string | null): void => {
    updateSnapshot({ docPage: nextDocPage });
  },
  getSnapshot: (): HomeViewSnapshot => snapshot,
  getServerSnapshot: (): HomeViewSnapshot => SERVER_SNAPSHOT,
  open: (nextSection?: HomeSection, nextDocPage?: string | null): void => {
    updateSnapshot(
      {
        open: true,
        ...(nextSection !== undefined ? { section: nextSection } : {}),
        ...(nextDocPage !== undefined ? { docPage: nextDocPage } : {}),
      },
      { bumpGeneration: true },
    );
  },
  openDocs: (page = "index.html"): void => {
    updateSnapshot(
      {
        open: true,
        section: "docs",
        docPage: page,
      },
      { bumpGeneration: true },
    );
    for (const listener of docsListeners) listener(page);
  },
  close: (options?: HomeViewTransitionOptions): void => {
    const source = options?.source ?? "user";
    if (source === "user") {
      restoredAnalysisSession = null;
      remainingSessions = null;
    }
    updateSnapshot({ open: false }, { bumpGeneration: source === "user" });
  },
  /**
   * A session is being closed from Home, so the person stays there. The shell
   * moves on to a remaining session or to none; only a new session ends Home.
   */
  keepOpenAfterSessionClose: (remainingSessionIds: readonly string[]): void => {
    if (open) remainingSessions = new Set(remainingSessionIds);
  },
  /**
   * Automatic shell reconciliation when a live session activates or replaces
   * the current workspace scope. Closes Home without bumping the explicit
   * user-navigation generation so an import started from Home can finish
   * restoring its `ui_state`.
   */
  closeForActiveSession: (sessionId?: string): void => {
    if (restoredAnalysisSession && sessionId === restoredAnalysisSession && section === "analyze") {
      restoredAnalysisSession = null;
      updateSnapshot({ open: true });
      return;
    }
    if (open && remainingSessions && (!sessionId || remainingSessions.has(sessionId))) return;
    if (sessionId) {
      restoredAnalysisSession = null;
      remainingSessions = null;
    }
    updateSnapshot({ open: false }, { bumpGeneration: false });
  },
  toggle: (): void => {
    updateSnapshot({ open: !open }, { bumpGeneration: true });
  },
  subscribe: (listener: Listener): (() => void) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },
  /**
   * Module-singleton subscription that survives `resetForTests()` so stores
   * registered at module initialization stay synchronized across test cases.
   */
  subscribePermanent: (listener: Listener): (() => void) => {
    permanentListeners.add(listener);
    return () => permanentListeners.delete(listener);
  },
  subscribeDocs: (listener: DocsListener): (() => void) => {
    docsListeners.add(listener);
    return () => docsListeners.delete(listener);
  },
  resetForTests: (): void => {
    restoredAnalysisSession = null;
    remainingSessions = null;
    open = false;
    section = "home";
    docPage = null;
    snapshot = SERVER_SNAPSHOT;
    listeners.clear();
    for (const listener of permanentListeners) listener();
  },
};

export function useHomeViewOpen(): boolean {
  return useSyncExternalStore(homeView.subscribe, homeView.isOpen, () => false);
}

export function useHomeViewSnapshot(): HomeViewSnapshot {
  return useSyncExternalStore(
    homeView.subscribe,
    homeView.getSnapshot,
    homeView.getServerSnapshot,
  );
}

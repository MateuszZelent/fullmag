import { useSyncExternalStore } from "react";

import { workspaceViewGeneration } from "./localViewGeneration";

/**
 * Whether the start screen is laid over an open workspace. It is a view, not a
 * navigation: the workspace beneath stays mounted, so its viewport, drafts and
 * undo history survive a visit to Home.
 */
type Listener = () => void;
type DocsListener = (page: string) => void;

export type HomeViewTransitionSource = "user" | "system";

export interface HomeViewTransitionOptions {
  readonly source?: HomeViewTransitionSource;
}

const listeners = new Set<Listener>();
const docsListeners = new Set<DocsListener>();
let open = false;
let snapshot: { readonly open: boolean } = { open: false };

function publish(next: boolean, source: HomeViewTransitionSource = "user"): void {
  if (open === next) return;
  open = next;
  snapshot = { open };
  if (source === "user") {
    workspaceViewGeneration.bump();
  }
  for (const listener of listeners) listener();
}

export const homeView = {
  isOpen: (): boolean => open,
  getSnapshot: (): { readonly open: boolean } => snapshot,
  open: (): void => publish(true, "user"),
  openDocs: (page = "index.html"): void => {
    for (const listener of docsListeners) listener(page);
    publish(true, "user");
  },
  close: (options?: HomeViewTransitionOptions): void =>
    publish(false, options?.source ?? "user"),
  /**
   * Automatic shell reconciliation when a live session activates or replaces
   * the current workspace scope. Closes Home without bumping the explicit
   * user-navigation generation so an import started from Home can finish
   * restoring its `ui_state`.
   */
  closeForActiveSession: (): void => publish(false, "system"),
  toggle: (): void => publish(!open, "user"),
  subscribe: (listener: Listener): (() => void) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },
  subscribeDocs: (listener: DocsListener): (() => void) => {
    docsListeners.add(listener);
    return () => docsListeners.delete(listener);
  },
  resetForTests: (): void => {
    open = false;
    snapshot = { open: false };
    listeners.clear();
  },
};

export function useHomeViewOpen(): boolean {
  return useSyncExternalStore(homeView.subscribe, homeView.isOpen, () => false);
}

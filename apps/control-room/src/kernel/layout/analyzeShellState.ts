"use client";

import { useSyncExternalStore } from "react";

/**
 * Canonical left-drawer modes while `Analyze` is active (Spec 36 §2):
 * - `"analyze-tree"`: `Analyze Tree` (Data Sources, Analytical Models, Analyses)
 * - `"analyze-catalog"`: `＋ Add Analysis` catalog (Modules, Templates, Analytical Models)
 * - `"explorer"`: global Workspace Explorer (`Model`, `Jobs`, `Diagnostics`, `Errors`)
 */
export type AnalyzeLeftDrawerView = "analyze-tree" | "analyze-catalog" | "explorer";

export function normalizeAnalyzeLeftDrawerView(value: unknown): AnalyzeLeftDrawerView {
  if (value === "explorer") return "explorer";
  if (value === "analyze-catalog") return "analyze-catalog";
  // Legacy `"analyze-module"` or unknown values normalize cleanly to `"analyze-tree"`.
  return "analyze-tree";
}

export type AnalyticalLibraryDialogIntent =
  | "browse"
  | "add-project-model"
  | "create-study"
  | "attach-reference";

export interface AnalyticalLibraryDialogState {
  readonly open: boolean;
  readonly initialSourceTab: "builtin" | "my-models";
  readonly intent: AnalyticalLibraryDialogIntent;
  readonly hostInstanceId: string | null;
  readonly initialModelId: string | null;
}

export const CLOSED_ANALYTICAL_LIBRARY_DIALOG: AnalyticalLibraryDialogState = Object.freeze({
  open: false,
  initialSourceTab: "builtin",
  intent: "browse",
  hostInstanceId: null,
  initialModelId: null,
});

export interface AnalyzeShellUiState {
  /** User explicitly entered empty-session Analyze Studio from Start without a live session. */
  readonly emptySessionAnalyzeActive: boolean;
  /** While Analyze is active, left drawer shows Analyze Tree, Add Analysis catalog, or global Explorer. */
  readonly leftDrawerView: AnalyzeLeftDrawerView;
  /** While Analyze is active, right drawer shows either Selection (false) or Analyze Inspector / tool (true). */
  readonly rightAnalyzeToolActive: boolean;
  /** True when a non-live shell mode forced Analyze Studio in layout so returning to a live session restores 3D View. */
  readonly forcedAnalyzeByNonLiveMode: boolean;
  /** Shared wide 7-tab Analytical Model Library modal picker across all Analyze entrypoints. */
  readonly analyticalLibraryDialog: AnalyticalLibraryDialogState;
}

const INITIAL_STATE: AnalyzeShellUiState = {
  emptySessionAnalyzeActive: false,
  leftDrawerView: "analyze-tree",
  rightAnalyzeToolActive: false,
  forcedAnalyzeByNonLiveMode: false,
  analyticalLibraryDialog: CLOSED_ANALYTICAL_LIBRARY_DIALOG,
};

let snapshot: AnalyzeShellUiState = INITIAL_STATE;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) {
    listener();
  }
}

function patch(next: Partial<AnalyzeShellUiState>): void {
  const merged: AnalyzeShellUiState = { ...snapshot, ...next };
  if (
    merged.emptySessionAnalyzeActive === snapshot.emptySessionAnalyzeActive &&
    merged.leftDrawerView === snapshot.leftDrawerView &&
    merged.rightAnalyzeToolActive === snapshot.rightAnalyzeToolActive &&
    merged.forcedAnalyzeByNonLiveMode === snapshot.forcedAnalyzeByNonLiveMode &&
    merged.analyticalLibraryDialog === snapshot.analyticalLibraryDialog
  ) {
    return;
  }
  snapshot = merged;
  notify();
}

export const analyzeShellState = {
  getSnapshot: (): AnalyzeShellUiState => snapshot,
  getServerSnapshot: (): AnalyzeShellUiState => INITIAL_STATE,
  subscribe: (listener: () => void): (() => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  openEmptySessionAnalyze: (): void => {
    patch({
      emptySessionAnalyzeActive: true,
      leftDrawerView: "analyze-tree",
    });
  },
  closeEmptySessionAnalyze: (): void => {
    patch({ emptySessionAnalyzeActive: false });
  },
  setLeftDrawerView: (leftDrawerView: AnalyzeLeftDrawerView): void => {
    patch({ leftDrawerView: normalizeAnalyzeLeftDrawerView(leftDrawerView) });
  },
  setRightAnalyzeToolActive: (rightAnalyzeToolActive: boolean): void => {
    patch({ rightAnalyzeToolActive });
  },
  setForcedAnalyzeByNonLiveMode: (forcedAnalyzeByNonLiveMode: boolean): void => {
    patch({ forcedAnalyzeByNonLiveMode });
  },
  openAnalyticalLibraryDialog: (
    options: Partial<Omit<AnalyticalLibraryDialogState, "open">> = {},
  ): void => {
    patch({
      analyticalLibraryDialog: {
        open: true,
        initialSourceTab: options.initialSourceTab ?? "builtin",
        intent: options.intent ?? "browse",
        hostInstanceId: options.hostInstanceId ?? null,
        initialModelId: options.initialModelId ?? null,
      },
    });
  },
  closeAnalyticalLibraryDialog: (): void => {
    if (!snapshot.analyticalLibraryDialog.open) return;
    patch({ analyticalLibraryDialog: CLOSED_ANALYTICAL_LIBRARY_DIALOG });
  },
  resetForTests: (): void => {
    snapshot = INITIAL_STATE;
    notify();
  },
};

export function useAnalyzeShellState<T>(
  selector: (state: AnalyzeShellUiState) => T,
): T {
  return useSyncExternalStore(
    analyzeShellState.subscribe,
    () => selector(analyzeShellState.getSnapshot()),
    () => selector(analyzeShellState.getServerSnapshot()),
  );
}

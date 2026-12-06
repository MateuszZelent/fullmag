"use client";

import { useSyncExternalStore } from "react";

export type AnalyzeLeftDrawerView = "analyze-module" | "explorer";

export interface AnalyzeShellUiState {
  /** User explicitly entered empty-session Analyze Studio from Start without a live session. */
  readonly emptySessionAnalyzeActive: boolean;
  /** While Analyze is active, left drawer shows either active plugin LeftPanel or ExplorerModule. */
  readonly leftDrawerView: AnalyzeLeftDrawerView;
  /** While Analyze is active, right drawer shows either Selection (false) or active plugin RightToolPanel (true). */
  readonly rightAnalyzeToolActive: boolean;
  /** True when a non-live shell mode forced Analyze Studio in layout so returning to a live session restores 3D View. */
  readonly forcedAnalyzeByNonLiveMode: boolean;
}

const INITIAL_STATE: AnalyzeShellUiState = {
  emptySessionAnalyzeActive: false,
  leftDrawerView: "analyze-module",
  rightAnalyzeToolActive: false,
  forcedAnalyzeByNonLiveMode: false,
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
    merged.forcedAnalyzeByNonLiveMode === snapshot.forcedAnalyzeByNonLiveMode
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
      leftDrawerView: "analyze-module",
    });
  },
  closeEmptySessionAnalyze: (): void => {
    patch({ emptySessionAnalyzeActive: false });
  },
  setLeftDrawerView: (leftDrawerView: AnalyzeLeftDrawerView): void => {
    patch({ leftDrawerView });
  },
  setRightAnalyzeToolActive: (rightAnalyzeToolActive: boolean): void => {
    patch({ rightAnalyzeToolActive });
  },
  setForcedAnalyzeByNonLiveMode: (forcedAnalyzeByNonLiveMode: boolean): void => {
    patch({ forcedAnalyzeByNonLiveMode });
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

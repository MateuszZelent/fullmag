"use client";

import { useAnalyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";

import {
  getHysteresisViewStoreForTab,
  type HysteresisViewStore,
} from "../hysteresisAnalysisModel";

/**
 * Resolves the per-tab `HysteresisViewStore` for the currently active Analyze
 * session tab, or returns an explicit `overrideStore` when injected in tests.
 */
export function useActiveHysteresisViewStore(
  overrideStore?: HysteresisViewStore,
): HysteresisViewStore {
  const { activeTabId } = useAnalyzeSessionTabs();
  return overrideStore ?? getHysteresisViewStoreForTab(activeTabId);
}

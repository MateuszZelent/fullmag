"use client";

import { useContext, useEffect } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  ANALYSIS_SESSIONLESS_RUNS_BASE_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
} from "@/kernel/api/apiPaths";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import { useAnalysisContextStore } from "./analysisContextStore";
import type { AnalyzeModuleId } from "./analysisContextTypes";
import { analysisRunCatalogStore, type AnalysisRunCatalogStore } from "./analysisRunCatalogStore";

/** Keeps run catalog publication tracking independent of the visible dock panels. */
export function useAnalysisRunCatalogSync(
  moduleId: AnalyzeModuleId,
  catalogStore: AnalysisRunCatalogStore = analysisRunCatalogStore,
  enabled = true,
): void {
  const kernel = useContext(KernelContext);
  const api = kernel?.api;
  const resources = kernel?.resources;
  const contextStore = useAnalysisContextStore();

  useEffect(() => {
    if (!enabled || !api || typeof api.getBaseUrl !== "function") return;
    let active = true;
    let refreshController: AbortController | null = null;
    let queued = false;

    const refresh = () => {
      if (!active) return;
      if (refreshController) {
        queued = true;
        return;
      }
      const controller = new AbortController();
      refreshController = controller;
      queued = false;
      void catalogStore.refresh(api, { signal: controller.signal, contextStore, moduleId })
        .catch(() => undefined)
        .finally(() => {
          refreshController = null;
          if (queued) refresh();
        });
    };

    const unsubscribe = [api.subscribeSessionScope?.(refresh)];
    if (resources && typeof resources.subscribe === "function") {
      unsubscribe.push(
        resources.subscribe(ANALYSIS_SESSIONLESS_RUNS_BASE_PATH, refresh),
        resources.subscribe(SESSION_STATUS_RESOURCE_KEY, refresh),
        resources.subscribe(SIMULATION_STAGES_EXECUTION_PATH, refresh),
      );
    }
    if (!catalogStore.get().loaded) refresh();

    return () => {
      active = false;
      refreshController?.abort();
      for (const stop of unsubscribe) stop?.();
    };
  }, [api, catalogStore, contextStore, enabled, moduleId, resources]);
}

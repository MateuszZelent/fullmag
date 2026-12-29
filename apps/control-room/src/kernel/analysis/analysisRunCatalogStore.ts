"use client";

import { useSyncExternalStore } from "react";

import {
  deleteAnalysisRun,
  listAnalysisRuns,
  type AnalysisRunCatalogItem,
  type ControlRoomApiTargetLike,
  type DeletedAnalysisRunResponse,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type { AnalysisContextStore } from "./analysisContextStore";
import type {
  AnalysisSource,
  AnalyzeModuleId,
  ActiveStudyAnalysisSource,
  SavedRunAnalysisSource,
} from "./analysisContextTypes";

export interface AnalysisRunCatalogState {
  readonly runs: readonly AnalysisRunCatalogItem[];
  readonly activeSessionRunId: string | null;
  readonly activeSessionId: string | null;
  readonly loading: boolean;
  readonly loaded: boolean;
  readonly error: string | null;
  readonly deletingRunId: string | null;
  readonly lastDeletedSummary: DeletedAnalysisRunResponse | null;
  readonly revision: number;
  readonly baseUrl: string | null;
}

const INITIAL_STATE: AnalysisRunCatalogState = {
  runs: [],
  activeSessionRunId: null,
  activeSessionId: null,
  loading: false,
  loaded: false,
  error: null,
  deletingRunId: null,
  lastDeletedSummary: null,
  revision: 0,
  baseUrl: null,
};

type Listener = () => void;

export function getModuleRunLabelPrefix(moduleId: AnalyzeModuleId): string {
  switch (moduleId) {
    case "analysis.dispersion":
      return "Dispersion";
    case "analysis.eigensolve":
      return "Eigensolve";
    case "analysis.resonance":
      return "FMR";
    case "analysis.hysteresis":
      return "Hysteresis";
    case "analysis.time-tables":
      return "Table Run";
    case "analysis.magnetic-textures":
      return "Textures";
    case "analysis.postprocess":
      return "Postprocess";
    default:
      return "Run";
  }
}

export function isRunCompatibleWithModule(
  run: AnalysisRunCatalogItem,
  moduleId: AnalyzeModuleId,
): boolean {
  switch (moduleId) {
    case "analysis.dispersion":
      return run.capabilities.has_fourier_spectrum || run.capabilities.has_eigenmodes;
    case "analysis.eigensolve":
      return run.capabilities.has_eigenmodes || run.capabilities.has_fourier_spectrum;
    case "analysis.resonance":
      return run.capabilities.has_response || run.capabilities.has_eigenmodes;
    case "analysis.hysteresis":
      return run.capabilities.has_hysteresis;
    case "analysis.time-tables":
      return run.capabilities.has_tables;
    case "analysis.magnetic-textures":
      return (
        run.capabilities.has_tables ||
        run.capabilities.has_eigenmodes ||
        run.capabilities.has_fourier_spectrum ||
        run.capabilities.has_response
      );
    case "analysis.postprocess":
      return (
        run.capabilities.has_tables ||
        run.capabilities.has_eigenmodes ||
        run.capabilities.has_fourier_spectrum ||
        run.capabilities.has_response
      );
    case "analysis.runs":
    default:
      return true;
  }
}

/**
 * Assigns chronological 1-based labels (`Dispersion #1`, `Dispersion #2`, ...)
 * so `#1` stays stable when newer runs arrive at the top of the list.
 */
export function buildModuleRunDisplayLabels(
  runs: readonly AnalysisRunCatalogItem[],
  moduleId: AnalyzeModuleId,
): ReadonlyMap<string, string> {
  const prefix = getModuleRunLabelPrefix(moduleId);
  const chronological = [...runs].sort((a, b) => {
    const ta = a.accepted_at ? Date.parse(a.accepted_at) : 0;
    const tb = b.accepted_at ? Date.parse(b.accepted_at) : 0;
    if (ta !== tb) return ta - tb;
    return a.run_id.localeCompare(b.run_id);
  });

  const labels = new Map<string, string>();
  let compatIndex = 0;
  let fallbackIndex = 0;

  for (const run of chronological) {
    if (isRunCompatibleWithModule(run, moduleId)) {
      compatIndex += 1;
      labels.set(run.run_id, `${prefix} #${compatIndex}`);
    } else {
      fallbackIndex += 1;
      labels.set(run.run_id, `Run #${fallbackIndex}`);
    }
  }
  return labels;
}

export function isRunRecovered(
  run: Pick<AnalysisRunCatalogItem, "recovery_status"> | null | undefined,
): boolean {
  return run?.recovery_status === "recovered";
}

/**
 * Returns true when verified modal/analysis outputs are published or recovered.
 */
export function isRunResultsAvailable(
  run: Pick<AnalysisRunCatalogItem, "lifecycle" | "recovery_status"> | null | undefined,
): boolean {
  if (!run) return false;
  return (
    run.recovery_status === "recovered" ||
    run.lifecycle === "succeeded" ||
    run.lifecycle === "completed"
  );
}

export function normalizeConcreteSessionId(
  sessionId?: string | null,
): string | null {
  const trimmed = sessionId?.trim() ?? "";
  if (!trimmed || trimmed === "current") return null;
  return trimmed;
}

export function isRunOwnedBySession(
  run: Pick<AnalysisRunCatalogItem, "session_id" | "is_active_session_run">,
  activeSessionId?: string | null,
): boolean {
  const target = normalizeConcreteSessionId(activeSessionId);
  if (!target) return true;
  if (run.session_id?.trim()) {
    return run.session_id.trim() === target;
  }
  return Boolean(run.is_active_session_run);
}

export function filterRunsForSession(
  runs: readonly AnalysisRunCatalogItem[],
  activeSessionId?: string | null,
): readonly AnalysisRunCatalogItem[] {
  const target = normalizeConcreteSessionId(activeSessionId);
  if (!target) return runs;
  return runs.filter((run) => isRunOwnedBySession(run, target));
}

export function findDefaultRunForModule(
  runs: readonly AnalysisRunCatalogItem[],
  moduleId: AnalyzeModuleId,
  activeSessionId?: string | null,
): AnalysisRunCatalogItem | null {
  const targetSessionId = normalizeConcreteSessionId(activeSessionId);
  const candidates = targetSessionId
    ? filterRunsForSession(runs, targetSessionId)
    : runs;
  return (
    candidates.find((r) => r.is_active_session_run && isRunCompatibleWithModule(r, moduleId) && isRunResultsAvailable(r)) ??
    candidates.find((r) => isRunCompatibleWithModule(r, moduleId) && isRunResultsAvailable(r)) ??
    candidates.find((r) => isRunCompatibleWithModule(r, moduleId)) ??
    candidates.find((r) => r.lifecycle === "failed") ??
    candidates[0] ??
    null
  );
}

export function findCatalogRunForSource(
  runs: readonly AnalysisRunCatalogItem[],
  activeSource: AnalysisSource | null,
  catalog?: Pick<AnalysisRunCatalogState, "activeSessionId" | "activeSessionRunId">,
): AnalysisRunCatalogItem | null {
  if (activeSource && activeSource.kind !== "active-study" && activeSource.kind !== "saved-run") return null;
  if (activeSource?.kind === "saved-run" && activeSource.folderPath?.trim()) return null;

  const projectId = activeSource?.kind === "saved-run" ? activeSource.projectId?.trim() : null;
  const catalogSession = normalizeConcreteSessionId(catalog?.activeSessionId);
  const sessionId = normalizeConcreteSessionId(activeSource?.sessionId)
    ?? (activeSource?.kind === "saved-run" ? null : catalogSession);
  const sourceRun = activeSource?.runId;
  const current = !sourceRun || sourceRun === "current" || sourceRun === "run:current";
  if (current && sessionId && catalogSession && sessionId !== catalogSession) return null;
  const runId = current ? catalog?.activeSessionRunId : sourceRun;
  const matches = runs.filter((run) => {
    if (runId ? run.run_id !== runId : !run.is_active_session_run) return false;
    if (projectId && run.project_id?.trim() !== projectId) return false;
    if (!sessionId) return true;
    const owner = normalizeConcreteSessionId(run.session_id);
    if (owner) return owner === sessionId;
    // Older intents can lack a session id. Only the queried session's active
    // entry or a confirmed project can bind those records to a concrete source.
    return Boolean(projectId || (sessionId === catalogSession && run.is_active_session_run));
  });
  return matches.length === 1 ? matches[0]! : null;
}

export function catalogItemToAnalysisSource(
  run: AnalysisRunCatalogItem,
  displayLabel: string,
  apiBaseUrl?: string,
): AnalysisSource {
  const discretization: "fdm" | "fem" | undefined =
    run.backend === "fem" ? "fem" : run.backend === "fdm" ? "fdm" : undefined;

  if (run.is_active_session_run) {
    const status: ActiveStudyAnalysisSource["status"] =
      run.recovery_status === "recovered" || run.lifecycle === "succeeded"
        ? "completed"
        : run.lifecycle === "running" || run.lifecycle === "preparing" || run.lifecycle === "stopping"
          ? "running"
          : run.lifecycle === "failed" || run.lifecycle === "cancelled" || run.lifecycle === "interrupted"
            ? "failed"
            : "partial";
    const source: ActiveStudyAnalysisSource = {
      kind: "active-study",
      id: `active-study:${run.session_id ?? "current"}:${run.run_id}`,
      sessionId: run.session_id ?? "current",
      runId: run.run_id,
      status,
      label: displayLabel,
      ...(discretization ? { discretization } : {}),
    };
    return source;
  }

  const savedId = [
    "saved-run",
    ...(run.project_id ? [`project=${encodeURIComponent(run.project_id)}`] : []),
    ...(run.session_id ? [`session=${encodeURIComponent(run.session_id)}`] : []),
    encodeURIComponent(run.run_id),
  ].join(":");
  const saved: SavedRunAnalysisSource = {
    kind: "saved-run",
    id: savedId,
    runId: run.run_id,
    ...(run.project_id ? { projectId: run.project_id } : {}),
    ...(run.session_id ? { sessionId: run.session_id } : {}),
    ...(run.session_name ? { sessionName: run.session_name } : {}),
    ...(apiBaseUrl ? { apiBaseUrl } : {}),
    label: displayLabel,
    ...(discretization ? { discretization } : {}),
    ...(run.accepted_at ? { completedAt: run.accepted_at } : {}),
  };
  return saved;
}

export function extractRunIdFromAnalysisSource(source: AnalysisSource | null): string | null {
  if (!source) return null;
  if (source.kind === "active-study" || source.kind === "saved-run") {
    return source.runId;
  }
  return null;
}

export function analysisRunMatchesSource(runId: string | undefined, source: AnalysisSource | null): boolean {
  if (!source) return true;
  if (source.kind !== "active-study" && source.kind !== "saved-run") return false;
  if (!runId) return true;
  if (source.kind === "active-study" && (source.runId === "current" || source.runId === "run:current")) {
    const current = analysisRunCatalogStore.get().activeSessionRunId;
    return !current || current === runId || runId === source.runId;
  }
  return extractRunIdFromAnalysisSource(source) === runId;
}

export function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export class AnalysisRunCatalogStore {
  private state: AnalysisRunCatalogState = INITIAL_STATE;
  private readonly listeners = new Set<Listener>();
  private inFlightRefresh: Promise<readonly AnalysisRunCatalogItem[]> | null = null;
  private inFlightScopeKey: string | null = null;
  private refreshSeq = 0;
  private activeRefreshController: AbortController | null = null;

  get(): AnalysisRunCatalogState {
    return this.state;
  }

  subscribe(listener: Listener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private commit(patch: Partial<AnalysisRunCatalogState>): void {
    this.state = { ...this.state, ...patch };
    for (const listener of this.listeners) {
      listener();
    }
  }

  reset(): void {
    this.refreshSeq += 1;
    this.activeRefreshController?.abort();
    this.activeRefreshController = null;
    this.inFlightRefresh = null;
    this.inFlightScopeKey = null;
    this.state = INITIAL_STATE;
    for (const listener of this.listeners) {
      listener();
    }
  }

  setRunsForTesting(
    runs: readonly AnalysisRunCatalogItem[],
    activeSessionRunId: string | null = null,
    activeSessionId: string | null = null,
  ): void {
    this.refreshSeq += 1;
    this.activeRefreshController?.abort();
    this.activeRefreshController = null;
    this.inFlightRefresh = null;
    this.inFlightScopeKey = null;
    this.commit({
      runs,
      activeSessionRunId,
      activeSessionId,
      loading: false,
      loaded: true,
      error: null,
      revision: this.state.revision + 1,
    });
  }

  async refresh(
    api: ControlRoomApiTargetLike,
    options?: {
      force?: boolean;
      signal?: AbortSignal;
      contextStore?: AnalysisContextStore;
      moduleId?: AnalyzeModuleId;
      sessionId?: string | null;
    },
  ): Promise<readonly AnalysisRunCatalogItem[]> {
    if (!api || typeof api.getBaseUrl !== "function") {
      return this.state.runs;
    }
    const baseUrl = api.getBaseUrl();
    const activeSessionId = normalizeConcreteSessionId(
      options?.sessionId !== undefined
        ? options.sessionId
        : (api.getActiveSessionId?.() ?? null),
    );
    const sessionScopeKey = api.getSessionScopeKey?.() ?? null;
    const scopeKey = JSON.stringify([baseUrl, activeSessionId, sessionScopeKey]);
    if (
      !options?.force &&
      this.inFlightRefresh &&
      this.inFlightScopeKey === scopeKey &&
      !this.activeRefreshController?.signal.aborted
    ) {
      return this.inFlightRefresh;
    }

    const requestId = ++this.refreshSeq;
    this.activeRefreshController?.abort();
    const controller = new AbortController();
    this.activeRefreshController = controller;
    const callerSignal = options?.signal;
    const onCallerAbort = () => controller.abort();
    if (callerSignal) {
      if (callerSignal.aborted) {
        controller.abort();
      } else {
        callerSignal.addEventListener("abort", onCallerAbort, { once: true });
      }
    }

    const isCurrentRequest = (): boolean => {
      if (
        this.refreshSeq !== requestId || controller.signal.aborted ||
        (api.getSessionScopeKey?.() ?? null) !== sessionScopeKey
      ) {
        return false;
      }
      if (typeof api.getActiveSessionId === "function") {
        const liveSessionId = normalizeConcreteSessionId(api.getActiveSessionId());
        if (liveSessionId !== activeSessionId) {
          return false;
        }
      }
      return true;
    };

    // Keep `activeSessionId` reflecting the last COMMITTED catalog payload so
    // session-switch effects do not observe a premature scope change and abort
    // their own in-flight refresh.
    this.commit({
      loading: true,
      error: null,
    });

    const promise = listAnalysisRuns(
      { api },
      { signal: controller.signal, sessionId: activeSessionId },
    )
      .then((response) => {
        if (!isCurrentRequest()) {
          return this.state.runs;
        }
        const sorted = [...(response.runs ?? [])].sort((a, b) => {
          const ta = a.accepted_at ? Date.parse(a.accepted_at) : 0;
          const tb = b.accepted_at ? Date.parse(b.accepted_at) : 0;
          if (tb !== ta) return tb - ta;
          return b.run_id.localeCompare(a.run_id);
        });
        this.commit({
          runs: sorted,
          activeSessionRunId: response.active_session_run_id ?? null,
          activeSessionId,
          loading: false,
          loaded: true,
          error: null,
          baseUrl,
          revision: this.state.revision + 1,
        });
        if (
          isCurrentRequest() &&
          options?.contextStore &&
          !options.contextStore.get().activeSource
        ) {
          const moduleId = options.moduleId ?? "analysis.runs";
          const candidate = findDefaultRunForModule(sorted, moduleId, activeSessionId);
          if (candidate) {
            const scopedForLabels = activeSessionId
              ? filterRunsForSession(sorted, activeSessionId)
              : sorted;
            const labels = buildModuleRunDisplayLabels(scopedForLabels, moduleId);
            options.contextStore.setActiveSource(
              catalogItemToAnalysisSource(
                candidate,
                labels.get(candidate.run_id) ?? candidate.label,
                baseUrl,
              ),
            );
          }
        }
        return sorted;
      })
      .catch((err: unknown) => {
        if (this.refreshSeq !== requestId) {
          return this.state.runs;
        }
        if (controller.signal.aborted || !isCurrentRequest()) {
          this.commit({ loading: false });
          return this.state.runs;
        }
        const message =
          err instanceof Error ? err.message : "Failed to load calculation runs.";
        this.commit({
          loading: false,
          loaded: true,
          error: message,
        });
        return this.state.runs;
      })
      .finally(() => {
        if (callerSignal) {
          callerSignal.removeEventListener("abort", onCallerAbort);
        }
        if (this.activeRefreshController === controller) {
          this.activeRefreshController = null;
        }
        if (this.inFlightRefresh === promise) {
          this.inFlightRefresh = null;
          this.inFlightScopeKey = null;
          if (this.state.loading) this.commit({ loading: false });
        }
      });

    this.inFlightRefresh = promise;
    this.inFlightScopeKey = scopeKey;
    return promise;
  }

  async deleteRun(
    api: ControlRoomApiTargetLike,
    runId: string,
    contextStore?: AnalysisContextStore,
    moduleId: AnalyzeModuleId = "analysis.runs",
  ): Promise<DeletedAnalysisRunResponse> {
    this.commit({ deletingRunId: runId, error: null });
    try {
      const summary = await deleteAnalysisRun(runId, { api });
      const remaining = this.state.runs.filter((item) => item.run_id !== runId);
      const nextActiveSessionRunId =
        this.state.activeSessionRunId === runId ? null : this.state.activeSessionRunId;

      this.commit({
        runs: remaining,
        activeSessionRunId: nextActiveSessionRunId,
        deletingRunId: null,
        lastDeletedSummary: summary,
        error: null,
        revision: this.state.revision + 1,
      });

      if (contextStore) {
        const current = contextStore.get();
        // Unpin deleted run from compare list.
        for (const pinned of current.pinnedCompareSources) {
          if (extractRunIdFromAnalysisSource(pinned) === runId) {
            contextStore.unpinCompareSource(pinned.id);
          }
        }
        // Clear stale spatial field references pointing at deleted run.
        if (current.activeResultFieldRef?.runId === runId) {
          contextStore.setActiveResultFieldRef(null);
        }
        if (current.secondaryResultFieldRef?.runId === runId) {
          contextStore.setSecondaryResultFieldRef(null);
        }
        // Switch away if the active source was the deleted run.
        const currentRunId = extractRunIdFromAnalysisSource(current.activeSource);
        if (currentRunId === runId) {
          const sessionScope = normalizeConcreteSessionId(
            this.state.activeSessionId ?? api.getActiveSessionId?.() ?? null,
          );
          const nextCandidate = findDefaultRunForModule(
            remaining,
            moduleId,
            sessionScope,
          );
          if (nextCandidate) {
            const labelPool = sessionScope
              ? filterRunsForSession(remaining, sessionScope)
              : remaining;
            const labels = buildModuleRunDisplayLabels(labelPool, moduleId);
            contextStore.setActiveSource(
              catalogItemToAnalysisSource(
                nextCandidate,
                labels.get(nextCandidate.run_id) ?? nextCandidate.label,
                typeof api.getBaseUrl === "function" ? api.getBaseUrl() : undefined,
              ),
            );
          } else {
            contextStore.setActiveSource(null);
          }
        }
      }

      return summary;
    } catch (err: unknown) {
      const message =
        err instanceof Error ? err.message : `Failed to delete run ${runId}.`;
      this.commit({ deletingRunId: null, error: message });
      throw err;
    }
  }
}

export const analysisRunCatalogStore = new AnalysisRunCatalogStore();

export function useAnalysisRunCatalogSelector<TSelected>(
  selector: (state: AnalysisRunCatalogState) => TSelected,
  store: AnalysisRunCatalogStore = analysisRunCatalogStore,
): TSelected {
  return useSyncExternalStore(
    (listener) => store.subscribe(listener),
    () => selector(store.get()),
    () => selector(store.get()),
  );
}

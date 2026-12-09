"use client";

import {
  AlertTriangle,
  CheckCircle2,
  Loader2,
  Pin,
  PinOff,
  RefreshCw,
  Trash2,
  XCircle,
} from "lucide-react";
import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
} from "./analysisContextStore";
import type { AnalyzeModuleId } from "./analysisContextTypes";
import {
  analysisRunCatalogStore,
  buildModuleRunDisplayLabels,
  catalogItemToAnalysisSource,
  extractRunIdFromAnalysisSource,
  filterRunsForSession,
  formatBytesCompact,
  isRunCompatibleWithModule,
  isRunOwnedBySession,
  isRunRecovered,
  normalizeConcreteSessionId,
  useAnalysisRunCatalogSelector,
  type AnalysisRunCatalogStore,
} from "./analysisRunCatalogStore";
import { KernelContext } from "@/kernel/KernelContext";
import {
  ANALYSIS_SESSIONLESS_RUNS_BASE_PATH,
  SIMULATION_STAGES_EXECUTION_PATH,
} from "@/kernel/api/apiPaths";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import type { AnalysisRunCatalogItem } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { cn } from "@/shared/utils/className";

export interface AnalyzeCalculationRunsShelfProps {
  readonly moduleId: AnalyzeModuleId;
  readonly title?: string;
  readonly catalogStore?: AnalysisRunCatalogStore;
  readonly onSelectRun?: (run: AnalysisRunCatalogItem, displayLabel: string) => void;
  readonly onDeletedRun?: (runId: string) => void;
  readonly className?: string;
}

function formatShortTimestamp(iso?: string | null): string | null {
  if (!iso) return null;
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return null;
  const d = new Date(ms);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const mo = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${day}.${mo} ${hh}:${mm}`;
}

function lifecycleBadgeVariant(
  lifecycle: string,
): "success" | "danger" | "warning" | "accent" | "secondary" {
  switch (lifecycle) {
    case "succeeded":
      return "success";
    case "failed":
    case "cancelled":
    case "interrupted":
      return "danger";
    case "running":
    case "preparing":
    case "stopping":
      return "accent";
    case "queued":
    case "accepted":
      return "warning";
    default:
      return "secondary";
  }
}

/**
 * Unified left-panel Calculations Shelf shared across ALL 7 Analyze modules.
 *
 * Lists every calculation run in the session store with module-scoped
 * chronological numbering (`Dispersion #1`, `Dispersion #2`, `Eigensolve #1`,
 * `FMR #1`, ...), lets the user switch between runs, pin runs for comparison,
 * and safely delete completed/failed runs (and their eigenmodes/3D fields) via
 * a native `<dialog>` confirmation modal.
 */
export function AnalyzeCalculationRunsShelf({
  moduleId,
  title = "Calculations",
  catalogStore = analysisRunCatalogStore,
  onSelectRun,
  onDeletedRun,
  className,
}: AnalyzeCalculationRunsShelfProps) {
  const kernel = useContext(KernelContext);
  const api = kernel?.api;
  const contextStore = useAnalysisContextStore();

  const activeSource = useAnalysisContextSelector((s) => s.activeSource, {
    store: contextStore,
  });
  const pinnedCompareSources = useAnalysisContextSelector(
    (s) => s.pinnedCompareSources,
    { store: contextStore },
  );

  const runs = useAnalysisRunCatalogSelector((s) => s.runs, catalogStore);
  const catalogSessionId = useAnalysisRunCatalogSelector(
    (s) => s.activeSessionId,
    catalogStore,
  );
  const loading = useAnalysisRunCatalogSelector((s) => s.loading, catalogStore);
  const loaded = useAnalysisRunCatalogSelector((s) => s.loaded, catalogStore);
  const error = useAnalysisRunCatalogSelector((s) => s.error, catalogStore);
  const deletingRunId = useAnalysisRunCatalogSelector(
    (s) => s.deletingRunId,
    catalogStore,
  );
  const lastDeletedSummary = useAnalysisRunCatalogSelector(
    (s) => s.lastDeletedSummary,
    catalogStore,
  );

  const apiActiveSessionId = useSyncExternalStore(
    useCallback(
      (onChange) =>
        api?.subscribeActiveSessionId
          ? api.subscribeActiveSessionId(() => onChange())
          : () => {},
      [api],
    ),
    useCallback(
      () => normalizeConcreteSessionId(api?.getActiveSessionId?.() ?? null),
      [api],
    ),
    useCallback(() => null, []),
  );
  const effectiveSessionId = apiActiveSessionId ?? catalogSessionId;

  const [showAllRuns, setShowAllRuns] = useState(moduleId === "analysis.runs");
  const [showAllSessions, setShowAllSessions] = useState(false);
  const [prevSessionId, setPrevSessionId] = useState<string | null>(effectiveSessionId);
  if (effectiveSessionId !== prevSessionId) {
    setPrevSessionId(effectiveSessionId);
    if (showAllSessions) {
      setShowAllSessions(false);
    }
  }
  const [confirmRun, setConfirmRun] = useState<{
    readonly run: AnalysisRunCatalogItem;
    readonly label: string;
  } | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const dialogRef = useRef<HTMLDialogElement | null>(null);

  const refreshInFlightRef = useRef(false);
  const refreshQueuedRef = useRef(false);

  useEffect(() => {
    if (!api || typeof api.getBaseUrl !== "function") return;
    const needsSessionRefresh =
      loaded &&
      apiActiveSessionId !== null &&
      catalogSessionId !== apiActiveSessionId;
    if (loaded && !needsSessionRefresh) return;
    const controller = new AbortController();
    void catalogStore
      .refresh(api, {
        force: needsSessionRefresh,
        signal: controller.signal,
        contextStore,
        moduleId,
        sessionId: apiActiveSessionId,
      })
      .catch(() => undefined);
    return () => controller.abort();
  }, [
    api,
    apiActiveSessionId,
    catalogSessionId,
    catalogStore,
    contextStore,
    loaded,
    moduleId,
  ]);

  useEffect(() => {
    if (!api || typeof api.getBaseUrl !== "function") return;
    const resources = kernel?.resources;
    if (!resources || typeof resources.subscribe !== "function") return;

    let alive = true;
    let activeController: AbortController | null = null;

    const triggerRefresh = (): void => {
      if (!alive) return;
      if (refreshInFlightRef.current) {
        refreshQueuedRef.current = true;
        return;
      }
      refreshInFlightRef.current = true;
      refreshQueuedRef.current = false;
      const controller = new AbortController();
      activeController = controller;
      void catalogStore
        .refresh(api, { signal: controller.signal, contextStore, moduleId })
        .catch(() => undefined)
        .finally(() => {
          refreshInFlightRef.current = false;
          if (activeController === controller) {
            activeController = null;
          }
          if (alive && refreshQueuedRef.current) {
            refreshQueuedRef.current = false;
            triggerRefresh();
          }
        });
    };

    const unsubRuns = resources.subscribe(
      ANALYSIS_SESSIONLESS_RUNS_BASE_PATH,
      triggerRefresh,
    );
    const unsubStatus = resources.subscribe(
      SESSION_STATUS_RESOURCE_KEY,
      triggerRefresh,
    );
    const unsubStages = resources.subscribe(
      SIMULATION_STAGES_EXECUTION_PATH,
      triggerRefresh,
    );

    return () => {
      alive = false;
      unsubRuns();
      unsubStatus();
      unsubStages();
      activeController?.abort();
      refreshInFlightRef.current = false;
      refreshQueuedRef.current = false;
    };
  }, [api, catalogStore, contextStore, kernel?.resources, moduleId]);

  // Open / close native `<dialog>` imperatively (Modern Web Guidance dialog pattern).
  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (confirmRun) {
      if (!dialog.open) {
        if (typeof dialog.showModal === "function") {
          dialog.showModal();
        } else {
          dialog.setAttribute("open", "");
        }
      }
    } else if (dialog.open) {
      if (typeof dialog.close === "function") {
        dialog.close();
      } else {
        dialog.removeAttribute("open");
      }
    }
  }, [confirmRun]);

  const sessionScopedRuns = useMemo(
    () =>
      effectiveSessionId
        ? filterRunsForSession(runs, effectiveSessionId)
        : runs,
    [effectiveSessionId, runs],
  );

  const otherSessionRunCount = Math.max(0, runs.length - sessionScopedRuns.length);

  const sessionPoolRuns = useMemo(() => {
    if (!effectiveSessionId || showAllSessions) {
      return runs;
    }
    return sessionScopedRuns;
  }, [effectiveSessionId, runs, sessionScopedRuns, showAllSessions]);

  const labelsByRunId = useMemo(
    () => buildModuleRunDisplayLabels(sessionPoolRuns, moduleId),
    [moduleId, sessionPoolRuns],
  );

  const compatibleRuns = useMemo(
    () => sessionPoolRuns.filter((run) => isRunCompatibleWithModule(run, moduleId)),
    [moduleId, sessionPoolRuns],
  );

  const visibleRuns = useMemo(() => {
    if (showAllRuns || moduleId === "analysis.runs" || compatibleRuns.length === 0) {
      return sessionPoolRuns;
    }
    return compatibleRuns;
  }, [compatibleRuns, moduleId, sessionPoolRuns, showAllRuns]);

  const activeRunId = useMemo(() => {
    const extracted = extractRunIdFromAnalysisSource(activeSource);
    if (extracted) return extracted;
    const activeItem = sessionPoolRuns.find((r) => r.is_active_session_run);
    return activeItem?.run_id ?? null;
  }, [activeSource, sessionPoolRuns]);

  const pinnedRunIds = useMemo(() => {
    const ids = new Set<string>();
    for (const pinned of pinnedCompareSources) {
      const id = extractRunIdFromAnalysisSource(pinned);
      if (id) ids.add(id);
    }
    return ids;
  }, [pinnedCompareSources]);

  const handleRefresh = useCallback(() => {
    if (!api) return;
    void catalogStore
      .refresh(api, { force: true, contextStore, moduleId })
      .catch(() => undefined);
  }, [api, catalogStore, contextStore, moduleId]);

  const handleSelectRun = useCallback(
    (run: AnalysisRunCatalogItem) => {
      const displayLabel = labelsByRunId.get(run.run_id) ?? run.label;
      const baseUrl =
        api && typeof api.getBaseUrl === "function" ? api.getBaseUrl() : undefined;
      const source = catalogItemToAnalysisSource(run, displayLabel, baseUrl);
      contextStore.setActiveSource(source);
      onSelectRun?.(run, displayLabel);
    },
    [api, contextStore, labelsByRunId, onSelectRun],
  );

  const handleTogglePin = useCallback(
    (run: AnalysisRunCatalogItem) => {
      const existing = pinnedCompareSources.find(
        (pinned) => extractRunIdFromAnalysisSource(pinned) === run.run_id,
      );
      if (existing) {
        contextStore.unpinCompareSource(existing.id);
        return;
      }
      const displayLabel = labelsByRunId.get(run.run_id) ?? run.label;
      const baseUrl =
        api && typeof api.getBaseUrl === "function" ? api.getBaseUrl() : undefined;
      const source = catalogItemToAnalysisSource(run, displayLabel, baseUrl);
      contextStore.pinCompareSource(source);
    },
    [api, contextStore, labelsByRunId, pinnedCompareSources],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!confirmRun || !api) return;
    const targetRunId = confirmRun.run.run_id;
    setDeleteError(null);
    try {
      await catalogStore.deleteRun(api, targetRunId, contextStore, moduleId);
      setConfirmRun(null);
      onDeletedRun?.(targetRunId);
    } catch (err: unknown) {
      setDeleteError(
        err instanceof Error ? err.message : "Failed to delete calculation run.",
      );
    }
  }, [api, catalogStore, confirmRun, contextStore, moduleId, onDeletedRun]);

  const hiddenCount = Math.max(0, sessionPoolRuns.length - compatibleRuns.length);

  return (
    <section
      aria-label={`${title} run catalog`}
      className={cn("fm-runs-shelf", className)}
      data-analysis-runs-shelf={moduleId}
    >
      <div className="fm-runs-shelf__header">
        <div className="fm-runs-shelf__title-group">
          <span className="fm-runs-shelf__title">{title}</span>
          <Badge variant="secondary">{visibleRuns.length}</Badge>
        </div>

        <div className="fm-runs-shelf__header-actions">
          {effectiveSessionId && otherSessionRunCount > 0 ? (
            <button
              aria-pressed={showAllSessions}
              className="fm-runs-shelf__filter-btn"
              onClick={() => setShowAllSessions((v) => !v)}
              title={
                showAllSessions
                  ? "Show only calculation runs belonging to this session"
                  : `Show calculation runs from all open/saved sessions (${runs.length} total, ${otherSessionRunCount} from other sessions)`
              }
              type="button"
            >
              {showAllSessions ? "This session" : `All sessions (${runs.length})`}
            </button>
          ) : null}
          {moduleId !== "analysis.runs" && hiddenCount > 0 ? (
            <button
              aria-pressed={showAllRuns}
              className="fm-runs-shelf__filter-btn"
              onClick={() => setShowAllRuns((v) => !v)}
              title={
                showAllRuns
                  ? "Show only runs with results for this module"
                  : `Show all ${sessionPoolRuns.length} runs in scope (including ${hiddenCount} other/failed)`
              }
              type="button"
            >
              {showAllRuns ? "Compatible" : `All (${sessionPoolRuns.length})`}
            </button>
          ) : null}
          <Button
            aria-label="Refresh calculation runs"
            disabled={loading || !api}
            onClick={handleRefresh}
            size="sm"
            title="Refresh calculation runs"
            variant="ghost"
          >
            <RefreshCw
              aria-hidden="true"
              className={loading ? "animate-spin" : undefined}
              size={12}
            />
          </Button>
        </div>
      </div>

      {error ? (
        <div className="fm-runs-shelf__notice fm-runs-shelf__notice--error" role="alert">
          <XCircle aria-hidden="true" size={13} />
          <span>{error}</span>
        </div>
      ) : null}

      {lastDeletedSummary ? (
        <div className="fm-runs-shelf__notice fm-runs-shelf__notice--info" role="status">
          <CheckCircle2 aria-hidden="true" size={13} />
          <span>
            Removed {lastDeletedSummary.run_id.replace(/^run-live-/, "").slice(0, 8)} (
            {formatBytesCompact(lastDeletedSummary.removed_bytes_estimate)})
          </span>
        </div>
      ) : null}

      {loading && runs.length === 0 ? (
        <div className="fm-runs-shelf__empty">
          <Loader2 aria-hidden="true" className="animate-spin" size={14} />
          <span>Loading calculations…</span>
        </div>
      ) : visibleRuns.length === 0 ? (
        <div className="fm-runs-shelf__empty fm-runs-shelf__empty--stacked">
          <span>
            {effectiveSessionId && otherSessionRunCount > 0 && !showAllSessions
              ? "No calculation runs recorded for this session yet."
              : "No calculation runs recorded yet."}
          </span>
          {effectiveSessionId && otherSessionRunCount > 0 && !showAllSessions ? (
            <button
              className="fm-runs-shelf__filter-btn"
              onClick={() => setShowAllSessions(true)}
              type="button"
            >
              Show runs from all sessions ({runs.length})
            </button>
          ) : null}
        </div>
      ) : (
        <ul className="fm-runs-shelf__list" role="list">
          {visibleRuns.map((run) => {
            const displayLabel = labelsByRunId.get(run.run_id) ?? run.label;
            const isSelected = activeRunId === run.run_id;
            const isPinned = pinnedRunIds.has(run.run_id);
            const isDeleting = deletingRunId === run.run_id;
            const timeStr = formatShortTimestamp(run.accepted_at);
            const shortId = run.run_id.replace(/^run-live-/, "").slice(0, 8);
            const belongsToOtherSession =
              Boolean(effectiveSessionId) && !isRunOwnedBySession(run, effectiveSessionId);
            const sessionDisplayName =
              run.session_name?.trim() ||
              (belongsToOtherSession && run.session_id
                ? run.session_id.replace(/^session-/, "").slice(0, 10)
                : null);

            return (
              <li
                className={cn(
                  "fm-runs-shelf__item",
                  isSelected && "fm-runs-shelf__item--active",
                )}
                data-run-id={run.run_id}
                key={run.run_id}
              >
                <button
                  aria-current={isSelected ? "true" : undefined}
                  className="fm-runs-shelf__select-btn"
                  onClick={() => handleSelectRun(run)}
                  title={
                    sessionDisplayName
                      ? `${displayLabel} — ${sessionDisplayName} (${shortId})`
                      : `${displayLabel} (${shortId})`
                  }
                  type="button"
                >
                  <div className="fm-runs-shelf__row-top">
                    <span className="fm-runs-shelf__run-name">{displayLabel}</span>
                    <span className="fm-runs-shelf__badges">
                      {run.is_active_session_run ? (
                        <Badge variant="accent">Live</Badge>
                      ) : null}
                      {isRunRecovered(run) ? (
                        <Badge
                          variant="accent"
                          title={`Original execution status: ${run.lifecycle || "failed"}; verified modal outputs recovered${run.recovered_generation_id ? ` (generation ${run.recovered_generation_id})` : ""}.`}
                          aria-label={`Recovered run (original execution status ${run.lifecycle || "failed"}${run.recovered_generation_id ? `, generation ${run.recovered_generation_id}` : ""})`}
                        >
                          Recovered
                        </Badge>
                      ) : (
                        <Badge variant={lifecycleBadgeVariant(run.lifecycle)}>
                          {run.lifecycle === "succeeded" ? "Done" : run.lifecycle}
                        </Badge>
                      )}
                    </span>
                  </div>
                  {sessionDisplayName && (showAllSessions || belongsToOtherSession || !effectiveSessionId) ? (
                    <span
                      className={cn(
                        "fm-runs-shelf__session-tag",
                        belongsToOtherSession && "fm-runs-shelf__session-tag--other",
                      )}
                    >
                      {belongsToOtherSession ? `Other session · ${sessionDisplayName}` : sessionDisplayName}
                    </span>
                  ) : null}
                  {run.parameter_summary ? (
                    <span className="fm-runs-shelf__summary">{run.parameter_summary}</span>
                  ) : null}
                  {!isRunRecovered(run) && run.lifecycle === "failed" && run.failure_reason ? (
                    <span className="fm-runs-shelf__summary">{run.failure_reason}</span>
                  ) : null}
                  <span className="fm-runs-shelf__meta">
                    <span>{shortId}</span>
                    {timeStr ? <span>· {timeStr}</span> : null}
                  </span>
                </button>

                <div className="fm-runs-shelf__item-actions">
                  <button
                    aria-label={
                      isPinned
                        ? `Unpin ${displayLabel} from compare`
                        : `Pin ${displayLabel} for comparison`
                    }
                    aria-pressed={isPinned}
                    className={cn(
                      "fm-runs-shelf__icon-btn",
                      isPinned && "fm-runs-shelf__icon-btn--pinned",
                    )}
                    onClick={() => handleTogglePin(run)}
                    title={isPinned ? "Unpin compare" : "Pin to compare"}
                    type="button"
                  >
                    {isPinned ? (
                      <PinOff aria-hidden="true" size={12} />
                    ) : (
                      <Pin aria-hidden="true" size={12} />
                    )}
                  </button>

                  <button
                    aria-label={`Delete ${displayLabel}`}
                    className="fm-runs-shelf__icon-btn fm-runs-shelf__icon-btn--danger"
                    disabled={!run.can_delete || isDeleting || !api}
                    onClick={() => {
                      setDeleteError(null);
                      setConfirmRun({ run, label: displayLabel });
                    }}
                    title={
                      run.can_delete
                        ? `Delete ${displayLabel} and its modes/artifacts`
                        : (run.delete_blocked_reason ?? "Cannot delete active run")
                    }
                    type="button"
                  >
                    {isDeleting ? (
                      <Loader2 aria-hidden="true" className="animate-spin" size={12} />
                    ) : (
                      <Trash2 aria-hidden="true" size={12} />
                    )}
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      )}

      {/* Native <dialog> confirmation modal (Modern Web Guidance modal pattern:
          no redundant role="dialog" / aria-modal, autofocus on safe Cancel action,
          overscroll-behavior: contain on dialog:modal and ::backdrop). */}
      <dialog
        aria-describedby="fm-delete-run-dialog-desc"
        aria-labelledby="fm-delete-run-dialog-title"
        className="fm-confirm-dialog"
        onCancel={(event) => {
          event.preventDefault();
          if (!deletingRunId) setConfirmRun(null);
        }}
        onClick={(event) => {
          if (event.target === dialogRef.current && !deletingRunId) {
            setConfirmRun(null);
          }
        }}
        ref={dialogRef}
      >
        {confirmRun ? (
          <div className="fm-confirm-dialog__content">
            <div className="fm-confirm-dialog__header">
              <AlertTriangle
                aria-hidden="true"
                className="fm-confirm-dialog__icon"
                size={18}
              />
              <h3 className="fm-confirm-dialog__title" id="fm-delete-run-dialog-title">
                Delete {confirmRun.label}?
              </h3>
            </div>

            <div className="fm-confirm-dialog__body" id="fm-delete-run-dialog-desc">
              <p>
                This permanently removes run{" "}
                <code>{confirmRun.run.run_id}</code> along with all associated
                dispersion spectra, eigenmodes
                {confirmRun.run.mode_count != null
                  ? ` (${confirmRun.run.mode_count} modes` +
                    (confirmRun.run.saved_mode_count != null
                      ? `, ${confirmRun.run.saved_mode_count} saved 3D fields`
                      : "") +
                    ")"
                  : ""}
                , and solution-set artifacts from disk.
              </p>
              {confirmRun.run.is_active_session_run ? (
                <p className="fm-confirm-dialog__warning">
                  This is the active session&apos;s latest run. Deleting it will clear
                  the active run reference in this session without stopping the session
                  itself.
                </p>
              ) : null}
              {deleteError ? (
                <p className="fm-confirm-dialog__error" role="alert">
                  {deleteError}
                </p>
              ) : null}
            </div>

            <div className="fm-confirm-dialog__actions">
              <Button
                autoFocus
                disabled={Boolean(deletingRunId)}
                onClick={() => setConfirmRun(null)}
                size="sm"
                variant="secondary"
              >
                Cancel
              </Button>
              <Button
                disabled={Boolean(deletingRunId)}
                onClick={() => void handleConfirmDelete()}
                size="sm"
                variant="danger"
              >
                {deletingRunId ? "Deleting…" : "Delete run & modes"}
              </Button>
            </div>
          </div>
        ) : null}
      </dialog>
    </section>
  );
}

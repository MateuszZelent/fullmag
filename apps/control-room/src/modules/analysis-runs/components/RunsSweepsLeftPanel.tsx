"use client";

import { useCallback, useContext, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import {
  Check,
  Database,
  FileCode2,
  FolderOpen,
  Layers,
  Pin,
  Search,
} from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import { AnalyzeCalculationRunsShelf } from "@/kernel/analysis";
import {
  buildDerivedDatasetOwnerKey,
  getAnalysisSourceAdapterRegistryForApi,
  MAX_PINNED_COMPARE_SOURCES,
  openAnalyzeForSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalysisDatasetDescriptor,
  type AnalyzeModulePanelProps,
  type OpenAnalyzeForSourceInput,
} from "@/kernel/analysis";
import {
  listTrajectories,
  type TrajectoryPostprocessingClient,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  Accordion,
  AccordionContent,
  AccordionItem,
  AccordionTrigger,
} from "@/shared/ui/Accordion";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Slider } from "@/shared/ui/Slider";
import { cn } from "@/shared/utils/className";

import {
  buildEntriesFromProjectRuns,
  buildEntriesFromTrajectorySummaries,
  buildEntriesFromWorkspaceItems,
  buildEntryFromAnalysisSource,
  buildRunsProvenanceSnapshot,
  formatParamReadout,
  groupAndFilterRunsShelf,
  loadRecentFoldersFromStorage,
  mergeRecentFolders,
  RUNS_FILTER_PILLS,
  runsShelfRegistry,
  type ProjectRunLike,
  type RunsFilterCategory,
  type RunShelfEntry,
  type SweepGroupCard,
  type WorkspaceItemLike,
} from "../runsAnalysisModel";
import { DirectoryBrowserDialog } from "./DirectoryBrowserDialog";

export interface RunsSweepsLeftPanelProps extends AnalyzeModulePanelProps {
  /** Optional injected shelf entries (used in unit tests or host overrides). */
  readonly initialEntries?: readonly RunShelfEntry[];
  readonly store?: AnalysisContextStore;
  readonly client?: TrajectoryPostprocessingClient;
  readonly onOpenSource?: (input: OpenAnalyzeForSourceInput) => Promise<void> | void;
}

export function RunsSweepsLeftPanel({
  initialEntries,
  store: explicitStore,
  client,
  onOpenSource,
}: RunsSweepsLeftPanelProps) {
  const store = useAnalysisContextStore(explicitStore);
  const derivedRegistry = useDerivedDatasetRegistry();
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const adapterRegistry = useMemo(
    () => getAnalysisSourceAdapterRegistryForApi(kernelApi, client, derivedRegistry),
    [client, derivedRegistry, kernelApi],
  );
  const activeSource = useAnalysisContextSelector((s) => s.activeSource, { store });
  const pinnedCompareSources = useAnalysisContextSelector((s) => s.pinnedCompareSources, { store });
  const activeSessionId = useSyncExternalStore(
    useCallback(
      (cb) =>
        kernelApi?.subscribeActiveSessionId
          ? kernelApi.subscribeActiveSessionId(() => cb())
          : () => {},
      [kernelApi],
    ),
    useCallback(() => kernelApi?.getActiveSessionId?.() ?? null, [kernelApi]),
    useCallback(() => null, []),
  );
  const activeSessionScopeKey = useSyncExternalStore(
    useCallback(
      (cb) =>
        kernelApi?.subscribeSessionScope
          ? kernelApi.subscribeSessionScope(() => cb())
          : () => {},
      [kernelApi],
    ),
    useCallback(() => kernelApi?.getSessionScopeKey?.() ?? null, [kernelApi]),
    useCallback(() => null, []),
  );
  const projectDocument = kernel?.projectDocument;
  const activeProjectId = useSyncExternalStore(
    useCallback(
      (cb) =>
        projectDocument?.subscribe
          ? projectDocument.subscribe(() => cb())
          : () => {},
      [projectDocument],
    ),
    useCallback(() => {
      const snap = projectDocument?.getSnapshot?.();
      return snap && snap.state === "ready" ? snap.resource.project_id : null;
    }, [projectDocument]),
    useCallback(() => null, []),
  );

  const customShelfEntries = useSyncExternalStore(
    useCallback((cb) => runsShelfRegistry.subscribe(cb), []),
    useCallback(() => runsShelfRegistry.getEntries(), []),
    useCallback(() => runsShelfRegistry.getEntries(), []),
  );

  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<RunsFilterCategory>("all");
  const [workspaceItems, setWorkspaceItems] = useState<WorkspaceItemLike[]>([]);
  const [projectRuns, setProjectRuns] = useState<{ projectId: string; runs: ProjectRunLike[] } | null>(null);
  const [trajectoryEntries, setTrajectoryEntries] = useState<RunShelfEntry[]>([]);
  const [activeDatasetsState, setActiveDatasetsState] = useState<{
    readonly sourceId: string;
    readonly items: readonly AnalysisDatasetDescriptor[];
  } | null>(null);
  const activeDatasets = useMemo(
    () =>
      activeSource && activeDatasetsState?.sourceId === activeSource.id
        ? activeDatasetsState.items
        : [],
    [activeDatasetsState, activeSource],
  );
  const [sweepIndexByGroup, setSweepIndexByGroup] = useState<Record<string, number>>({});
  const [dialogState, setDialogState] = useState<{
    open: boolean;
    mode: "folder" | "file";
  }>({ open: false, mode: "folder" });

  // Discover saved workspace result folders, project runs, and trajectories without requiring a live session.
  useEffect(() => {
    let cancelled = false;
    const controller = new AbortController();

    async function discoverSources() {
      if (kernel?.api?.workspace?.items) {
        try {
          const raw = (await kernel.api.workspace.items(
            { kind: "all", limit: 100 },
            { signal: controller.signal },
          )) as { items?: WorkspaceItemLike[] } | null;
          if (!cancelled && Array.isArray(raw?.items)) {
            setWorkspaceItems(
              raw.items.filter((item) => item.kind === "result" || item.kind === "project"),
            );
          }
        } catch {
          // Empty session or offline workspace degrades quietly.
        }
      }

      const projectId = activeProjectId;
      if (projectId && kernel?.api?.persistence?.projects?.listRuns) {
        try {
          const list = await kernel.api.persistence.projects.listRuns(
            projectId,
            { limit: 50 },
            { signal: controller.signal },
          );
          if (!cancelled && Array.isArray(list?.runs)) {
            setProjectRuns({
              projectId,
              runs: list.runs as unknown as ProjectRunLike[],
            });
          }
        } catch {
          // Project runs optional in empty-session mode.
          if (!cancelled) {
            setProjectRuns(null);
          }
        }
      } else if (!cancelled) {
        setProjectRuns(null);
      }

      try {
        const trajs = await listTrajectories(
          client ?? { api: kernel?.api, sessionless: true },
          { signal: controller.signal },
        );
        if (!cancelled && Array.isArray(trajs?.trajectories)) {
          setTrajectoryEntries(buildEntriesFromTrajectorySummaries(trajs.trajectories));
        }
      } catch {
        // Offline trajectory discovery degrades cleanly.
      }
    }

    void discoverSources();
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [activeProjectId, activeSessionId, activeSessionScopeKey, client, kernel]);

  // Inspect active source datasets for the collapsed Provenance accordion.
  useEffect(() => {
    if (!activeSource) {
      return;
    }
    let cancelled = false;
    const controller = new AbortController();
    void adapterRegistry
      .listDatasets(activeSource, controller.signal)
      .then((list) => {
        if (!cancelled) setActiveDatasetsState({ sourceId: activeSource.id, items: list });
      })
      .catch(() => {
        if (!cancelled) setActiveDatasetsState({ sourceId: activeSource.id, items: [] });
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [activeSource, adapterRegistry]);

  const allEntries = useMemo(() => {
    const combined: RunShelfEntry[] = [];
    if (activeSource) {
      combined.push(buildEntryFromAnalysisSource(activeSource));
    }
    if (initialEntries) {
      combined.push(...initialEntries);
    }
    combined.push(...customShelfEntries);
    if (projectRuns && (!activeProjectId || projectRuns.projectId === activeProjectId)) {
      combined.push(...buildEntriesFromProjectRuns(projectRuns.projectId, projectRuns.runs));
    }
    if (workspaceItems.length > 0) {
      combined.push(...buildEntriesFromWorkspaceItems(workspaceItems));
    }
    combined.push(...trajectoryEntries);
    return combined;
  }, [activeProjectId, activeSource, customShelfEntries, initialEntries, projectRuns, trajectoryEntries, workspaceItems]);

  const shelfItems = useMemo(
    () => groupAndFilterRunsShelf(allEntries, { search, filter }),
    [allEntries, filter, search],
  );

  const pinnedIds = useMemo(
    () => new Set(pinnedCompareSources.map((src) => src.id)),
    [pinnedCompareSources],
  );

  const recentFolders = useMemo(
    () => mergeRecentFolders(workspaceItems, loadRecentFoldersFromStorage()),
    [workspaceItems],
  );

  const derivedOwnerKey = buildDerivedDatasetOwnerKey({
    api: kernelApi,
    sessionId: activeSessionId,
    sessionScopeKey: activeSessionScopeKey,
  });
  const derivedForActive = useMemo(
    () => (activeSource ? derivedRegistry.listForSource(activeSource.id, derivedOwnerKey) : []),
    [activeSource, derivedOwnerKey, derivedRegistry],
  );

  const provenanceRows = useMemo(
    () => buildRunsProvenanceSnapshot(activeSource, activeDatasets, derivedForActive),
    [activeDatasets, activeSource, derivedForActive],
  );

  const activateSource = useCallback(
    async (entry: RunShelfEntry) => {
      const input: OpenAnalyzeForSourceInput = {
        source: entry.source,
        moduleId: "analysis.runs",
      };
      if (onOpenSource) {
        await onOpenSource(input);
      } else {
        await openAnalyzeForSource(input, {
          adapterRegistry,
          analysisContext: store,
          api: kernel?.api,
          layout: kernel?.layout,
        });
      }
    },
    [adapterRegistry, kernel?.api, kernel?.layout, onOpenSource, store],
  );

  const togglePinCompare = useCallback(
    (entry: RunShelfEntry) => {
      if (pinnedIds.has(entry.source.id)) {
        store.unpinCompareSource(entry.source.id);
      } else {
        store.pinCompareSource(entry.source);
      }
    },
    [pinnedIds, store],
  );

  const renderSweepCard = (group: SweepGroupCard) => {
    const rawIdx = sweepIndexByGroup[group.id] ?? 0;
    const clampedIdx = Math.min(Math.max(rawIdx, 0), Math.max(0, group.entries.length - 1));
    const scrubbedEntry = group.entries[clampedIdx] ?? group.entries[0];
    const isBatchActive = activeSource?.id === group.folderBatchSource.id;
    const isMemberActive = scrubbedEntry ? activeSource?.id === scrubbedEntry.source.id : false;
    const isBatchPinned = pinnedIds.has(group.folderBatchSource.id);
    const pinCapReached = !isBatchPinned && pinnedCompareSources.length >= MAX_PINNED_COMPARE_SOURCES;

    return (
      <article
        key={group.id}
        aria-label={`Sweep group ${group.label}`}
        className={cn(
          "grid min-w-0 gap-2 rounded border p-2.5 shadow-none transition-colors",
          isBatchActive || isMemberActive
            ? "border-[var(--fm-analyze-accent,var(--fm-chart-mauve))] bg-[var(--fm-analyze-accent-soft,var(--fm-bg-selected))]"
            : "border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)]",
        )}
      >
        <div className="flex min-w-0 items-start justify-between gap-2">
          <button
            aria-current={isBatchActive ? "true" : undefined}
            className="grid min-w-0 flex-1 gap-0.5 text-left"
            type="button"
            onClick={() => {
              const batchEntry = buildEntryFromAnalysisSource(group.folderBatchSource);
              void activateSource(batchEntry);
            }}
          >
            <div className="flex min-w-0 items-center gap-1.5">
              <Layers aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />
              <span className="min-w-0 truncate text-fm-xs font-semibold text-[var(--fm-text-primary)]">
                {group.label}
              </span>
            </div>
            <span className="truncate text-[11px] tabular-nums text-[var(--fm-text-muted)]">
              {group.entries.length} sweep points · {group.paramName}
              {group.paramUnit ? ` [${group.paramUnit}]` : ""}
            </span>
          </button>

          <div className="flex shrink-0 items-center gap-1">
            <Badge variant="accent">{group.discretizationLabel}</Badge>
            <Button
              aria-label={isBatchPinned ? `Unpin ${group.label}` : `Compare ${group.label}`}
              aria-pressed={isBatchPinned}
              disabled={pinCapReached}
              disabledReason={pinCapReached ? `Maximum ${MAX_PINNED_COMPARE_SOURCES} compare pins reached.` : null}
              size="sm"
              variant={isBatchPinned ? "primary" : "ghost"}
              onClick={() => {
                if (isBatchPinned) {
                  store.unpinCompareSource(group.folderBatchSource.id);
                } else {
                  store.pinCompareSource(group.folderBatchSource);
                }
              }}
            >
              {isBatchPinned ? <Check aria-hidden="true" className="mr-1 h-3 w-3" /> : <Pin aria-hidden="true" className="mr-1 h-3 w-3" />}
              {isBatchPinned ? "Pinned" : "+ Compare"}
            </Button>
          </div>
        </div>

        {scrubbedEntry ? (
          <div className="grid min-w-0 gap-1.5 rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)] p-2">
            <div className="flex min-w-0 items-center justify-between gap-2 text-[11px] tabular-nums">
              <span className="min-w-0 truncate font-medium text-[var(--fm-text-primary)]">
                {formatParamReadout(
                  group.paramName,
                  scrubbedEntry.sweepParamValue ?? clampedIdx + 1,
                  group.paramUnit,
                )}
              </span>
              <span className="shrink-0 text-[var(--fm-text-muted)]">
                {clampedIdx + 1}/{group.entries.length}
              </span>
            </div>
            <Slider
              aria-label={`Scrub ${group.label} ${group.paramName}`}
              max={Math.max(0, group.entries.length - 1)}
              min={0}
              step={1}
              value={[clampedIdx]}
              onValueChange={(vals) => {
                const nextIdx = vals[0] ?? 0;
                setSweepIndexByGroup((prev) => ({ ...prev, [group.id]: nextIdx }));
              }}
            />
            <div className="flex items-center justify-between gap-1.5">
              <span className="min-w-0 truncate text-[11px] text-[var(--fm-text-muted)]">
                {scrubbedEntry.title}
              </span>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => void activateSource(scrubbedEntry)}
              >
                Inspect Point
              </Button>
            </div>
          </div>
        ) : null}
      </article>
    );
  };

  return (
    <aside
      aria-label="Runs and Sweeps"
      className="flex h-full min-h-0 min-w-0 flex-col bg-transparent text-[var(--fm-text-primary)]"
    >
      <div className="grid min-w-0 gap-2 border-b border-[var(--fm-border-subtle)] p-2.5">
        <div className="grid grid-cols-1 gap-1.5">
          <Button
            className="h-auto min-h-7 min-w-0 justify-start whitespace-normal px-2 py-1.5 text-left text-fm-xs leading-tight"
            size="sm"
            title="Open Simulation Folder"
            variant="secondary"
            onClick={() => setDialogState({ open: true, mode: "folder" })}
          >
            <FolderOpen aria-hidden="true" className="mr-1.5 h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />
            <span className="break-words">Open Simulation Folder</span>
          </Button>
          <Button
            className="h-auto min-h-7 min-w-0 justify-start whitespace-normal px-2 py-1.5 text-left text-fm-xs leading-tight"
            size="sm"
            title="Open .zarr / .h5 trajectory file"
            variant="secondary"
            onClick={() => setDialogState({ open: true, mode: "file" })}
          >
            <FileCode2 aria-hidden="true" className="mr-1.5 h-3.5 w-3.5 shrink-0 text-[var(--fm-chart-teal)]" />
            <span className="break-words">Open .zarr / .h5</span>
          </Button>
        </div>

        <div className="relative min-w-0">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--fm-text-muted)]"
          />
          <Input
            aria-label="Search runs, sweeps, folders, and trajectories"
            className="w-full pl-7 text-fm-xs"
            placeholder="Search runs, sweeps, .zarr…"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
          />
        </div>

        <div
          aria-label="Filter runs by source type"
          className="flex min-w-0 flex-wrap gap-1"
          role="toolbar"
        >
          {RUNS_FILTER_PILLS.map((pill) => {
            const pressed = filter === pill.id;
            return (
              <button
                key={pill.id}
                aria-pressed={pressed}
                className={cn(
                  "rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors",
                  pressed
                    ? "border-[var(--fm-analyze-accent,var(--fm-chart-mauve))] bg-[var(--fm-analyze-accent-soft,var(--fm-bg-selected))] text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
                    : "border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] text-[var(--fm-text-secondary)] hover:bg-[var(--fm-bg-hover)]",
                )}
                type="button"
                onClick={() => setFilter(pill.id)}
              >
                {pill.label}
              </button>
            );
          })}
        </div>
      </div>

      <div
        aria-label="Unified runs shelf"
        className="grid min-h-0 min-w-0 flex-1 content-start gap-2 overflow-y-auto overscroll-contain p-2.5 [scrollbar-gutter:stable]"
      >
        <AnalyzeCalculationRunsShelf
          moduleId="analysis.runs"
          title="Session Calculations"
        />

        {shelfItems.length === 0 ? (
          <div className="grid gap-2 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-3 text-fm-xs text-[var(--fm-text-muted)]">
            <p className="m-0 font-medium text-[var(--fm-text-secondary)]">
              No matching runs or trajectories.
            </p>
            <p className="m-0">
              Open any FEM/FDM simulation folder, sweep folder, or .zarr / .h5 trajectory to start postprocessing.
            </p>
          </div>
        ) : (
          shelfItems.map((item) => {
            if (item.kind === "sweep-group") {
              return renderSweepCard(item);
            }
            const { entry } = item;
            const isActive = activeSource?.id === entry.source.id;
            const isPinned = pinnedIds.has(entry.source.id);
            const pinCapReached =
              !isPinned && pinnedCompareSources.length >= MAX_PINNED_COMPARE_SOURCES;

            return (
              <article
                key={entry.source.id}
                className={cn(
                  "grid min-w-0 gap-1.5 rounded border p-2.5 shadow-none transition-colors",
                  isActive
                    ? "border-[var(--fm-analyze-accent,var(--fm-chart-mauve))] bg-[var(--fm-analyze-accent-soft,var(--fm-bg-selected))]"
                    : "border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] hover:bg-[var(--fm-bg-hover)]",
                )}
              >
                <div className="flex min-w-0 items-start justify-between gap-2">
                  <button
                    aria-current={isActive ? "true" : undefined}
                    className="grid min-w-0 flex-1 gap-0.5 text-left"
                    type="button"
                    onClick={() => void activateSource(entry)}
                  >
                    <div className="flex min-w-0 items-center gap-1.5">
                      <Database
                        aria-hidden="true"
                        className="h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
                      />
                      <span className="min-w-0 truncate text-fm-xs font-semibold text-[var(--fm-text-primary)]">
                        {entry.title}
                      </span>
                    </div>
                    <span
                      className="min-w-0 truncate font-mono text-[11px] text-[var(--fm-text-muted)]"
                      title={entry.subtitle}
                    >
                      {entry.subtitle}
                    </span>
                  </button>
                  <Badge variant={entry.sourceBadge === "Active Study" ? "success" : "secondary"}>
                    {entry.discretizationLabel}
                  </Badge>
                </div>

                <div className="flex min-w-0 items-center justify-between gap-1.5">
                  <div className="flex min-w-0 items-center gap-1">
                    <Badge variant="default">{entry.sourceBadge}</Badge>
                    <span className="truncate text-[11px] text-[var(--fm-text-muted)]">
                      {entry.statusLabel}
                    </span>
                  </div>
                  <Button
                    aria-label={isPinned ? `Unpin ${entry.title}` : `Compare ${entry.title}`}
                    aria-pressed={isPinned}
                    disabled={pinCapReached}
                    disabledReason={
                      pinCapReached
                        ? `Maximum ${MAX_PINNED_COMPARE_SOURCES} compare pins reached.`
                        : null
                    }
                    size="sm"
                    variant={isPinned ? "primary" : "ghost"}
                    onClick={() => togglePinCompare(entry)}
                  >
                    {isPinned ? (
                      <Check aria-hidden="true" className="mr-1 h-3 w-3" />
                    ) : (
                      <Pin aria-hidden="true" className="mr-1 h-3 w-3" />
                    )}
                    {isPinned ? "Pinned" : "+ Compare"}
                  </Button>
                </div>
              </article>
            );
          })
        )}
      </div>

      <div className="border-t border-[var(--fm-border-subtle)] px-2.5 py-1.5">
        <Accordion collapsible type="single">
          <AccordionItem value="provenance">
            <AccordionTrigger className="py-1.5 text-fm-xs font-medium text-[var(--fm-text-secondary)]">
              Provenance
            </AccordionTrigger>
            <AccordionContent>
              <dl className="m-0 grid gap-1 pb-2 text-[11px]">
                {Object.entries(provenanceRows).map(([key, value]) => (
                  <div key={key} className="flex min-w-0 items-baseline justify-between gap-2">
                    <dt className="shrink-0 text-[var(--fm-text-muted)]">{key}</dt>
                    <dd
                      className="m-0 min-w-0 truncate font-mono tabular-nums text-[var(--fm-text-primary)]"
                      title={value}
                    >
                      {value}
                    </dd>
                  </div>
                ))}
              </dl>
            </AccordionContent>
          </AccordionItem>
        </Accordion>
      </div>

      <DirectoryBrowserDialog
        client={client}
        mode={dialogState.mode}
        open={dialogState.open}
        recentFolders={recentFolders}
        onOpenChange={(nextOpen) => setDialogState((prev) => ({ ...prev, open: nextOpen }))}
        onOpenSource={onOpenSource}
      />
    </aside>
  );
}

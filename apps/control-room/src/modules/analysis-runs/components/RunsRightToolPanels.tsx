"use client";

import { useCallback, useContext, useEffect, useMemo, useState } from "react";
import {
  Bookmark,
  Check,
  Copy,
  Download,
  FileText,
  GitCompare,
  Play,
  Plus,
  Trash2,
} from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  buildDerivedDatasetOwnerKey,
  createAnalysisPersistenceAdapter,
  getAnalysisSourceAdapterRegistryForApi,
  MAX_PINNED_COMPARE_SOURCES,
  openAnalyzeForSource,
  resolvePersistenceScopeForSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisDatasetDescriptor,
  type AnalysisSourceCapabilities,
  type AnalyzeModulePanelProps,
  type AnalyzeRightToolPanelDescriptor,
  type SavedAnalysisRecord,
} from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";

import {
  buildRunsProvenanceSnapshot,
  exportRunsCatalogJson,
  generateRunsReproPythonScript,
  sourceKindDisplayLabel,
  summarizeCapabilitiesFlags,
} from "../runsAnalysisModel";

function RunSummaryToolPanel(_props: AnalyzeModulePanelProps) {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const derivedRegistry = useDerivedDatasetRegistry();
  const adapterRegistry = useMemo(
    () => getAnalysisSourceAdapterRegistryForApi(kernelApi, undefined, derivedRegistry),
    [derivedRegistry, kernelApi],
  );
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const [summaryState, setSummaryState] = useState<{
    readonly sourceId: string;
    readonly capabilities: AnalysisSourceCapabilities | null;
    readonly datasets: readonly AnalysisDatasetDescriptor[];
  } | null>(null);
  const capabilities =
    activeSource && summaryState?.sourceId === activeSource.id ? summaryState.capabilities : null;
  const datasets = useMemo(
    () => (activeSource && summaryState?.sourceId === activeSource.id ? summaryState.datasets : []),
    [activeSource, summaryState],
  );

  useEffect(() => {
    if (!activeSource) {
      return;
    }
    let cancelled = false;
    const controller = new AbortController();
    void Promise.all([
      adapterRegistry.inspectCapabilities(activeSource, controller.signal),
      adapterRegistry.listDatasets(activeSource, controller.signal),
    ])
      .then(([caps, list]) => {
        if (!cancelled) {
          setSummaryState({
            sourceId: activeSource.id,
            capabilities: caps,
            datasets: list,
          });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setSummaryState({
            sourceId: activeSource.id,
            capabilities: null,
            datasets: [],
          });
        }
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [activeSource, adapterRegistry]);

  const capabilityRows = useMemo(
    () => summarizeCapabilitiesFlags(capabilities),
    [capabilities],
  );

  if (!activeSource) {
    return (
      <section className="grid min-w-0 gap-2 p-3 text-fm-xs text-[var(--fm-text-muted)]">
        <p className="m-0 font-semibold text-[var(--fm-text-primary)]">Run Summary</p>
        <p className="m-0">Select a run, folder batch, or trajectory to inspect its capabilities.</p>
      </section>
    );
  }

  return (
    <section
      aria-label="Run summary"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <header className="grid min-w-0 gap-1">
        <div className="flex min-w-0 items-center justify-between gap-2">
          <h3 className="m-0 truncate text-fm-sm font-semibold text-[var(--fm-text-primary)]">
            {activeSource.label}
          </h3>
          <Badge variant="accent">{sourceKindDisplayLabel(activeSource.kind)}</Badge>
        </div>
        <span className="truncate font-mono text-[11px] text-[var(--fm-text-muted)]">
          {activeSource.id}
        </span>
      </header>

      <dl className="m-0 grid gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5 text-fm-xs">
        {capabilityRows.map((row) => (
          <div key={row.label} className="flex items-center justify-between gap-2">
            <dt className="text-[var(--fm-text-muted)]">{row.label}</dt>
            <dd className="m-0 font-medium tabular-nums text-[var(--fm-text-primary)]">
              {row.value}
            </dd>
          </div>
        ))}
        <div className="flex items-center justify-between gap-2 border-t border-[var(--fm-border-subtle)] pt-1.5">
          <dt className="text-[var(--fm-text-muted)]">Indexed Datasets</dt>
          <dd className="m-0 font-mono tabular-nums text-[var(--fm-text-primary)]">
            {datasets.length}
          </dd>
        </div>
      </dl>
    </section>
  );
}

function CompareAndRefsToolPanel(_props: AnalyzeModulePanelProps) {
  const analysisContext = useAnalysisContextStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const pinnedCompareSources = useAnalysisContextSelector((s) => s.pinnedCompareSources);

  return (
    <section
      aria-label="Compare and reference runs"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <header className="flex min-w-0 items-center justify-between gap-2">
        <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
          Compare &amp; Refs
        </h3>
        <Badge variant="secondary">
          {pinnedCompareSources.length}/{MAX_PINNED_COMPARE_SOURCES}
        </Badge>
      </header>

      {pinnedCompareSources.length === 0 ? (
        <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]">
          Use [+ Compare] on any run card to pin up to {MAX_PINNED_COMPARE_SOURCES} sources for synchronized comparison overlays.
        </p>
      ) : (
        <ul className="m-0 grid min-w-0 list-none gap-2 p-0">
          {pinnedCompareSources.map((source) => {
            const isActive = activeSource?.id === source.id;
            return (
              <li
                key={source.id}
                className="grid min-w-0 gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5"
              >
                <div className="flex min-w-0 items-center justify-between gap-2">
                  <span className="min-w-0 truncate text-fm-xs font-medium text-[var(--fm-text-primary)]">
                    {source.label}
                  </span>
                  <Badge variant={isActive ? "accent" : "secondary"}>
                    {sourceKindDisplayLabel(source.kind)}
                  </Badge>
                </div>
                <div className="flex items-center justify-end gap-1">
                  {!isActive ? (
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => analysisContext.setActiveSource(source)}
                    >
                      Activate
                    </Button>
                  ) : null}
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => analysisContext.unpinCompareSource(source.id)}
                  >
                    <Trash2 aria-hidden="true" className="mr-1 h-3 w-3" />
                    Unpin
                  </Button>
                </div>
              </li>
            );
          })}
        </ul>
      )}

      {pinnedCompareSources.length > 0 ? (
        <Button
          size="sm"
          variant="secondary"
          onClick={() => analysisContext.clearPinnedCompareSources()}
        >
          Clear All Pinned Sources
        </Button>
      ) : null}
    </section>
  );
}

function SavedRecipesToolPanel(_props: AnalyzeModulePanelProps) {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeModuleId = useAnalysisContextSelector((s) => s.activeModuleId);
  const focus = useAnalysisContextSelector((s) => s.focus);

  const [recordsState, setRecordsState] = useState<{
    readonly key: string;
    readonly items: readonly SavedAnalysisRecord[];
  } | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const [newLabel, setNewLabel] = useState("");
  const [statusMessage, setStatusMessage] = useState<string | null>(null);

  const hasLiveSession = activeSource?.kind === "active-study";
  const scope = useMemo(
    () => resolvePersistenceScopeForSource(activeSource, hasLiveSession),
    [activeSource, hasLiveSession],
  );

  const adapter = useMemo(
    () =>
      createAnalysisPersistenceAdapter(scope, {
        postprocessingDefinitions: kernel?.api?.analysis?.postprocessing?.definitions,
        clientOptions: { api: kernel?.api, sessionless: !hasLiveSession },
      }),
    [hasLiveSession, kernel?.api, scope],
  );

  const recordsKey = activeSource ? `${activeSource.id}:${scope}:${refreshTick}` : null;
  const records = useMemo(
    () => (recordsKey !== null && recordsState?.key === recordsKey ? recordsState.items : []),
    [recordsKey, recordsState],
  );
  const loading = recordsKey !== null && recordsState?.key !== recordsKey;

  const refreshRecords = useCallback(async () => {
    setRefreshTick((tick) => tick + 1);
  }, []);

  useEffect(() => {
    if (!activeSource || recordsKey === null) {
      return;
    }
    const controller = new AbortController();
    void adapter
      .listRecords(activeSource, controller.signal)
      .then((list) => {
        if (!controller.signal.aborted) {
          setRecordsState({ key: recordsKey, items: list });
        }
      })
      .catch(() => {
        if (!controller.signal.aborted) {
          setRecordsState({ key: recordsKey, items: [] });
        }
      });
    return () => controller.abort();
  }, [activeSource, adapter, recordsKey]);

  const handleSaveBookmark = useCallback(async () => {
    if (!activeSource) return;
    const label = newLabel.trim() || `${activeSource.label} view`;
    const record: SavedAnalysisRecord = {
      recordId: `rec:${Date.now().toString(36)}`,
      kind: "pinned-view",
      sourceId: activeSource.id,
      moduleId: activeModuleId,
      label,
      schemaVersion: "1",
      payload: {
        focus: focus ?? {},
        sourceKind: activeSource.kind,
      },
      updatedAtIso: new Date().toISOString(),
    };
    try {
      await adapter.saveRecord(activeSource, record);
      setNewLabel("");
      setStatusMessage(`Saved "${label}" (${scope}).`);
      await refreshRecords();
    } catch (cause) {
      setStatusMessage(
        cause instanceof Error ? cause.message : "Could not persist analysis record.",
      );
    }
  }, [activeModuleId, activeSource, adapter, focus, newLabel, refreshRecords, scope]);

  const handleDeleteRecord = useCallback(
    async (recordId: string) => {
      if (!activeSource) return;
      await adapter.deleteRecord(activeSource, recordId);
      setStatusMessage("Removed saved record.");
      await refreshRecords();
    },
    [activeSource, adapter, refreshRecords],
  );

  const scopeLabel =
    scope === "live-scene"
      ? "Live Scene"
      : scope === "folder-sidecar"
        ? "Folder Sidecar"
        : "Workspace Local";

  return (
    <section
      aria-label="Saved analysis recipes"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <header className="flex min-w-0 items-center justify-between gap-2">
        <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
          Saved Recipes
        </h3>
        <Badge variant="secondary">{scopeLabel}</Badge>
      </header>

      {activeSource ? (
        <div className="flex min-w-0 gap-1.5">
          <Input
            aria-label="Recipe or bookmark label"
            className="min-w-0 flex-1 text-fm-xs"
            placeholder="Save current view or recipe…"
            value={newLabel}
            onChange={(event) => setNewLabel(event.target.value)}
          />
          <Button size="sm" variant="primary" onClick={() => void handleSaveBookmark()}>
            <Plus aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
            Save
          </Button>
        </div>
      ) : (
        <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]">
          Select a source to view or save persistent recipes and pinned views.
        </p>
      )}

      {statusMessage ? (
        <p className="m-0 text-[11px] text-[var(--fm-text-secondary)]" role="status">
          {statusMessage}
        </p>
      ) : null}

      {loading && records.length === 0 ? (
        <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]" role="status">
          Loading saved records…
        </p>
      ) : records.length === 0 ? (
        <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]">
          No saved recipes or pinned views for this source yet.
        </p>
      ) : (
        <ul className="m-0 grid min-w-0 list-none gap-2 p-0">
          {records.map((record) => (
            <li
              key={record.recordId}
              className="grid min-w-0 gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5"
            >
              <div className="flex min-w-0 items-center justify-between gap-2">
                <span className="min-w-0 truncate text-fm-xs font-medium text-[var(--fm-text-primary)]">
                  {record.label}
                </span>
                <Badge variant="default">{record.kind}</Badge>
              </div>
              <div className="flex items-center justify-between gap-1 text-[11px] text-[var(--fm-text-muted)]">
                <span className="truncate font-mono">{record.moduleId}</span>
                <div className="flex items-center gap-1">
                  {activeSource ? (
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() =>
                        void openAnalyzeForSource(
                          {
                            source: activeSource,
                            moduleId: record.moduleId,
                          },
                          {
                            analysisContext,
                            api: kernel?.api,
                            layout: kernel?.layout,
                          },
                        )
                      }
                    >
                      <Play aria-hidden="true" className="mr-1 h-3 w-3" />
                      Open
                    </Button>
                  ) : null}
                  <Button
                    aria-label={`Delete ${record.label}`}
                    size="sm"
                    variant="ghost"
                    onClick={() => void handleDeleteRecord(record.recordId)}
                  >
                    <Trash2 aria-hidden="true" className="h-3 w-3" />
                  </Button>
                </div>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function ExportAndProvenanceToolPanel(_props: AnalyzeModulePanelProps) {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const derivedRegistry = useDerivedDatasetRegistry();
  const adapterRegistry = useMemo(
    () => getAnalysisSourceAdapterRegistryForApi(kernelApi, undefined, derivedRegistry),
    [derivedRegistry, kernelApi],
  );
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const pinnedCompareSources = useAnalysisContextSelector((s) => s.pinnedCompareSources);
  const [datasetsState, setDatasetsState] = useState<{
    readonly sourceId: string;
    readonly items: readonly AnalysisDatasetDescriptor[];
  } | null>(null);
  const datasets = useMemo(
    () => (activeSource && datasetsState?.sourceId === activeSource.id ? datasetsState.items : []),
    [activeSource, datasetsState],
  );
  const [copiedTarget, setCopiedTarget] = useState<"json" | "python" | null>(null);

  useEffect(() => {
    if (!activeSource) {
      return;
    }
    let cancelled = false;
    const controller = new AbortController();
    void adapterRegistry
      .listDatasets(activeSource, controller.signal)
      .then((list) => {
        if (!cancelled) setDatasetsState({ sourceId: activeSource.id, items: list });
      })
      .catch(() => {
        if (!cancelled) setDatasetsState({ sourceId: activeSource.id, items: [] });
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [activeSource, adapterRegistry]);

  const derivedOwnerKey = buildDerivedDatasetOwnerKey({ api: kernelApi });
  const derivedDatasets = useMemo(
    () => (activeSource ? derivedRegistry.listForSource(activeSource.id, derivedOwnerKey) : []),
    [activeSource, derivedOwnerKey, derivedRegistry],
  );

  const provenanceRows = useMemo(
    () => buildRunsProvenanceSnapshot(activeSource, datasets, derivedDatasets),
    [activeSource, datasets, derivedDatasets],
  );

  const pythonScript = useMemo(
    () => generateRunsReproPythonScript(activeSource),
    [activeSource],
  );

  const copyText = useCallback(async (text: string, target: "json" | "python") => {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
    }
    setCopiedTarget(target);
    setTimeout(() => setCopiedTarget((cur) => (cur === target ? null : cur)), 1800);
  }, []);

  const downloadJson = useCallback(() => {
    const json = exportRunsCatalogJson(
      activeSource,
      pinnedCompareSources,
      datasets,
      derivedDatasets,
    );
    if (typeof document === "undefined" || typeof URL === "undefined") return;
    const blob = new Blob([json], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = `${activeSource?.label.replace(/[^a-zA-Z0-9._-]+/g, "_") || "analysis-runs"}-provenance.json`;
    anchor.click();
    URL.revokeObjectURL(url);
  }, [activeSource, datasets, derivedDatasets, pinnedCompareSources]);

  return (
    <section
      aria-label="Export and provenance"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
        Export &amp; Provenance
      </h3>

      <dl className="m-0 grid gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5 text-[11px]">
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

      <div
        className="grid gap-1.5"
        style={{ gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 104px), 1fr))" }}
      >
        <Button
          size="sm"
          variant="secondary"
          onClick={() =>
            void copyText(
              exportRunsCatalogJson(activeSource, pinnedCompareSources, datasets, derivedDatasets),
              "json",
            )
          }
        >
          {copiedTarget === "json" ? (
            <Check aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
          ) : (
            <Copy aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
          )}
          Copy JSON
        </Button>
        <Button size="sm" variant="secondary" onClick={downloadJson}>
          <Download aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
          Download JSON
        </Button>
      </div>

      <div className="grid min-w-0 gap-1.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-fm-xs font-medium text-[var(--fm-text-secondary)]">
            Python Loader
          </span>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => void copyText(pythonScript, "python")}
          >
            {copiedTarget === "python" ? (
              <Check aria-hidden="true" className="mr-1 h-3 w-3" />
            ) : (
              <Copy aria-hidden="true" className="mr-1 h-3 w-3" />
            )}
            Copy Python
          </Button>
        </div>
        <pre className="m-0 max-h-40 overflow-auto rounded border border-[var(--fm-border-default)] bg-[var(--fm-field-bg)] p-2 font-mono text-[11px] text-[var(--fm-text-secondary)]">
          {pythonScript}
        </pre>
      </div>
    </section>
  );
}

export const RUNS_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: "run-summary",
    label: "Run Summary",
    icon: FileText,
    Component: RunSummaryToolPanel,
  },
  {
    id: "compare-refs",
    label: "Compare & Refs",
    icon: GitCompare,
    Component: CompareAndRefsToolPanel,
  },
  {
    id: "saved-recipes",
    label: "Saved Recipes",
    icon: Bookmark,
    Component: SavedRecipesToolPanel,
  },
  {
    id: "export-provenance",
    label: "Export & Provenance",
    icon: Download,
    Component: ExportAndProvenanceToolPanel,
  },
];

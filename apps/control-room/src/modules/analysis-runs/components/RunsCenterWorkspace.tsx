"use client";

import { useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import {
  ArrowRight,
  Database,
  FileCode2,
  FolderOpen,
  GitCompare,
  Layers,
  Pin,
  Sparkles,
  Trash2,
} from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  ANALYZE_MODULE_REGISTRY,
  buildDerivedDatasetOwnerKey,
  deriveCapabilitiesFromDatasets,
  getAnalysisSourceAdapterRegistryForApi,
  MAX_PINNED_COMPARE_SOURCES,
  openAnalyzeForSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalysisDatasetDescriptor,
  type AnalysisSourceCapabilities,
  type AnalyzeModuleId,
  type AnalyzeModuleWorkspaceProps,
  type OpenAnalyzeForSourceInput,
} from "@/kernel/analysis";
import type { TrajectoryPostprocessingClient } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import {
  buildCompareMatrixRows,
  loadRecentFoldersFromStorage,
  normalizeDiscretizationLabel,
  preferredModuleForDataset,
  sourceKindDisplayLabel,
} from "../runsAnalysisModel";
import { DirectoryBrowserDialog } from "./DirectoryBrowserDialog";

export interface RunsCenterWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly store?: AnalysisContextStore;
  readonly client?: TrajectoryPostprocessingClient;
  readonly onOpenSource?: (input: OpenAnalyzeForSourceInput) => Promise<void> | void;
}

export function RunsCenterWorkspace({
  store: explicitStore,
  client,
  onOpenSource,
}: RunsCenterWorkspaceProps) {
  const store = useAnalysisContextStore(explicitStore);
  const derivedRegistry = useDerivedDatasetRegistry();
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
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
  const derivedOwnerKey = buildDerivedDatasetOwnerKey({
    api: kernelApi,
    sessionId: activeSessionId,
    sessionScopeKey: activeSessionScopeKey,
  });

  const adapterRegistry = useMemo(
    () => getAnalysisSourceAdapterRegistryForApi(kernelApi, client, derivedRegistry),
    [client, derivedRegistry, kernelApi],
  );
  const apiScopeSignature = `${kernelApi?.getBaseUrl?.() ?? ""}|${activeSessionId ?? ""}|${activeSessionScopeKey ?? ""}|${client ? "custom-client" : "kernel-api"}`;

  const derivedVersion = useSyncExternalStore(
    useCallback((cb) => derivedRegistry.subscribe(cb), [derivedRegistry]),
    useCallback(() => derivedRegistry.listAll().length, [derivedRegistry]),
    useCallback(() => derivedRegistry.listAll().length, [derivedRegistry]),
  );

  const [inspectState, setInspectState] = useState<{
    readonly key: string;
    readonly capabilities: AnalysisSourceCapabilities | null;
    readonly datasetsBySource: ReadonlyMap<string, readonly AnalysisDatasetDescriptor[]>;
  } | null>(null);
  const [dialogState, setDialogState] = useState<{
    open: boolean;
    mode: "folder" | "file";
  }>({ open: false, mode: "folder" });

  const targets = useMemo(
    () => [
      ...(activeSource ? [activeSource] : []),
      ...pinnedCompareSources.filter((src) => src.id !== activeSource?.id),
    ],
    [activeSource, pinnedCompareSources],
  );
  const datasetCacheRef = useRef<
    Map<string, { readonly signature: string; readonly datasets: readonly AnalysisDatasetDescriptor[] }>
  >(new Map());

  const sourceSignatures = useMemo(() => {
    void derivedVersion;
    const map = new Map<string, string>();
    for (const src of targets) {
      const derivedIds = derivedRegistry
        .listForSource(src.id, derivedOwnerKey)
        .map((d) => `${d.id}@${d.createdAtIso}`)
        .join(",");
      const rev = src.kind === "folder-batch" ? `rev=${src.discoveryRevision}` : "";
      map.set(src.id, `${src.id}|${rev}|${derivedIds}|${apiScopeSignature}`);
    }
    return map;
  }, [apiScopeSignature, derivedOwnerKey, derivedRegistry, derivedVersion, targets]);

  const targetsKey = useMemo(
    () => targets.map((src) => sourceSignatures.get(src.id) ?? src.id).join("||"),
    [sourceSignatures, targets],
  );
  const capabilities =
    targets.length > 0 && inspectState?.key === targetsKey ? inspectState.capabilities : null;
  const datasetsBySource = useMemo(
    () =>
      targets.length > 0 && inspectState?.key === targetsKey
        ? inspectState.datasetsBySource
        : new Map<string, readonly AnalysisDatasetDescriptor[]>(),
    [inspectState, targets.length, targetsKey],
  );
  const loadingDatasets = targets.length > 0 && inspectState?.key !== targetsKey;

  useEffect(() => {
    if (targets.length === 0) {
      return;
    }

    let cancelled = false;
    const controller = new AbortController();

    async function inspectAll() {
      const nextMap = new Map<string, readonly AnalysisDatasetDescriptor[]>();
      let nextCaps: AnalysisSourceCapabilities | null = null;

      await Promise.all(
        targets.map(async (source) => {
          const sig = sourceSignatures.get(source.id) ?? source.id;
          const cached = datasetCacheRef.current.get(source.id);
          let list: readonly AnalysisDatasetDescriptor[];
          if (cached && cached.signature === sig) {
            list = cached.datasets;
          } else {
            try {
              list = await adapterRegistry.listDatasets(
                source,
                controller.signal,
              );
              datasetCacheRef.current.set(source.id, { signature: sig, datasets: list });
            } catch {
              list = [];
            }
          }
          nextMap.set(source.id, list);
          if (activeSource && source.id === activeSource.id) {
            // Compute capabilities synchronously from the single fetched dataset catalog (no duplicate listDatasets call!)
            nextCaps = deriveCapabilitiesFromDatasets(source, list, true);
          }
        }),
      );

      if (!cancelled) {
        setInspectState({
          key: targetsKey,
          capabilities: nextCaps,
          datasetsBySource: nextMap,
        });
      }
    }

    void inspectAll();
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [activeSource, adapterRegistry, sourceSignatures, targets, targetsKey]);

  const coreModules = useMemo(
    () =>
      ANALYZE_MODULE_REGISTRY.listCoreManifests().filter(
        (manifest) => manifest.id !== "analysis.runs",
      ),
    [],
  );

  const activeDatasets = useMemo(
    () => (activeSource ? datasetsBySource.get(activeSource.id) ?? [] : []),
    [activeSource, datasetsBySource],
  );

  const activeDerived = useMemo(() => {
    void derivedVersion;
    return activeSource ? derivedRegistry.listForSource(activeSource.id, derivedOwnerKey) : [];
  }, [activeSource, derivedOwnerKey, derivedRegistry, derivedVersion]);

  const compareRows = useMemo(
    () => buildCompareMatrixRows(activeSource, pinnedCompareSources, datasetsBySource),
    [activeSource, datasetsBySource, pinnedCompareSources],
  );

  const launchModule = useCallback(
    async (
      moduleId: AnalyzeModuleId,
      options?: {
        readonly derivedDatasetId?: string;
        readonly datasetId?: string;
        readonly stageId?: string;
        readonly datasetRevision?: string;
      },
    ) => {
      if (!activeSource) {
        store.setActiveModuleId(moduleId);
        return;
      }
      const focus =
        options?.datasetId || options?.stageId || options?.datasetRevision
          ? {
              ...(options.datasetId ? { datasetId: options.datasetId } : {}),
              ...(options.stageId ? { stageId: options.stageId } : {}),
              ...(options.datasetRevision ? { datasetRevision: options.datasetRevision } : {}),
            }
          : undefined;
      const input: OpenAnalyzeForSourceInput = {
        source: activeSource,
        moduleId,
        viewSurface: "charts",
        ...(options?.derivedDatasetId ? { derivedDatasetId: options.derivedDatasetId } : {}),
        ...(focus ? { focus } : {}),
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
    [activeSource, adapterRegistry, kernel?.api, kernel?.layout, onOpenSource, store],
  );

  const recentFolders = useMemo(() => {
    void activeSource?.id;
    void dialogState.open;
    return loadRecentFoldersFromStorage();
  }, [activeSource?.id, dialogState.open]);

  if (!activeSource) {
    return (
      <div className="flex h-full min-h-0 min-w-0 flex-col items-center justify-center overflow-y-auto overscroll-contain p-6 [scrollbar-gutter:stable]">
        <EmptyState
          action={
            <div className="flex flex-wrap items-center justify-center gap-2">
              <Button
                size="sm"
                variant="primary"
                onClick={() => setDialogState({ open: true, mode: "folder" })}
              >
                <FolderOpen aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
                Open Simulation Folder
              </Button>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => setDialogState({ open: true, mode: "file" })}
              >
                <FileCode2 aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
                Open .zarr / .h5
              </Button>
            </div>
          }
          description="Select a run, folder sweep, or trajectory from the left shelf—or open any host directory directly without starting a live session."
          heading="Analyze Studio — Runs & Sweeps"
          icon={<Database aria-hidden="true" className="h-6 w-6 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />}
        />

        <DirectoryBrowserDialog
          client={client}
          mode={dialogState.mode}
          open={dialogState.open}
          recentFolders={recentFolders}
          onOpenChange={(nextOpen) => setDialogState((prev) => ({ ...prev, open: nextOpen }))}
          onOpenSource={onOpenSource}
        />
      </div>
    );
  }

  const discretizationLabel = normalizeDiscretizationLabel(
    activeSource.kind === "active-study" || activeSource.kind === "saved-run"
      ? activeSource.discretization
      : capabilities?.discretization,
    activeSource.kind,
  );
  const isPinned = pinnedCompareSources.some((src) => src.id === activeSource.id);
  const pinCapReached = !isPinned && pinnedCompareSources.length >= MAX_PINNED_COMPARE_SOURCES;

  return (
    <div className="grid h-full min-h-0 min-w-0 content-start gap-4 overflow-y-auto overscroll-contain p-4 [scrollbar-gutter:stable]">
      {/* Active Source Overview Card */}
      <section
        aria-label="Active source overview"
        className="grid min-w-0 gap-3 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-4 shadow-none"
      >
        <div className="flex min-w-0 flex-wrap items-start justify-between gap-3">
          <div className="grid min-w-0 gap-1">
            <div className="flex min-w-0 flex-wrap items-center gap-2">
              <h2 className="m-0 min-w-0 truncate text-fm-md font-semibold text-[var(--fm-text-primary)]">
                {activeSource.label}
              </h2>
              <Badge variant="accent">{sourceKindDisplayLabel(activeSource.kind)}</Badge>
              <Badge variant="secondary">{discretizationLabel}</Badge>
              {capabilities?.isPartial ? <Badge variant="warning">Partial</Badge> : null}
            </div>
            <p className="m-0 truncate font-mono text-fm-xs text-[var(--fm-text-muted)]">
              {activeSource.kind === "folder-batch"
                ? `${activeSource.rootPath} · ${activeSource.memberPaths.length} members`
                : activeSource.kind === "standalone-file"
                  ? `${activeSource.path} (${activeSource.format})`
                  : activeSource.kind === "saved-run"
                    ? activeSource.folderPath ?? `Run ${activeSource.runId}`
                    : `Live session ${activeSource.sessionId} · Run ${activeSource.runId}`}
            </p>
          </div>

          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            <Button
              size="sm"
              variant="secondary"
              onClick={() => setDialogState({ open: true, mode: "folder" })}
            >
              <FolderOpen aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
              Open Folder
            </Button>
            <Button
              size="sm"
              variant="secondary"
              onClick={() => setDialogState({ open: true, mode: "file" })}
            >
              <FileCode2 aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
              Open .zarr / .h5
            </Button>
            <Button
              aria-pressed={isPinned}
              disabled={pinCapReached}
              disabledReason={
                pinCapReached
                  ? `Maximum ${MAX_PINNED_COMPARE_SOURCES} compare sources pinned.`
                  : null
              }
              size="sm"
              variant={isPinned ? "primary" : "secondary"}
              onClick={() => {
                if (isPinned) {
                  store.unpinCompareSource(activeSource.id);
                } else {
                  store.pinCompareSource(activeSource);
                }
              }}
            >
              <Pin aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
              {isPinned ? "Pinned for Compare" : "+ Compare"}
            </Button>
          </div>
        </div>

        {/* One-Click Module Launch Buttons */}
        <div className="grid min-w-0 gap-1.5">
          <div className="text-fm-xs font-medium text-[var(--fm-text-secondary)]">
            Launch Analyze Module
          </div>
          <div className="flex min-w-0 flex-wrap gap-2">
            {coreModules.map((manifest) => {
              const Icon = manifest.icon;
              const isSupported =
                !capabilities ||
                capabilities.supportedModules.includes(manifest.id) ||
                manifest.acceptsSources.includes(activeSource.kind);
              return (
                <Button
                  key={manifest.id}
                  disabled={!isSupported}
                  disabledReason={
                    !isSupported
                      ? `${manifest.label} requires compatible datasets from this source.`
                      : null
                  }
                  size="sm"
                  variant="secondary"
                  onClick={() => void launchModule(manifest.id)}
                >
                  <Icon
                    aria-hidden="true"
                    className="mr-1.5 h-3.5 w-3.5 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
                  />
                  {manifest.label}
                  <ArrowRight aria-hidden="true" className="ml-1.5 h-3 w-3 opacity-70" />
                </Button>
              );
            })}
          </div>
        </div>
      </section>

      {/* Available Datasets & Derived Datasets */}
      <section
        aria-label="Available datasets and derived datasets"
        className="grid min-w-0 gap-3 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-4 shadow-none"
      >
        <div className="flex min-w-0 items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Layers aria-hidden="true" className="h-4 w-4 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />
            <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
              Datasets &amp; Derived Results
            </h3>
          </div>
          <div className="flex items-center gap-1.5 text-fm-xs tabular-nums text-[var(--fm-text-muted)]">
            <span>{activeDatasets.length} total</span>
            <span>·</span>
            <span>{activeDerived.length} derived</span>
          </div>
        </div>

        {loadingDatasets && activeDatasets.length === 0 ? (
          <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]" role="status">
            Inspecting datasets for {activeSource.label}…
          </p>
        ) : activeDatasets.length === 0 ? (
          <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]">
            No precomputed stage datasets indexed yet. Launch Dispersion or FMR for analytic models, or Postprocess to transform raw trajectories.
          </p>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full border-collapse text-left text-fm-xs">
              <thead>
                <tr className="border-b border-[var(--fm-border-subtle)] text-[var(--fm-text-muted)]">
                  <th className="py-1.5 pr-3 font-medium">Dataset</th>
                  <th className="py-1.5 pr-3 font-medium">Kind</th>
                  <th className="py-1.5 pr-3 font-medium">Origin</th>
                  <th className="py-1.5 pr-3 font-medium">Revision</th>
                  <th className="py-1.5 text-right font-medium">Action</th>
                </tr>
              </thead>
              <tbody>
                {activeDatasets.map((descriptor) => {
                  const targetModule = preferredModuleForDataset(descriptor);
                  const targetManifest = ANALYZE_MODULE_REGISTRY.getManifest(targetModule);
                  return (
                    <tr
                      key={descriptor.datasetId}
                      className="border-b border-[var(--fm-border-muted)] last:border-b-0"
                    >
                      <td className="max-w-[260px] truncate py-2 pr-3 font-medium text-[var(--fm-text-primary)]">
                        {descriptor.label}
                      </td>
                      <td className="py-2 pr-3 font-mono text-[11px] text-[var(--fm-text-secondary)]">
                        {descriptor.kind}
                      </td>
                      <td className="py-2 pr-3">
                        {descriptor.isDerived ? (
                          <Badge variant="accent">
                            <Sparkles aria-hidden="true" className="mr-1 h-3 w-3" />
                            Derived
                          </Badge>
                        ) : (
                          <Badge variant="secondary">Native</Badge>
                        )}
                      </td>
                      <td className="py-2 pr-3 font-mono text-[11px] tabular-nums text-[var(--fm-text-muted)]">
                        {descriptor.revision.slice(0, 12)}
                      </td>
                      <td className="py-2 text-right">
                        <Button
                          size="sm"
                          variant="ghost"
                          onClick={() =>
                            void launchModule(targetModule, {
                              ...(descriptor.derivedDatasetId
                                ? { derivedDatasetId: descriptor.derivedDatasetId }
                                : {}),
                              datasetId: descriptor.datasetId,
                              ...(descriptor.stageId ? { stageId: descriptor.stageId } : {}),
                              ...(descriptor.revision ? { datasetRevision: descriptor.revision } : {}),
                            })
                          }
                        >
                          Open in {targetManifest?.label ?? "Analyze"}
                          <ArrowRight aria-hidden="true" className="ml-1 h-3 w-3" />
                        </Button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {/* Pinned Compare Matrix */}
      <section
        aria-label="Pinned compare matrix"
        className="grid min-w-0 gap-3 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-4 shadow-none"
      >
        <div className="flex min-w-0 items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <GitCompare aria-hidden="true" className="h-4 w-4 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />
            <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
              Pinned Compare Matrix
            </h3>
            <Badge variant="secondary">
              {pinnedCompareSources.length}/{MAX_PINNED_COMPARE_SOURCES} pinned
            </Badge>
          </div>
          {pinnedCompareSources.length > 0 ? (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => store.clearPinnedCompareSources()}
            >
              <Trash2 aria-hidden="true" className="mr-1 h-3 w-3" />
              Clear Pins
            </Button>
          ) : null}
        </div>

        {compareRows.length <= 1 ? (
          <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]">
            Pin up to {MAX_PINNED_COMPARE_SOURCES} runs or sweep batches with [+ Compare] to overlay spectra, loops, and modes across simulations.
          </p>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full border-collapse text-left text-fm-xs">
              <thead>
                <tr className="border-b border-[var(--fm-border-subtle)] text-[var(--fm-text-muted)]">
                  <th className="py-1.5 pr-3 font-medium">Role</th>
                  <th className="py-1.5 pr-3 font-medium">Source</th>
                  <th className="py-1.5 pr-3 font-medium">Type</th>
                  <th className="py-1.5 pr-3 font-medium">Discretization</th>
                  <th className="py-1.5 pr-3 font-medium">Datasets</th>
                  <th className="py-1.5 text-right font-medium">Controls</th>
                </tr>
              </thead>
              <tbody>
                {compareRows.map((row) => (
                  <tr
                    key={row.sourceId}
                    className="border-b border-[var(--fm-border-muted)] last:border-b-0"
                  >
                    <td className="py-2 pr-3">
                      <Badge variant={row.role === "Active" ? "accent" : "secondary"}>
                        {row.role}
                      </Badge>
                    </td>
                    <td className="max-w-[220px] truncate py-2 pr-3 font-medium text-[var(--fm-text-primary)]">
                      {row.label}
                    </td>
                    <td className="py-2 pr-3 text-[var(--fm-text-secondary)]">
                      {row.sourceKindLabel}
                    </td>
                    <td className="py-2 pr-3">
                      <Badge variant="default">{row.discretizationLabel}</Badge>
                    </td>
                    <td className="py-2 pr-3 tabular-nums text-[var(--fm-text-secondary)]">
                      {row.datasetCount} ({row.derivedCount} derived)
                    </td>
                    <td className="py-2 text-right">
                      <div className="inline-flex items-center gap-1">
                        {row.role !== "Active" ? (
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => store.setActiveSource(row.source)}
                          >
                            Set Active
                          </Button>
                        ) : null}
                        {pinnedCompareSources.some((p) => p.id === row.sourceId) ? (
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => store.unpinCompareSource(row.sourceId)}
                          >
                            Unpin
                          </Button>
                        ) : null}
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <DirectoryBrowserDialog
        client={client}
        mode={dialogState.mode}
        open={dialogState.open}
        recentFolders={recentFolders}
        onOpenChange={(nextOpen) => setDialogState((prev) => ({ ...prev, open: nextOpen }))}
        onOpenSource={onOpenSource}
      />
    </div>
  );
}

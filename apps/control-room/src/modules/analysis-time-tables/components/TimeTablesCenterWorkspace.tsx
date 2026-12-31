"use client";

import {
  useCallback,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  Activity,
  Download,
  FolderOpen,
  Layers,
  LineChart,
  RefreshCw,
  Sparkles,
  Table2,
} from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import {
  fetchRunScopedTableRows,
  type TrajectoryPostprocessingClient,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import "../timeTables.css";

import {
  buildTimeTablesChartOption,
  computeTableSeriesStats,
  createSyntheticDemoTimeTable,
  exportPlottedTableCsv,
  formatScalarValue,
  formatTimeSeconds,
  getTimeTablesViewStore,
  isTimeColumn,
  loadTimeTablesForSource,
  loadTrajectoryFrameForInfo,
  publishSpatialFrameToContext,
  reconcileSelectionForTable,
  resolveTimeScale,
  type TimeTablesAxisLayout,
  type TimeTablesLoadDeps,
  type TimeTablesOverlayTable,
  type TimeTablesTableData,
  type TimeTablesTrajectoryInfo,
  type TimeTablesViewStore,
} from "../timeTablesModel";

export interface TimeTablesCenterWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly store?: AnalysisContextStore;
  readonly viewStore?: TimeTablesViewStore;
  readonly client?: TrajectoryPostprocessingClient;
  readonly loadDeps?: TimeTablesLoadDeps;
  readonly initialTable?: TimeTablesTableData | null;
  readonly initialTrajectory?: TimeTablesTrajectoryInfo | null;
}

export function TimeTablesCenterWorkspace({
  store: explicitStore,
  viewStore: explicitViewStore,
  client,
  loadDeps,
  initialTable,
  initialTrajectory,
}: TimeTablesCenterWorkspaceProps) {
  const store = useAnalysisContextStore(explicitStore);
  const derivedRegistry = useDerivedDatasetRegistry();
  const kernel = useContext(KernelContext);
  const viewStore = explicitViewStore ?? getTimeTablesViewStore(store);

  const activeSource = useAnalysisContextSelector((s) => s.activeSource, { store });
  const pinnedCompareSources = useAnalysisContextSelector((s) => s.pinnedCompareSources, { store });
  const availableSpatialQuantities = useAnalysisContextSelector(
    (s) => s.availableSpatialQuantities,
    { store },
  );
  const selectedSpatialQuantityId = useAnalysisContextSelector(
    (s) => s.spatialVisualization.selectedQuantityId,
    { store },
  );

  const settings = useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
  );
  const snapshot = useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.getSnapshot(), [viewStore]),
    useCallback(() => viewStore.getSnapshot(), [viewStore]),
  );

  const [loadState, setLoadState] = useState<{
    readonly key: string;
    readonly done: boolean;
    readonly error: string | null;
  }>({ key: "", done: true, error: null });
  const [reloadToken, setReloadToken] = useState(0);
  const [frameDoneKey, setFrameDoneKey] = useState("");
  const frameRequestedAtRef = useRef(0);
  const previewCaptionId = useId();

  const sameLoadedSource =
    activeSource != null && snapshot.activeTable?.sourceId === activeSource.id;
  const sameTable =
    settings.selectedTableId == null ||
    snapshot.activeTable?.tableId === settings.selectedTableId;
  const alreadyLoadedInViewStore = sameLoadedSource && sameTable && reloadToken === 0;

  const sourceLoadKey =
    initialTable !== undefined || !activeSource || alreadyLoadedInViewStore
      ? ""
      : `${activeSource.id}|${settings.selectedTableId ?? ""}|${reloadToken}`;
  const loading = sourceLoadKey !== "" && (loadState.key !== sourceLoadKey || !loadState.done);
  const error = loadState.key === sourceLoadKey ? loadState.error : null;

  const effectiveLoadDeps = useMemo<TimeTablesLoadDeps>(
    () => ({
      ...loadDeps,
      client: loadDeps?.client ?? client,
      clientOptions: { api: kernel?.api, sessionless: true, ...loadDeps?.clientOptions },
    }),
    [client, kernel?.api, loadDeps],
  );

  // Load primary source tables & trajectory metadata whenever activeSource or selectedTableId changes.
  useEffect(() => {
    if (initialTable !== undefined) {
      viewStore.setSnapshot({
        activeTable: initialTable,
        trajectory: initialTrajectory ?? null,
      });
      if (initialTable) {
        const reconciled = reconcileSelectionForTable(initialTable, viewStore.get());
        viewStore.patch(reconciled);
      }
      return;
    }

    if (!activeSource) {
      // Preserve explicit demo snapshot if loaded when no active source is set.
      if (viewStore.getSnapshot().activeTable?.origin !== "demo") {
        viewStore.setSnapshot({
          availableTables: [],
          activeTable: null,
          overlays: [],
          trajectory: null,
          activeFrame: null,
          spatialQuantities: [],
        });
        store.setAvailableSpatialQuantities([]);
      }
      return;
    }

    if (alreadyLoadedInViewStore) {
      const prevSnapshot = viewStore.getSnapshot();
      if (
        prevSnapshot.spatialQuantities.length > 0 &&
        store.getSnapshot().availableSpatialQuantities.length === 0
      ) {
        store.setAvailableSpatialQuantities(prevSnapshot.spatialQuantities);
      }
      return;
    }

    let cancelled = false;
    const controller = new AbortController();
    const requestKey = sourceLoadKey;

    void loadTimeTablesForSource(
      activeSource,
      settings.selectedTableId,
      effectiveLoadDeps,
      controller.signal,
    )
      .then((res) => {
        if (cancelled) return;
        const alreadySameSource =
          viewStore.getSnapshot().activeTable?.sourceId === activeSource.id;
        viewStore.setSnapshot({
          availableTables: res.availableTables,
          activeTable: res.activeTable,
          trajectory: res.trajectory,
          spatialQuantities: res.spatialQuantities,
        });
        store.setAvailableSpatialQuantities(res.spatialQuantities);
        if (res.activeTable) {
          const reconciled = reconcileSelectionForTable(res.activeTable, viewStore.get());
          viewStore.patch({
            ...reconciled,
            ...(alreadySameSource ? {} : { activeFrameIndex: 0, playing: false }),
          });
        }
        setLoadState({ key: requestKey, done: true, error: null });
      })
      .catch((err) => {
        if (cancelled || controller.signal.aborted) return;
        setLoadState({
          key: requestKey,
          done: true,
          error: err instanceof Error ? err.message : "Failed to load scalar table or trajectory.",
        });
      });

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [
    activeSource,
    alreadyLoadedInViewStore,
    effectiveLoadDeps,
    initialTable,
    initialTrajectory,
    settings.selectedTableId,
    sourceLoadKey,
    store,
    viewStore,
  ]);

  // Load pinned comparison sources for multi-run overlay traces.
  useEffect(() => {
    if (initialTable !== undefined) return;
    const compareTargets = pinnedCompareSources.filter(
      (src) => !activeSource || src.id !== activeSource.id,
    );
    if (compareTargets.length === 0) {
      viewStore.setSnapshot({ overlays: [] });
      return;
    }

    let cancelled = false;
    const controller = new AbortController();

    void Promise.all(
      compareTargets.map(async (src): Promise<TimeTablesOverlayTable | null> => {
        try {
          const loaded = await loadTimeTablesForSource(
            src,
            settings.selectedTableId,
            effectiveLoadDeps,
            controller.signal,
          );
          if (!loaded.activeTable) return null;
          return {
            sourceId: src.id,
            sourceLabel: src.label,
            table: loaded.activeTable,
          };
        } catch {
          return null;
        }
      }),
    ).then((results) => {
      if (cancelled) return;
      viewStore.setSnapshot({
        overlays: results.filter((item): item is TimeTablesOverlayTable => item != null),
      });
    });

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [
    activeSource,
    effectiveLoadDeps,
    initialTable,
    pinnedCompareSources,
    settings.selectedTableId,
    viewStore,
  ]);

  // Fetch spatial frame whenever trajectory, active quantity, or activeFrameIndex changes.
  const trajectory = snapshot.trajectory;
  const activeSpatialQuantity = useMemo(() => {
    const list =
      availableSpatialQuantities.length > 0
        ? availableSpatialQuantities
        : snapshot.spatialQuantities;
    if (list.length === 0) return null;
    return (
      list.find((q) => q.id === selectedSpatialQuantityId) ??
      list[0] ??
      null
    );
  }, [availableSpatialQuantities, selectedSpatialQuantityId, snapshot.spatialQuantities]);

  const frameRequestKey = trajectory
    ? `${activeSpatialQuantity?.path ?? trajectory.path}|${activeSpatialQuantity?.arrayName ?? trajectory.arrayName}|${activeSpatialQuantity?.id ?? "m"}|${settings.activeFrameIndex}`
    : "";
  const frameLoading = frameRequestKey !== "" && frameDoneKey !== frameRequestKey;

  useEffect(() => {
    if (!trajectory) {
      return;
    }

    let cancelled = false;
    const controller = new AbortController();
    const requestKey = frameRequestKey;
    frameRequestedAtRef.current = performance.now();

    void loadTrajectoryFrameForInfo(
      trajectory,
      settings.activeFrameIndex,
      { ...effectiveLoadDeps, quantity: activeSpatialQuantity },
      controller.signal,
    )
      .then((frame) => {
        if (cancelled) return;
        viewStore.setSnapshot({ activeFrame: frame });
        const viz = store.getSnapshot().spatialVisualization;
        publishSpatialFrameToContext({
          frame,
          sourceId: activeSource?.id ?? snapshot.activeTable?.sourceId ?? "time-tables",
          component:
            viz.component === "x" || viz.component === "y" || viz.component === "z"
              ? viz.component
              : "norm",
          plane: viz.plane,
          showArrows: viz.showArrows,
          quantity: activeSpatialQuantity,
          store,
          registry: derivedRegistry,
        });
        setFrameDoneKey(requestKey);
      })
      .catch(() => {
        if (!cancelled) setFrameDoneKey(requestKey);
      });

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [
    activeSource?.id,
    activeSpatialQuantity,
    derivedRegistry,
    effectiveLoadDeps,
    frameRequestKey,
    settings.activeFrameIndex,
    snapshot.activeTable?.sourceId,
    store,
    trajectory,
    viewStore,
  ]);

  // Step only after the current frame settles: advancing earlier would abort its
  // request, so frames slower than the interval would never be displayed.
  useEffect(() => {
    if (!settings.playing || !trajectory || trajectory.totalFrames <= 1 || frameLoading) return;
    const intervalMs = Math.max(40, Math.round(1000 / Math.max(1, settings.playbackFps)));
    const elapsedMs = performance.now() - frameRequestedAtRef.current;
    const timer = window.setTimeout(() => {
      const current = viewStore.get().activeFrameIndex;
      const next = (current + 1) % trajectory.totalFrames;
      viewStore.patch({ activeFrameIndex: next });
    }, Math.max(0, intervalMs - elapsedMs));
    return () => window.clearTimeout(timer);
  }, [
    frameLoading,
    frameRequestKey,
    settings.playbackFps,
    settings.playing,
    trajectory,
    viewStore,
  ]);

  const activeTable = snapshot.activeTable;

  const stats = useMemo(() => {
    if (!activeTable) return [];
    return computeTableSeriesStats(
      [activeTable],
      settings.xColumnId,
      settings.yColumnIds,
      {
        baselineSubtract: settings.baselineSubtract,
        showDerivative: settings.showDerivative,
      },
    );
  }, [activeTable, settings.baselineSubtract, settings.showDerivative, settings.xColumnId, settings.yColumnIds]);

  const activeFrameTimeS =
    trajectory?.timeS[settings.activeFrameIndex] ??
    snapshot.activeFrame?.time_s ??
    null;

  const chartOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) => {
      if (!activeTable) return {};
      return buildTimeTablesChartOption({
        primaryTable: activeTable,
        overlays: snapshot.overlays,
        settings,
        palette,
        activeFrameTimeS,
      });
    },
    [activeFrameTimeS, activeTable, settings, snapshot.overlays],
  );

  // Clicking any point on the time-series chart jumps the spatial magnetization player to the nearest frame.
  const handleChartPointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      if (!trajectory || !activeTable) return;
      const xCol = activeTable.columns.find((c) => c.column_id === settings.xColumnId);
      if (!xCol || !isTimeColumn(xCol)) return;
      const clickedX =
        Array.isArray(params.value) && typeof params.value[0] === "number"
          ? params.value[0]
          : null;
      if (clickedX == null || !Number.isFinite(clickedX)) return;

      const xIdx = activeTable.columns.indexOf(xCol);
      let maxAbs = 0;
      for (let i = 0; i < activeTable.rows.length; i += 1) {
        const v = activeTable.rows[i]?.[xIdx];
        if (v !== undefined && Number.isFinite(v) && Math.abs(v) > maxAbs) {
          maxAbs = Math.abs(v);
        }
      }
      const { scale } = resolveTimeScale(maxAbs);
      const targetS = clickedX / scale;

      let bestIdx = 0;
      let bestDist = Number.POSITIVE_INFINITY;
      for (let i = 0; i < trajectory.timeS.length; i += 1) {
        const d = Math.abs(trajectory.timeS[i]! - targetS);
        if (d < bestDist) {
          bestDist = d;
          bestIdx = i;
        }
      }
      viewStore.patch({ activeFrameIndex: bestIdx, playing: false });
    },
    [activeTable, settings.xColumnId, trajectory, viewStore],
  );

  const [rawExporting, setRawExporting] = useState(false);

  const handleExportCsv = useCallback(() => {
    if (!activeTable) return;
    const csv = exportPlottedTableCsv(activeTable, settings.xColumnId, settings.yColumnIds, {
      baselineSubtract: settings.baselineSubtract,
      showDerivative: settings.showDerivative,
    });
    if (!csv || typeof Blob === "undefined" || typeof URL === "undefined") return;
    const headerNote = activeTable.decimated
      ? `# fullmag_export=displayed_decimated source=${activeTable.sourceLabel} table=${activeTable.tableId}\n`
      : `# fullmag_export=full_raw source=${activeTable.sourceLabel} table=${activeTable.tableId}\n`;
    const blob = new Blob([headerNote + csv], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${activeTable.tableId}.csv`;
    link.click();
    URL.revokeObjectURL(url);
  }, [activeTable, settings.baselineSubtract, settings.showDerivative, settings.xColumnId, settings.yColumnIds]);

  const handleExportRawCsv = useCallback(async () => {
    if (!activeTable || !activeSource) return;
    if (activeSource.kind !== "saved-run" && activeSource.kind !== "active-study") {
      handleExportCsv();
      return;
    }
    setRawExporting(true);
    try {
      const folderPath = activeSource.kind === "saved-run" ? activeSource.folderPath : undefined;
      const projectId = activeSource.kind === "saved-run" ? activeSource.projectId : undefined;
      const clientTarget =
        client ?? { ...(kernel?.api ? { api: kernel.api } : {}), sessionless: true };
      const rawRes = await fetchRunScopedTableRows(
        activeSource.runId,
        activeTable.tableId,
        {
          ...(folderPath ? { folder_path: folderPath } : {}),
          ...(projectId ? { project_id: projectId } : {}),
        },
        clientTarget,
      );
      const rawTable = {
        ...activeTable,
        columns: rawRes.columns ?? activeTable.columns,
        rows: rawRes.rows ?? activeTable.rows,
        totalRows: rawRes.total_rows ?? (rawRes.rows?.length ?? activeTable.totalRows),
        decimated: false,
      };
      const csv = exportPlottedTableCsv(rawTable, settings.xColumnId, settings.yColumnIds, {
        baselineSubtract: settings.baselineSubtract,
        showDerivative: settings.showDerivative,
      });
      if (!csv || typeof Blob === "undefined" || typeof URL === "undefined") return;
      const headerNote = `# fullmag_export=full_raw rows=${rawTable.rows.length} source=${activeTable.sourceLabel} table=${activeTable.tableId}\n`;
      const blob = new Blob([headerNote + csv], { type: "text/csv;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = `${activeTable.tableId}-raw.csv`;
      link.click();
      URL.revokeObjectURL(url);
    } finally {
      setRawExporting(false);
    }
  }, [
    activeSource,
    activeTable,
    client,
    handleExportCsv,
    kernel?.api,
    settings.baselineSubtract,
    settings.showDerivative,
    settings.xColumnId,
    settings.yColumnIds,
  ]);

  const handleSendWindowToFft = useCallback(() => {
    if (!activeTable) return;
    const xIdx = activeTable.columns.findIndex((c) => c.column_id === settings.xColumnId);
    if (xIdx < 0) return;
    let lo = Number.POSITIVE_INFINITY;
    let hi = Number.NEGATIVE_INFINITY;
    for (let i = 0; i < activeTable.rows.length; i += 1) {
      const v = activeTable.rows[i]?.[xIdx];
      if (v !== undefined && Number.isFinite(v)) {
        if (v < lo) lo = v;
        if (v > hi) hi = v;
      }
    }
    if (!Number.isFinite(lo) || !Number.isFinite(hi) || hi <= lo) return;
    store.patchFocus({
      datasetId: activeTable.tableId,
      timeWindowS: [lo, hi],
      timeWindowSeriesId: settings.yColumnIds[0] ?? "mz",
    });
    store.setActiveModuleId("analysis.fft-spectrum");
  }, [activeTable, settings.xColumnId, settings.yColumnIds, store]);

  const handleLoadDemo = useCallback(() => {
    const demo = createSyntheticDemoTimeTable();
    viewStore.setSnapshot({
      availableTables: [],
      activeTable: demo.table,
      overlays: [],
      trajectory: demo.trajectory,
      activeFrame: demo.initialFrame,
      spatialQuantities: demo.spatialQuantities,
    });
    store.setAvailableSpatialQuantities(demo.spatialQuantities);
    viewStore.patch({
      xColumnId: "t",
      yColumnIds: ["mx", "my", "mz"],
      activePreset: "m_t",
      activeFrameIndex: 0,
      playing: false,
    });
    publishSpatialFrameToContext({
      frame: demo.initialFrame,
      sourceId: demo.table.sourceId,
      component: settings.spatialComponent,
      plane: settings.spatialPlane,
      showArrows: settings.showSpatialArrows,
      quantity: demo.spatialQuantities[0] ?? null,
      store,
      registry: derivedRegistry,
    });
  }, [derivedRegistry, settings.showSpatialArrows, settings.spatialComponent, settings.spatialPlane, store, viewStore]);

  // Empty state when no source and no demo loaded.
  if (!activeTable && !loading) {
    return (
      <div className="flex h-full min-h-0 min-w-0 flex-col items-center justify-center overflow-y-auto overscroll-contain p-6 [scrollbar-gutter:stable]">
        <EmptyState
          action={
            <div className="flex flex-wrap items-center justify-center gap-2">
              <Button
                size="sm"
                variant="primary"
                onClick={() => store.setActiveModuleId("analysis.runs")}
              >
                <FolderOpen aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
                Open Simulation Folder
              </Button>
              <Button size="sm" variant="secondary" onClick={handleLoadDemo}>
                <Sparkles aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
                Load Demo LLG Precession
              </Button>
            </div>
          }
          description={
            error
              ? error
              : "Plot m(t), magnetization norm |m|(t), energies, and arbitrary X vs Y scalar table columns from saved runs, table.csv / MuMax3 table.txt files, or .zarr / .h5 trajectories with synchronized 2D/3D frame playback."
          }
          heading="Time & Tables — Magnetization & Scalar Plots"
          icon={<LineChart aria-hidden="true" className="h-8 w-8" />}
        />
      </div>
    );
  }

  const previewColumns = activeTable
    ? [
        ...activeTable.columns.filter((c) => c.column_id === settings.xColumnId),
        ...settings.yColumnIds
          .map((id) => activeTable.columns.find((c) => c.column_id === id))
          .filter((c): c is NonNullable<typeof c> => c != null && c.column_id !== settings.xColumnId),
      ]
    : [];

  return (
    <div
      aria-label="Time and Tables workspace"
      className="flex h-full min-h-0 min-w-0 flex-col gap-2 overflow-y-auto overflow-x-hidden overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      {/* Top Toolbar */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] px-3 py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="truncate text-fm-sm font-semibold text-[var(--fm-text-primary)]">
            {activeTable?.sourceLabel ?? activeSource?.label ?? "Time & Tables"}
          </span>
          {activeTable ? (
            <Badge variant="secondary">
              {activeTable.origin === "demo"
                ? "Demo"
                : activeTable.origin === "trajectory-mean"
                  ? "Trajectory ⟨m⟩"
                  : activeTable.tableId}
            </Badge>
          ) : null}
          {activeTable?.decimated ? (
            <Badge variant="accent">Min-Max Decimated</Badge>
          ) : null}
          {snapshot.overlays.length > 0 && settings.showCompareOverlays ? (
            <Badge variant="accent">
              +{snapshot.overlays.length} compare
            </Badge>
          ) : null}
          {trajectory && activeFrameTimeS != null ? (
            <Badge variant="secondary">
              <Layers aria-hidden="true" className="mr-1 h-3 w-3" />
              Frame {settings.activeFrameIndex + 1}/{trajectory.totalFrames} ·{" "}
              {formatTimeSeconds(activeFrameTimeS)}
              {frameLoading ? "…" : ""}
            </Badge>
          ) : null}
        </div>

        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          <SegmentedControl
            aria-label="Y-axis layout mode"
            options={[
              { value: "single", label: "1Y" },
              { value: "dual-unit", label: "Twin Y" },
              { value: "split-panes", label: "Split" },
            ]}
            value={settings.axisLayout}
            onValueChange={(value) =>
              viewStore.patch({ axisLayout: value as TimeTablesAxisLayout })
            }
          />
          <Button
            aria-pressed={settings.showDataPreview}
            size="sm"
            variant={settings.showDataPreview ? "primary" : "secondary"}
            onClick={() => viewStore.patch({ showDataPreview: !settings.showDataPreview })}
          >
            <Table2 aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
            Data Table
          </Button>
          <Button
            size="sm"
            variant="secondary"
            onClick={handleSendWindowToFft}
            title="Send active time window [t0, t1] directly to Postprocess FFT / STFT"
          >
            <Activity aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
            Send to FFT
          </Button>
          <Button
            size="sm"
            variant="secondary"
            onClick={handleExportCsv}
            title={
              activeTable?.decimated
                ? "Export currently displayed (min-max decimated) table rows as CSV"
                : "Export table rows as CSV"
            }
          >
            <Download aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
            {activeTable?.decimated ? "Displayed CSV" : "CSV"}
          </Button>
          {activeTable?.decimated &&
          (activeSource?.kind === "saved-run" || activeSource?.kind === "active-study") ? (
            <Button
              disabled={rawExporting}
              size="sm"
              variant="secondary"
              onClick={() => void handleExportRawCsv()}
              title="Re-fetch full un-decimated rows from backend and export raw CSV"
            >
              <Download aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
              {rawExporting ? "Exporting…" : "Raw CSV"}
            </Button>
          ) : null}
          {activeSource ? (
            <Button
              aria-label="Reload table data"
              size="sm"
              variant="ghost"
              onClick={() => setReloadToken((n) => n + 1)}
            >
              <RefreshCw
                aria-hidden="true"
                className={loading ? "h-3.5 w-3.5 animate-spin" : "h-3.5 w-3.5"}
              />
            </Button>
          ) : null}
        </div>
      </div>

      {/* Main Interactive ECharts Canvas (absolute inset prevents 0px height collapse in split flex panes) */}
      <div className="relative min-h-[260px] min-w-0 flex-1 overflow-hidden rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)]">
        {loading && !activeTable ? (
          <div
            className="flex h-full items-center justify-center text-fm-xs text-[var(--fm-text-muted)]"
            role="status"
          >
            Loading scalar table &amp; magnetization time series…
          </div>
        ) : (
          <div className="absolute inset-1.5">
            <ScientificEChart
              ariaLabel="Magnetization and scalar table plot"
              className="h-full w-full"
              height="100%"
              optionBuilder={chartOptionBuilder}
              onPointSelect={handleChartPointSelect}
            />
          </div>
        )}
      </div>

      {/* Summary KPI Strip */}
      {stats.length > 0 ? (
        <div
          aria-label="Active series summary metrics"
          className="flex shrink-0 flex-wrap items-center gap-2 overflow-x-auto rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] px-3 py-1.5 text-fm-xs tabular-nums"
        >
          {stats.slice(0, 5).map((item) => (
            <div
              key={item.columnId}
              className="flex items-center gap-1.5 rounded bg-[var(--fm-bg-elevated)] px-2 py-0.5"
            >
              <span className="font-mono font-semibold text-[var(--fm-text-primary)]">
                {item.label}
              </span>
              <span className="text-[var(--fm-text-muted)]">final</span>
              <span className="font-mono text-[var(--fm-text-primary)]">
                {formatScalarValue(item.final)}
              </span>
              <span className="text-[var(--fm-text-muted)]">
                [{formatScalarValue(item.min)}, {formatScalarValue(item.max)}]
              </span>
            </div>
          ))}
        </div>
      ) : null}

      {/* Expandable Accessible Data Table Preview (MWG responsive-table pattern) */}
      {settings.showDataPreview && activeTable && previewColumns.length > 0 ? (
        <div
          aria-labelledby={previewCaptionId}
          className="fm-tt-table-region max-h-[210px] shrink-0 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-[var(--fm-analyze-accent)]"
          role="region"
          tabIndex={0}
        >
          <table className="w-full border-separate border-spacing-0 text-left font-mono text-[11px] tabular-nums">
            <caption
              className="sr-only"
              id={previewCaptionId}
            >
              Scalar table rows preview for {activeTable.sourceLabel}
            </caption>
            <thead className="sticky top-0 z-10 bg-[var(--fm-bg-elevated)] text-[var(--fm-text-secondary)]">
              <tr>
                <th className="sticky left-0 z-20 border-b border-r border-[var(--fm-border-subtle)] bg-[var(--fm-bg-elevated)] px-2.5 py-1.5 font-semibold">
                  #
                </th>
                {previewColumns.map((col) => (
                  <th
                    key={col.column_id}
                    className="whitespace-nowrap border-b border-[var(--fm-border-subtle)] px-2.5 py-1.5 font-semibold"
                    scope="col"
                  >
                    {col.label}
                    {col.unit && col.unit !== "1" ? ` (${col.unit})` : ""}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {activeTable.rows.slice(0, 120).map((row, rowIdx) => (
                <tr
                  key={rowIdx}
                  className="hover:bg-[var(--fm-bg-elevated)]"
                >
                  <th
                    className="sticky left-0 border-b border-r border-[var(--fm-border-muted)] bg-[var(--fm-bg-surface)] px-2.5 py-1 font-normal text-[var(--fm-text-muted)]"
                    scope="row"
                  >
                    {rowIdx + 1}
                  </th>
                  {previewColumns.map((col) => {
                    const colIdx = activeTable.columns.indexOf(col);
                    const val = row[colIdx] ?? Number.NaN;
                    return (
                      <td
                        key={col.column_id}
                        className="whitespace-nowrap border-b border-[var(--fm-border-muted)] px-2.5 py-1 text-[var(--fm-text-primary)]"
                      >
                        {isTimeColumn(col) ? formatTimeSeconds(val) : formatScalarValue(val)}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
    </div>
  );
}

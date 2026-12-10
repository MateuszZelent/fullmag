"use client";

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import type { StageExecutionResource } from "@/kernel/api/apiTypes";
import { liveChartsWorkspaceStore } from "@/kernel/workspace/liveChartsWorkspace";
import { useLiveChartPreferencesHydration } from "@/kernel/workspace/useLiveChartPreferencesHydration";
import { liveChartPreferencesStore } from "@/kernel/workspace/liveChartPreferences";
import type { ChartRangePreference } from "@/kernel/workspace/liveChartPreferences";
import { useLiveChartsWorkspaceSelector } from "@/kernel/workspace/useLiveChartsWorkspace";
import type { SelectionController } from "@/kernel/selection/SelectionController";
import type { LiveChartPointSelectionRef } from "@/kernel/selection/selectionTypes";
import type { LayoutController } from "@/kernel/layout/LayoutController";
import { deriveChartPresentationState } from "@/shared/analysis-charts/chartPresentationState";
import type {
  ChartDataPresentationState,
  ChartResourceSnapshot,
} from "@/shared/analysis-charts/chartPresentationState";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import { buildScalarChartSeries } from "@/shared/domain/analysis/scalarTableChart";

import { useLiveEnergyData } from "./hooks/useLiveEnergyData";
import { useLiveTableData } from "./hooks/useLiveTableData";
import { useLiveChartArchivedTable } from "./hooks/useLiveChartArchivedTable";
import {
  buildStageTimelineItems,
  isLiveChartServerXAxisId,
  isLiveChartTimeXAxisId,
  liveChartDefaultSeriesForPreset,
  liveChartDescriptorDefaults,
  liveChartInitialRange,
  liveChartPreset,
  liveChartRangesEqual,
  normalizeLiveChartRangeForXAxis,
  resolveLiveChartAxisAndRange,
  tableHasEnergyColumns,
  type LiveChartPresetId,
} from "./liveChartsModel";
import { liveChartsCommandRequests } from "./liveChartsCommandRequests";
import { resolveLiveChartSelectedSeriesIds } from "./liveChartsSelection";
import {
  liveChartSignalBrowserItems,
  liveChartXAxisOptions,
} from "./liveChartsPresentation";
import {
  EMPTY_ACTIVE_STUDY_MODULES,
  type ActiveLiveStudyModules,
} from "./liveChartsStudyModules";
import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
  type LiveChartRecentRow,
  type LiveChartsPublishedSnapshot,
} from "./liveChartsUiStore";
import type {
  LiveChartPointDetails,
  LiveChartsExportRequest,
} from "./liveChartsViewTypes";

type LiveChartPreferencesActions = Pick<
  ReturnType<typeof useLiveChartPreferencesHydration>,
  "setDescriptorLiveMode" | "setDescriptorRange" | "setDescriptorSelectedSeriesIds"
>;

interface LiveChartsLocalExportState {
  errorFormat: LiveChartsExportRequest["format"] | null;
  request: LiveChartsExportRequest | null;
}

type LiveChartsStateSetter<T> = (value: T | ((current: T) => T)) => void;
type LiveChartsCommandAction = NonNullable<
  ReturnType<typeof liveChartsCommandRequests.getSnapshot>
>;
let liveChartsLocalExportSequence = 0;

/** Optional runtime context supplied by LiveChartsModule when KernelContext is active. */
export interface LiveChartsControllerContext {
  stageExecution?: StageExecutionResource | null;
  activeStudyModules?: ActiveLiveStudyModules;
  hysteresisSeries?: readonly ChartSeries[];
  hysteresisMetricsLabel?: string | null;
  fmrSeries?: readonly ChartSeries[];
  pausedNewCount?: number;
  onPinToQuickChart?: (
    paneKey: LiveChartPaneKey,
    paneSeriesIds: readonly string[],
  ) => void;
  onSendWindowToFft?: (fromSI: number, toSI: number) => void;
  onOpen2dSplit?: () => void;
}

/**
 * Selection handlers for explicit user interactions.
 * Stores real physical `{ xSI, ySI, unit, xUnit, seriesId, seriesLabel, stageLabel, pointIndex }`
 * inside `selection.ref` on point click so LiveChartSpecs never fabricates ySI from pointIndex (LC-10).
 */
export function createLiveChartSelectionHandlers({
  descriptorId,
  selection,
  resolvePointDetails,
}: {
  descriptorId: string;
  selection: SelectionController;
  resolvePointDetails?: (
    seriesId: string,
    pointIndex: number,
  ) => LiveChartPointDetails | null;
}) {
  const chartNodeId = `live:chart:${encodeURIComponent(descriptorId)}`;
  return {
    onChartSelected: () => {
      selection.set(
        {
          kind: "live.chart",
          label: "Live Chart",
          nodeId: chartNodeId,
          objectId: null,
          ref: {
            descriptorId,
            kind: "live.chart",
            nodeId: chartNodeId,
            type: "live-chart",
          },
        },
        "live-charts",
      );
    },
    onPointSelected: (
      seriesId: string,
      pointIndex: number,
      revision: string | number,
      explicitDetails?: LiveChartPointDetails,
    ) => {
      const resolved = explicitDetails ?? resolvePointDetails?.(seriesId, pointIndex) ?? null;
      const nodeId = `${chartNodeId}:point:${encodeURIComponent(seriesId)}:${pointIndex}:${encodeURIComponent(String(revision))}`;
      const xSI =
        typeof resolved?.xSI === "number" && Number.isFinite(resolved.xSI)
          ? resolved.xSI
          : undefined;
      const ySI =
        typeof resolved?.ySI === "number" && Number.isFinite(resolved.ySI)
          ? resolved.ySI
          : undefined;
      const seriesLabel = resolved?.seriesLabel || seriesId;

      if (xSI !== undefined && ySI !== undefined) {
        liveChartsWorkspaceStore.setSelectedPoint({
          pointIndex,
          revision,
          seriesId,
          x: xSI,
          y: ySI,
        });
      }

      const pointRef: LiveChartPointSelectionRef & Record<string, unknown> = {
        descriptorId,
        kind: "live.chart-point",
        nodeId,
        pointIndex,
        revision,
        seriesId,
        type: "live-chart-point",
        ...(xSI !== undefined ? { x: xSI, xSI } : {}),
        ...(ySI !== undefined ? { y: ySI, ySI } : {}),
        ...(resolved?.xUnit !== undefined ? { xUnit: resolved.xUnit } : {}),
        ...(resolved?.unit !== undefined ? { unit: resolved.unit } : {}),
        ...(resolved?.seriesLabel ? { seriesLabel: resolved.seriesLabel } : {}),
        ...(resolved?.stageLabel ? { stageLabel: resolved.stageLabel } : {}),
      };

      selection.set(
        {
          kind: "live.chart-point",
          label: `${seriesLabel} point ${pointIndex}`,
          nodeId,
          objectId: null,
          ref: pointRef,
        },
        "live-charts",
      );
    },
  };
}

/**
 * Retained for explicit Inspector focus commands/tests only.
 * NEVER auto-invoked on LiveChartsModule mount or preset change (LC-02).
 */
export function ensureLiveChartsInspectorVisible(
  {
    layout,
    selection,
  }: {
    layout: Pick<LayoutController, "setFocusedSlot" | "setPanelVisible">;
    selection: SelectionController;
  },
  descriptorId: string,
): void {
  const current = selection.get();
  const isCurrentLiveChart =
    current.kind === "live.chart" || current.kind === "live.chart-point";
  const currentDescriptorId =
    current.ref?.type === "live-chart" || current.ref?.type === "live-chart-point"
      ? current.ref.descriptorId
      : null;
  if (!isCurrentLiveChart || currentDescriptorId !== descriptorId) {
    createLiveChartSelectionHandlers({ descriptorId, selection }).onChartSelected();
  }
  layout.setPanelVisible("right", true);
  layout.setFocusedSlot("panel-right");
}

export function useLiveChartsController(
  selection: SelectionController,
  context?: LiveChartsControllerContext,
) {
  const selectedDescriptorId = useLiveChartsWorkspaceSelector(
    (state) => state.selectedDescriptorId,
  );
  const descriptorId = (selectedDescriptorId ?? "magnetization") as LiveChartPresetId;
  const viewTab = useLiveChartsUiSelector((state) => state.viewTab);
  const overviewHiddenSeriesIds = useLiveChartsUiSelector(
    (state) => state.overviewHiddenSeriesIds,
  );
  const preferences = useLiveChartPreferencesHydration(descriptorId);
  // Defaults are a fresh object per call; keep one per descriptor so that derived
  // selection and effect dependencies stay referentially stable across renders.
  const defaults = useMemo(
    () => liveChartDescriptorDefaults(descriptorId),
    [descriptorId],
  );
  const descriptor = preferences.descriptor ?? defaults;
  const commandAction = useSyncExternalStore(
    liveChartsCommandRequests.subscribe,
    liveChartsCommandRequests.getSnapshot,
    liveChartsCommandRequests.getSnapshot,
  );
  const commandFitRequest = useSyncExternalStore(
    liveChartsCommandRequests.subscribe,
    liveChartsCommandRequests.getFitRequestSnapshot,
    liveChartsCommandRequests.getFitRequestSnapshot,
  );
  const paused = descriptor.liveMode === "paused";

  // LC-08: Always load the unified scalar table stream (rows.bin) so Magnetization,
  // Energies (e_ex..e_total), Convergence, and Adaptive Step share the exact same X axis
  // and sample budget. Only fall back to useLiveEnergyData if table columns omit energies.
  const tableData = useLiveTableData({
    active: true,
    paused,
    range: descriptor.range,
    targetPoints: descriptor.targetPoints,
    xAxisId: descriptor.xAxisId,
  });
  const unifiedEnergyAvailable = useMemo(
    () => tableHasEnergyColumns(tableData.columns.data),
    [tableData.columns.data],
  );
  const useLegacyEnergyChannel =
    descriptorId === "energy" && !unifiedEnergyAvailable;

  const archivedTable = useLiveChartArchivedTable({
    active: !useLegacyEnergyChannel,
    columns: tableData.columns.data,
    currentSeries: tableData.currentSeriesIdentity,
    paused,
    range: tableData.range,
  });
  const liveTableView = useMemo<LiveChartTableView>(
    () => ({
      archived: archivedTable !== null,
      columns: tableData.columns.data,
      descriptorId,
      error: tableData.rows.error,
      range: tableData.range,
      revision: tableData.rows.revision,
      scope: tableData.sessionScopeKey,
      status: tableData.rows.status,
      table: archivedTable ?? tableData.table,
      unsupportedReason: tableData.unsupportedReason,
      xAxisId: tableData.xAxisId,
    }),
    [
      archivedTable,
      descriptorId,
      tableData.columns.data,
      tableData.range,
      tableData.rows.error,
      tableData.rows.revision,
      tableData.rows.status,
      tableData.sessionScopeKey,
      tableData.table,
      tableData.unsupportedReason,
      tableData.xAxisId,
    ],
  );
  const [lastTableView, setLastTableView] = useState<LiveChartTableView | null>(null);
  const sameScope =
    lastTableView !== null &&
    liveTableView.scope !== null &&
    lastTableView.scope === liveTableView.scope &&
    lastTableView.descriptorId === descriptorId;
  if (lastTableView && !sameScope) {
    setLastTableView(null);
  } else if (!paused && liveTableView.scope && lastTableView !== liveTableView) {
    setLastTableView(liveTableView);
  }
  const tableView = paused ? (sameScope ? lastTableView : null) : liveTableView;
  const chartTable = tableView?.table ?? null;
  const effectiveTableXAxisId = tableView?.xAxisId ?? descriptor.xAxisId;

  // Graceful fallback to legacy JSON energy endpoint ONLY when unified table lacks energy columns.
  const energyFallbackNeeded =
    !unifiedEnergyAvailable &&
    (descriptorId === "energy" || viewTab === "overview");
  const energyData = useLiveEnergyData({
    active: energyFallbackNeeded,
    descriptorId: energyFallbackNeeded ? "energy" : descriptorId,
    paused,
  });
  const energyAxisAndRange = resolveLiveChartAxisAndRange(
    [energyData.xAxisId],
    descriptor.xAxisId,
    descriptor.range,
  );
  const hasEnergyHistory = energyData.resource.data !== null;
  const effectiveXAxisId = useLegacyEnergyChannel
    ? energyData.xAxisId
    : effectiveTableXAxisId;
  const initialRangePreference = useLegacyEnergyChannel
    ? energyAxisAndRange.range
    : descriptor.range;
  const initialRange = useMemo(
    () => liveChartInitialRange(initialRangePreference),
    [initialRangePreference],
  );
  const [localFitRequest, setLocalFitRequest] = useState(0);
  const [localExportState, setLocalExportState] = useState<LiveChartsLocalExportState>({
    errorFormat: null,
    request: null,
  });
  const localExportRequest = localExportState.request;
  const exportErrorFormat = localExportState.errorFormat;
  useEffect(() => {
    clearLiveChartsExportError(setLocalExportState);
  }, [descriptorId]);
  const onExport = (format: LiveChartsExportRequest["format"]) => {
    setLocalExportState({
      errorFormat: null,
      request: {
        format,
        requestId: `live-charts-local-export-${++liveChartsLocalExportSequence}`,
      },
    });
  };
  const fitRequest = commandFitRequest + localFitRequest;
  const commandExportRequest = commandExportRequestFromAction(commandAction);
  const requestedExportRequest = commandExportRequest ?? localExportRequest;
  const requestedExportRequestId = requestedExportRequest?.requestId ?? null;

  useEffect(() => {
    if (!preferences.isHydrated || preferences.descriptor) return;
    liveChartPreferencesStore.updateDescriptor(descriptorId, () => defaults);
  }, [defaults, descriptorId, preferences.descriptor, preferences.isHydrated]);

  useEffect(() => {
    if (
      !preferences.isHydrated ||
      useLegacyEnergyChannel ||
      paused ||
      !tableData.columns.data
    ) {
      return;
    }
    const axisChanged = tableData.xAxisId !== descriptor.xAxisId;
    const rangeChanged = !liveChartRangesEqual(tableData.range, descriptor.range);
    if (!axisChanged && !rangeChanged) return;
    liveChartsWorkspaceStore.clearRange();
    liveChartPreferencesStore.updateDescriptor(descriptorId, () => ({
      range: tableData.range,
      xAxisId: tableData.xAxisId,
    }));
  }, [
    descriptor.range,
    descriptor.xAxisId,
    descriptorId,
    paused,
    preferences.isHydrated,
    tableData.columns.data,
    tableData.range,
    tableData.xAxisId,
    useLegacyEnergyChannel,
  ]);

  useEffect(() => {
    if (
      !preferences.isHydrated ||
      !useLegacyEnergyChannel ||
      paused ||
      !hasEnergyHistory
    ) {
      return;
    }
    const axisChanged = energyAxisAndRange.axisChanged;
    const rangeChanged = !liveChartRangesEqual(
      energyAxisAndRange.range,
      descriptor.range,
    );
    if (!axisChanged && !rangeChanged) return;
    liveChartsWorkspaceStore.clearRange();
    liveChartPreferencesStore.updateDescriptor(descriptorId, () => ({
      range: energyAxisAndRange.range,
      xAxisId: energyAxisAndRange.xAxisId,
    }));
  }, [
    descriptor.range,
    descriptor.xAxisId,
    descriptorId,
    energyAxisAndRange.axisChanged,
    energyAxisAndRange.range,
    energyAxisAndRange.xAxisId,
    hasEnergyHistory,
    paused,
    preferences.isHydrated,
    useLegacyEnergyChannel,
  ]);

  useEffect(() => {
    if (!commandAction) return;
    applyLiveChartsCommand({
      action: commandAction,
      descriptorId,
      preferences,
      range: descriptor.range,
      setLocalExportState,
      useLegacyEnergyChannel,
      xAxisId: effectiveXAxisId,
    });
  }, [
    commandAction,
    descriptor.range,
    descriptorId,
    effectiveXAxisId,
    preferences,
    useLegacyEnergyChannel,
  ]);

  // Series depend only on whether the rows resource failed, not on every
  // loading/ready transition of a background refresh that keeps the same table.
  const tableRowsFailed = !tableView?.archived && tableView?.status === "error";
  const tableSeries = useMemo(
    () => buildLiveChartsTableSeries(chartTable, tableRowsFailed, effectiveTableXAxisId),
    [chartTable, effectiveTableXAxisId, tableRowsFailed],
  );
  const allSeries = useMemo(
    () =>
      useLegacyEnergyChannel
        ? energyData.series
        : tableSeries,
    [energyData.series, tableSeries, useLegacyEnergyChannel],
  );
  const overviewSeries = useMemo(() => {
    if (unifiedEnergyAvailable || energyData.series.length === 0) {
      return tableSeries;
    }
    const existingIds = new Set(tableSeries.map((s) => s.id));
    const fallbackEnergy = energyData.series.filter((s) => !existingIds.has(s.id));
    return fallbackEnergy.length > 0 ? [...tableSeries, ...fallbackEnergy] : tableSeries;
  }, [energyData.series, tableSeries, unifiedEnergyAvailable]);

  const persistedSelectedSeriesIds = descriptor.selectedSeriesIds;
  const defaultSelectedSeriesIds = useMemo(
    () => liveChartDefaultSeriesForPreset(descriptorId, unifiedEnergyAvailable),
    [descriptorId, unifiedEnergyAvailable],
  );
  const selectedSeriesIds = useMemo(
    () =>
      resolveLiveChartSelectedSeriesIds(
        persistedSelectedSeriesIds,
        allSeries,
        defaultSelectedSeriesIds,
      ),
    [allSeries, defaultSelectedSeriesIds, persistedSelectedSeriesIds],
  );
  const series = allSeries;

  // Compute visible X extent for stage timeline mapping
  const xExtent = useMemo<readonly [number, number] | null>(() => {
    let min = Number.POSITIVE_INFINITY;
    let max = Number.NEGATIVE_INFINITY;
    for (const s of overviewSeries) {
      for (const pt of s.points) {
        if (!Number.isFinite(pt.x)) continue;
        if (pt.x < min) min = pt.x;
        if (pt.x > max) max = pt.x;
      }
    }
    return Number.isFinite(min) && Number.isFinite(max) ? [min, max] : null;
  }, [overviewSeries]);

  const stages = useMemo(
    () => buildStageTimelineItems(context?.stageExecution, effectiveXAxisId, xExtent),
    [context?.stageExecution, effectiveXAxisId, xExtent],
  );

  const selectionHandlers = useMemo(
    () =>
      createLiveChartSelectionHandlers({
        descriptorId,
        selection,
        resolvePointDetails: (seriesId, pointIndex) => {
          const matchSeries =
            series.find((item) => item.id === seriesId) ??
            overviewSeries.find((item) => item.id === seriesId);
          if (!matchSeries) return null;
          const pt = matchSeries.points[pointIndex];
          if (!pt) return null;
          const stageMatch = stages.find(
            (st) =>
              st.xStart !== null &&
              st.xEnd !== null &&
              pt.x >= st.xStart &&
              pt.x <= st.xEnd,
          );
          return {
            seriesLabel: matchSeries.label || matchSeries.quantity,
            stageLabel: stageMatch?.label ?? null,
            unit: matchSeries.unit,
            xSI: pt.x,
            xUnit: matchSeries.xUnit,
            ySI: pt.y,
          };
        },
      }),
    [descriptorId, overviewSeries, selection, series, stages],
  );

  const presentationSnapshot = liveChartsPresentationSnapshot({
    energyData,
    tableView,
    useLegacyEnergyChannel,
  });
  const {
    error: presentationError,
    hasData: presentationHasData,
    isEmpty: presentationIsEmpty,
    requestedRevision: presentationRequestedRevision,
    status: presentationStatus,
    unsupportedReason: presentationUnsupportedReason,
    visibleRevision: presentationVisibleRevision,
  } = presentationSnapshot;
  // The presentation object feeds chart model memos downstream; rebuild it only
  // when one of its primitive inputs changes so unrelated renders keep its identity.
  const presentation = useMemo(
    () =>
      deriveLiveChartsPresentation({
        error: presentationError,
        hasData: presentationHasData,
        isEmpty: presentationIsEmpty,
        paused,
        requestedRevision: presentationRequestedRevision,
        status: presentationStatus,
        unsupportedReason: presentationUnsupportedReason,
        visibleRevision: presentationVisibleRevision,
      }),
    [
      paused,
      presentationError,
      presentationHasData,
      presentationIsEmpty,
      presentationRequestedRevision,
      presentationStatus,
      presentationUnsupportedReason,
      presentationVisibleRevision,
    ],
  );

  const viewMetadata = deriveLiveChartsViewMetadata({
    descriptorId,
    effectiveXAxisId,
    energyRange: energyAxisAndRange.range,
    tableColumns: tableView?.columns ?? null,
    tableRange: tableView?.range ?? descriptor.range,
    useLegacyEnergyChannel,
  });

  const viewActions = createLiveChartsViewActions({
    commandExportRequest,
    defaultSelectedSeriesIds,
    descriptorId,
    effectiveXAxisId,
    onExport,
    paused,
    preferences,
    range: descriptor.range,
    requestedExportRequest,
    requestedExportRequestId,
    series,
    setLocalExportState,
    setLocalFitRequest,
    useLegacyEnergyChannel,
  });

  // Publish lightweight Signal & Stage Browser metadata into liveChartsPublishedStore
  // so ExplorerModule's left-rail Live charts tab stays live-synced without extra fetches
  // or triggering re-renders in chart panes.
  const browserSourceSeries = overviewSeries.length > 0 ? overviewSeries : series;
  const browserItems = useMemo(
    () => liveChartSignalBrowserItems(browserSourceSeries),
    [browserSourceSeries],
  );
  const inOverviewView = viewTab === "overview" && overviewSeries.length > 0;
  const publishedSelectedIds = useMemo(() => {
    if (!inOverviewView) return selectedSeriesIds;
    const hiddenSet = new Set(overviewHiddenSeriesIds);
    return browserSourceSeries
      .filter((item) => !hiddenSet.has(item.id))
      .map((item) => item.id);
  }, [browserSourceSeries, inOverviewView, overviewHiddenSeriesIds, selectedSeriesIds]);

  const sparklinesBySeriesId = useMemo(
    () => buildSparklinesBySeriesId(browserSourceSeries, 24),
    [browserSourceSeries],
  );
  const recentRows = useMemo(
    () => buildRecentRows(chartTable, browserSourceSeries, effectiveXAxisId, 24),
    [browserSourceSeries, chartTable, effectiveXAxisId],
  );
  const resourceTotalRows = tableData.tableResource?.data?.total_rows;
  const publishedTotalRows: number | null =
    typeof resourceTotalRows === "number" && Number.isFinite(resourceTotalRows)
      ? resourceTotalRows
      : typeof chartTable?.totalRows === "number" && Number.isFinite(chartTable.totalRows)
        ? chartTable.totalRows
        : useLegacyEnergyChannel && energyData.resource.data
          ? energyData.resource.data.rows.length
          : null;
  const publishedTableId =
    tableData.tableResource?.data?.table_id ?? chartTable?.tableId ?? "default";
  const publishedTableRevision: string | number | null =
    tableData.tableResource?.data?.revision ??
    chartTable?.revision ??
    tableView?.revision ??
    (useLegacyEnergyChannel
      ? (energyData.resource.data?.revision ?? energyData.resource.revision)
      : null) ??
    null;
  const publishedDecimation: string | null = useLegacyEnergyChannel
    ? "none"
    : chartTable || tableData.tableResource?.data
      ? "minmax_lttb"
      : null;
  const publishedTMaxSI = useMemo<number | null>(() => {
    if (chartTable && chartTable.rowCount > 0) {
      const tColIdx = chartTable.columns.findIndex((col) =>
        isLiveChartTimeXAxisId(col.column_id),
      );
      if (tColIdx >= 0) {
        const lastVal =
          chartTable.values[(chartTable.rowCount - 1) * chartTable.columnCount + tColIdx];
        if (typeof lastVal === "number" && Number.isFinite(lastVal)) return lastVal;
      }
    }
    if (isLiveChartTimeXAxisId(effectiveXAxisId) && xExtent) {
      return xExtent[1];
    }
    return null;
  }, [chartTable, effectiveXAxisId, xExtent]);

  const hasRangeChangeCallback = Boolean(viewActions.onRangeChange);
  const hasSendWindowToFftCallback = Boolean(context?.onSendWindowToFft);

  const browserCallbacksRef = useRef<{
    onExport: (format: "csv" | "tsv" | "png") => void;
    onFit: () => void;
    onRangeChange: ((range: ChartRangePreference) => void) | null;
    onResetSeries: () => void;
    onResetStageRange: () => void;
    onSelectStageRange: (fromSI: number, toSI: number) => void;
    onSendWindowToFft: ((fromSI: number, toSI: number) => void) | null;
    onSeriesChange: (ids: string[]) => void;
    onToggleFollow: () => void;
    onXAxisChange: (id: string) => void;
  }>({
    onExport: () => undefined,
    onFit: () => undefined,
    onRangeChange: null,
    onResetSeries: () => undefined,
    onResetStageRange: () => undefined,
    onSelectStageRange: () => undefined,
    onSendWindowToFft: null,
    onSeriesChange: () => undefined,
    onToggleFollow: () => undefined,
    onXAxisChange: () => undefined,
  });
  useEffect(() => {
    browserCallbacksRef.current = {
      onExport: (format) => {
        viewActions.onExport(format);
      },
      onFit: () => {
        viewActions.onFit();
      },
      onRangeChange: viewActions.onRangeChange ?? null,
      onResetSeries: () => {
        liveChartsUiStore.clearOverviewHiddenSeries();
        viewActions.onResetSeries();
      },
      onResetStageRange: () => {
        viewActions.onFit();
      },
      onSelectStageRange: (fromSI: number, toSI: number) => {
        viewActions.onRangeSelected(fromSI, toSI);
      },
      onSendWindowToFft: context?.onSendWindowToFft ?? null,
      onSeriesChange: (nextIds: string[]) => {
        if (inOverviewView) {
          const nextSet = new Set(nextIds);
          const nextHidden = browserSourceSeries
            .filter((item) => !nextSet.has(item.id))
            .map((item) => item.id);
          liveChartsUiStore.setOverviewHiddenSeriesIds(nextHidden);
          return;
        }
        viewActions.onSeriesChange(nextIds);
      },
      onToggleFollow: () => {
        viewActions.onToggleFollow();
      },
      onXAxisChange: (id: string) => {
        viewActions.onXAxisChange(id);
      },
    };
  });
  const stableBrowserSeriesChange = useCallback((ids: string[]) => {
    browserCallbacksRef.current.onSeriesChange(ids);
  }, []);
  const stableBrowserResetSeries = useCallback(() => {
    browserCallbacksRef.current.onResetSeries();
  }, []);
  const stableBrowserSelectStageRange = useCallback((fromSI: number, toSI: number) => {
    browserCallbacksRef.current.onSelectStageRange(fromSI, toSI);
  }, []);
  const stableBrowserResetStageRange = useCallback(() => {
    browserCallbacksRef.current.onResetStageRange();
  }, []);
  const stableBrowserXAxisChange = useCallback((id: string) => {
    browserCallbacksRef.current.onXAxisChange(id);
  }, []);
  const stableBrowserRangeChange = useCallback((range: ChartRangePreference) => {
    browserCallbacksRef.current.onRangeChange?.(range);
  }, []);
  const stableBrowserExport = useCallback((format: "csv" | "tsv" | "png") => {
    browserCallbacksRef.current.onExport(format);
  }, []);
  const stableBrowserFit = useCallback(() => {
    browserCallbacksRef.current.onFit();
  }, []);
  const stableBrowserToggleFollow = useCallback(() => {
    browserCallbacksRef.current.onToggleFollow();
  }, []);
  const stableBrowserSendWindowToFft = useCallback((fromSI: number, toSI: number) => {
    browserCallbacksRef.current.onSendWindowToFft?.(fromSI, toSI);
  }, []);

  const pausedNewCount = paused ? (context?.pausedNewCount ?? 0) : 0;
  useEffect(() => {
    const snapshot: LiveChartsPublishedSnapshot = {
      decimation: publishedDecimation,
      descriptorId,
      isFollowing: !paused,
      items: browserItems,
      mounted: true,
      onExport: stableBrowserExport,
      onFit: stableBrowserFit,
      onRangeChange: hasRangeChangeCallback ? stableBrowserRangeChange : null,
      onResetSeries: stableBrowserResetSeries,
      onResetStageRange: stableBrowserResetStageRange,
      onSelectStageRange: stableBrowserSelectStageRange,
      onSendWindowToFft: hasSendWindowToFftCallback ? stableBrowserSendWindowToFft : null,
      onSeriesChange: stableBrowserSeriesChange,
      onToggleFollow: stableBrowserToggleFollow,
      onXAxisChange: stableBrowserXAxisChange,
      pausedNewCount,
      rangeMode: viewMetadata.range.mode,
      recentRows,
      selectedSeriesIds: publishedSelectedIds,
      sparklinesBySeriesId,
      stages,
      tMaxSI: publishedTMaxSI,
      tableId: publishedTableId,
      tableRevision: publishedTableRevision,
      totalRows: publishedTotalRows,
      xAxisId: effectiveXAxisId,
      xAxisOptions: viewMetadata.xAxisOptions,
    };
    liveChartsUiStore.publishSnapshot(snapshot);
  }, [
    browserItems,
    descriptorId,
    effectiveXAxisId,
    hasRangeChangeCallback,
    hasSendWindowToFftCallback,
    paused,
    pausedNewCount,
    publishedDecimation,
    publishedSelectedIds,
    publishedTMaxSI,
    publishedTableId,
    publishedTableRevision,
    publishedTotalRows,
    recentRows,
    sparklinesBySeriesId,
    stableBrowserExport,
    stableBrowserFit,
    stableBrowserRangeChange,
    stableBrowserResetSeries,
    stableBrowserResetStageRange,
    stableBrowserSelectStageRange,
    stableBrowserSendWindowToFft,
    stableBrowserSeriesChange,
    stableBrowserToggleFollow,
    stableBrowserXAxisChange,
    stages,
    viewMetadata.range.mode,
    viewMetadata.xAxisOptions,
  ]);
  useEffect(() => {
    return () => {
      liveChartsUiStore.clearPublished();
    };
  }, []);

  return {
    ...viewActions,
    ...selectionHandlers,
    activeStudyModules: context?.activeStudyModules ?? EMPTY_ACTIVE_STUDY_MODULES,
    descriptorId,
    exportErrorFormat,
    fitRequest,
    fmrSeries: context?.fmrSeries ?? [],
    hysteresisMetricsLabel: context?.hysteresisMetricsLabel ?? null,
    hysteresisSeries: context?.hysteresisSeries ?? [],
    initialRange,
    isFollowing: !paused,
    onOpen2dSplit: context?.onOpen2dSplit,
    onPinToQuickChart: context?.onPinToQuickChart,
    onSendWindowToFft: context?.onSendWindowToFft,
    overviewSeries,
    pausedNewCount,
    presentation,
    requestedExportRequest,
    selectedSeriesIds,
    series,
    stages,
    unifiedEnergyActive: unifiedEnergyAvailable,
    ...viewMetadata,
  };
}

function commandExportRequestFromAction(
  action: LiveChartsCommandAction | null,
): LiveChartsExportRequest | null {
  if (action?.kind !== "export") return null;
  return {
    format: action.format,
    requestId: action.requestId ?? `live-charts-command-export-${action.format}`,
  };
}

function buildLiveChartsTableSeries(
  table: ReturnType<typeof useLiveTableData>["table"],
  rowsFailed: boolean,
  xAxisId: string,
): ChartSeries[] {
  if (!table) return [];
  return buildScalarChartSeries(
    {
      ...table,
      valueAt: (rowIndex, columnIndex) =>
        table.values[rowIndex * table.columnCount + columnIndex],
    },
    {
      dataRevision: table.seriesRevision ?? table.revision,
      status: rowsFailed ? "error" : "ready",
      tableId: "default",
      unitLayout: "split-panes",
      xAxisId,
      yAxisIds: table.columns.reduce<string[]>((ids, column) => {
        if (column.column_id !== xAxisId) ids.push(column.column_id);
        return ids;
      }, []),
    },
  );
}

interface LiveChartTableView {
  archived: boolean;
  columns: ReturnType<typeof useLiveTableData>["columns"]["data"];
  descriptorId: LiveChartPresetId;
  error: Error | null;
  range: ReturnType<typeof useLiveTableData>["range"];
  revision: string | number | null;
  scope: string | null;
  status: ReturnType<typeof useLiveTableData>["rows"]["status"];
  table: ReturnType<typeof useLiveTableData>["table"];
  unsupportedReason: string | null;
  xAxisId: string;
}

interface LiveChartsPresentationSnapshot {
  error: Error | null;
  hasData: boolean;
  isEmpty: boolean;
  requestedRevision: string | number | null;
  status: ChartResourceSnapshot<unknown>["status"];
  unsupportedReason: string | null;
  visibleRevision: string | number | null;
}

function liveChartsPresentationSnapshot({
  energyData,
  tableView,
  useLegacyEnergyChannel,
}: {
  energyData: ReturnType<typeof useLiveEnergyData>;
  tableView: LiveChartTableView | null;
  useLegacyEnergyChannel: boolean;
}): LiveChartsPresentationSnapshot {
  if (useLegacyEnergyChannel) {
    const { data, error, revision, status } = energyData.resource;
    return {
      error,
      hasData: data !== null,
      isEmpty: data?.rows.length === 0,
      requestedRevision: revision,
      status,
      unsupportedReason: null,
      visibleRevision: data?.revision ?? null,
    };
  }
  if (tableView?.archived && tableView.table) {
    const revision = tableView.table.seriesRevision ?? tableView.table.revision;
    return {
      error: null,
      hasData: true,
      isEmpty: tableView.table.rowCount === 0,
      requestedRevision: revision,
      status: "ready",
      unsupportedReason: null,
      visibleRevision: revision,
    };
  }

  return {
    error: tableView?.error ?? null,
    hasData: Boolean(tableView?.table),
    isEmpty: tableView?.table?.rowCount === 0,
    requestedRevision: tableView?.revision ?? null,
    status: tableView?.unsupportedReason
      ? "unsupported"
      : (tableView?.status ?? "idle"),
    unsupportedReason: tableView?.unsupportedReason ?? null,
    visibleRevision: tableView?.table?.revision ?? null,
  };
}

function deriveLiveChartsPresentation({
  paused,
  ...snapshot
}: LiveChartsPresentationSnapshot & { paused: boolean }): ChartDataPresentationState {
  return deriveChartPresentationState(
    {
      content: snapshot.isEmpty ? "empty" : undefined,
      // Only presence matters to the presentation state; the payload itself is not read.
      data: snapshot.hasData ? true : null,
      error: snapshot.error,
      requestedRevision: snapshot.requestedRevision,
      status: snapshot.status,
      unsupportedReason: snapshot.unsupportedReason,
      visibleRevision: snapshot.visibleRevision,
    },
    { latestKnownRevision: snapshot.requestedRevision, paused },
  );
}

function deriveLiveChartsViewMetadata({
  descriptorId,
  effectiveXAxisId,
  energyRange,
  tableRange,
  tableColumns,
  useLegacyEnergyChannel,
}: {
  descriptorId: LiveChartPresetId;
  effectiveXAxisId: string;
  energyRange: LiveChartTableView["range"];
  tableRange: LiveChartTableView["range"];
  tableColumns: LiveChartTableView["columns"];
  useLegacyEnergyChannel: boolean;
}) {
  return {
    range: useLegacyEnergyChannel ? energyRange : tableRange,
    title: liveChartPreset(descriptorId).title,
    xAxisId: effectiveXAxisId,
    xAxisLabel: liveChartsXAxisLabel(effectiveXAxisId),
    xAxisOptions: useLegacyEnergyChannel
      ? [
          {
            id: effectiveXAxisId,
            label: effectiveXAxisId === "step" ? "Step" : "Time (s)",
          },
        ]
      : liveChartXAxisOptions(tableColumns ?? []),
  };
}

function liveChartsXAxisLabel(xAxisId: string): string {
  if (xAxisId === "t" || xAxisId === "time") return "Time";
  if (xAxisId === "step") return "Step";
  return xAxisId;
}

function createLiveChartsViewActions({
  commandExportRequest,
  defaultSelectedSeriesIds,
  descriptorId,
  effectiveXAxisId,
  onExport,
  paused,
  preferences,
  range,
  requestedExportRequest,
  requestedExportRequestId,
  series,
  setLocalExportState,
  setLocalFitRequest,
  useLegacyEnergyChannel,
}: {
  commandExportRequest: LiveChartsExportRequest | null;
  defaultSelectedSeriesIds: readonly string[];
  descriptorId: LiveChartPresetId;
  effectiveXAxisId: string;
  onExport: (format: LiveChartsExportRequest["format"]) => void;
  paused: boolean;
  preferences: LiveChartPreferencesActions;
  range: ChartRangePreference;
  requestedExportRequest: LiveChartsExportRequest | null;
  requestedExportRequestId: string | null;
  series: readonly ChartSeries[];
  setLocalExportState: LiveChartsStateSetter<LiveChartsLocalExportState>;
  setLocalFitRequest: LiveChartsStateSetter<number>;
  useLegacyEnergyChannel: boolean;
}) {
  const resetToAutoRange = () => {
    // LC-09: Fit resets BOTH ECharts zoom AND server-side fixed range + manual Y1/Y2 bounds!
    liveChartsWorkspaceStore.clearRange();
    liveChartsUiStore.resetAllAxes();
    if (range.mode === "fixed") {
      if (useLegacyEnergyChannel) {
        liveChartPreferencesStore.updateDescriptor(descriptorId, () => ({
          range: { mode: "follow" },
          xAxisId: effectiveXAxisId,
        }));
      } else {
        preferences.setDescriptorRange(descriptorId, { mode: "follow" });
      }
    }
    setLocalFitRequest((value) => value + 1);
  };

  return {
    onDescriptorChange: (next: LiveChartPresetId) => {
      liveChartsWorkspaceStore.setSelectedDescriptorId(next);
    },
    onExport,
    onFit: resetToAutoRange,
    onRangeSelected: (fromSI: number, toSI: number) => {
      if (!useLegacyEnergyChannel && !isLiveChartServerXAxisId(effectiveXAxisId)) return;
      if (!Number.isFinite(fromSI) || !Number.isFinite(toSI) || fromSI === toSI) return;
      const lo = Math.min(fromSI, toSI);
      const hi = Math.max(fromSI, toSI);
      liveChartsWorkspaceStore.setRange({ fromSI: lo, toSI: hi });
      const nextRange = { mode: "fixed" as const, fromSI: lo, toSI: hi };
      if (useLegacyEnergyChannel) {
        liveChartPreferencesStore.updateDescriptor(descriptorId, () => ({
          range: nextRange,
          xAxisId: effectiveXAxisId,
        }));
      } else {
        preferences.setDescriptorRange(descriptorId, nextRange);
      }
    },
    onSeriesChange: (ids: string[]) =>
      preferences.setDescriptorSelectedSeriesIds(descriptorId, ids),
    onResetSeries: () => {
      const defaults = resolveLiveChartSelectedSeriesIds(
        defaultSelectedSeriesIds,
        series,
        defaultSelectedSeriesIds,
      );
      preferences.setDescriptorSelectedSeriesIds(descriptorId, defaults);
    },
    onRequestedExportHandled: () => {
      if (
        commandExportRequest &&
        isCurrentExportCommand(commandExportRequest.requestId)
      ) {
        clearLiveChartsExportError(setLocalExportState);
        liveChartsCommandRequests.complete();
      } else if (!commandExportRequest && requestedExportRequestId) {
        setLocalExportState((current) =>
          current.request?.requestId === requestedExportRequestId
            ? { errorFormat: null, request: null }
            : current,
        );
      }
    },
    onRequestedExportFailed: () => {
      if (
        commandExportRequest &&
        isCurrentExportCommand(commandExportRequest.requestId)
      ) {
        liveChartsCommandRequests.fail();
      } else if (
        !commandExportRequest &&
        requestedExportRequest &&
        requestedExportRequestId
      ) {
        setLocalExportState((current) =>
          current.request?.requestId === requestedExportRequestId
            ? { errorFormat: requestedExportRequest.format, request: null }
            : current,
        );
      }
    },
    onToggleFollow: () =>
      preferences.setDescriptorLiveMode(
        descriptorId,
        paused ? "following" : "paused",
      ),
    onResumeFollow: () => {
      liveChartsWorkspaceStore.clearRange();
      liveChartsUiStore.resetAllAxes();
      preferences.setDescriptorLiveMode(descriptorId, "following");
      if (range.mode === "fixed") {
        preferences.setDescriptorRange(descriptorId, { mode: "follow" });
      }
      setLocalFitRequest((value) => value + 1);
    },
    onXAxisChange: (id: string) => {
      if (!isLiveChartServerXAxisId(id)) return;
      liveChartsWorkspaceStore.clearRange();
      liveChartsUiStore.resetAllAxes();
      liveChartPreferencesStore.updateDescriptor(descriptorId, () => ({
        range: { mode: "follow" },
        xAxisId: id,
      }));
      setLocalFitRequest((value) => value + 1);
    },
    onRangeChange: useLegacyEnergyChannel
      ? undefined
      : (nextRange: ChartRangePreference) => {
          liveChartsWorkspaceStore.clearRange();
          liveChartsUiStore.setXDomain(null);
          preferences.setDescriptorRange(
            descriptorId,
            normalizeLiveChartRangeForXAxis(nextRange, effectiveXAxisId),
          );
          setLocalFitRequest((value) => value + 1);
        },
  };
}

function clearLiveChartsExportError(
  setLocalExportState: LiveChartsStateSetter<LiveChartsLocalExportState>,
): void {
  setLocalExportState((current) =>
    current.errorFormat === null ? current : { ...current, errorFormat: null },
  );
}

function applyLiveChartsCommand({
  action,
  descriptorId,
  preferences,
  range,
  setLocalExportState,
  useLegacyEnergyChannel,
  xAxisId,
}: {
  action: Exclude<
    NonNullable<ReturnType<typeof liveChartsCommandRequests.getSnapshot>>,
    null
  >;
  descriptorId: string;
  preferences: LiveChartPreferencesActions;
  range: ChartRangePreference;
  setLocalExportState: LiveChartsStateSetter<LiveChartsLocalExportState>;
  useLegacyEnergyChannel: boolean;
  xAxisId: string;
}): void {
  if (action.kind === "export") {
    clearLiveChartsExportError(setLocalExportState);
    return;
  }
  if (action.kind === "fit") {
    liveChartsWorkspaceStore.clearRange();
    liveChartsUiStore.resetAllAxes();
    if (range.mode === "fixed") {
      if (useLegacyEnergyChannel) {
        liveChartPreferencesStore.updateDescriptor(descriptorId, () => ({
          range: { mode: "follow" },
          xAxisId,
        }));
      } else {
        preferences.setDescriptorRange(descriptorId, { mode: "follow" });
      }
    }
    liveChartsCommandRequests.complete();
    return;
  }
  if (action.kind === "set-live-mode") {
    if (!action.descriptorId || action.descriptorId === descriptorId) {
      preferences.setDescriptorLiveMode(descriptorId, action.liveMode);
    }
    liveChartsCommandRequests.complete();
    return;
  }
  if (action.kind === "set-selected-series") {
    if (action.descriptorId === descriptorId) {
      preferences.setDescriptorSelectedSeriesIds(
        descriptorId,
        action.selectedSeriesIds,
      );
    }
    liveChartsCommandRequests.complete();
    return;
  }
  if (action.kind === "set-range") {
    if (action.descriptorId === descriptorId) {
      const nextRange = normalizeLiveChartRangeForXAxis(action.range, xAxisId);
      if (nextRange.mode === "fixed") {
        liveChartsWorkspaceStore.setRange({
          fromSI: nextRange.fromSI,
          toSI: nextRange.toSI,
        });
      } else {
        liveChartsWorkspaceStore.clearRange();
        liveChartsUiStore.setXDomain(null);
      }
      if (useLegacyEnergyChannel) {
        liveChartPreferencesStore.updateDescriptor(descriptorId, () => ({
          range: nextRange,
          xAxisId,
        }));
      } else {
        preferences.setDescriptorRange(descriptorId, nextRange);
      }
    }
    liveChartsCommandRequests.complete();
    return;
  }
  liveChartsWorkspaceStore.setSelectedDescriptorId(action.descriptorId);
  if (
    action.descriptorId === "magnetization" ||
    action.descriptorId === "energy" ||
    action.descriptorId === "convergence" ||
    action.descriptorId === "custom"
  ) {
    liveChartsUiStore.setViewTab(action.descriptorId);
  }
  liveChartsCommandRequests.complete();
}

function isCurrentExportCommand(requestId: string): boolean {
  const action = liveChartsCommandRequests.getSnapshot();
  return action?.kind === "export" && action.requestId === requestId;
}

function buildSparklinesBySeriesId(
  seriesList: readonly ChartSeries[],
  maxPoints: number,
): Readonly<Record<string, readonly number[]>> {
  const result: Record<string, readonly number[]> = {};
  for (const item of seriesList) {
    const pts = item.points;
    const count = pts.length;
    if (count === 0) {
      result[item.id] = [];
      continue;
    }
    if (count <= maxPoints) {
      const values: number[] = [];
      for (let i = 0; i < count; i += 1) {
        const y = pts[i]!.y;
        if (Number.isFinite(y)) values.push(y);
      }
      result[item.id] = values;
      continue;
    }
    const sampled: number[] = [];
    for (let i = 0; i < maxPoints; i += 1) {
      const idx = Math.round((i * (count - 1)) / (maxPoints - 1));
      const y = pts[idx]!.y;
      if (Number.isFinite(y)) sampled.push(y);
    }
    result[item.id] = sampled;
  }
  return result;
}

function buildRecentRows(
  table: ReturnType<typeof useLiveTableData>["table"],
  seriesList: readonly ChartSeries[],
  xAxisId: string,
  maxRows: number,
): readonly LiveChartRecentRow[] {
  if (table && table.rowCount > 0 && table.columnCount > 0) {
    const stepColIdx = table.columns.findIndex((col) => col.column_id === "step");
    const tColIdx = table.columns.findIndex((col) => isLiveChartTimeXAxisId(col.column_id));
    const rows: LiveChartRecentRow[] = [];
    const startIdx = Math.max(0, table.rowCount - maxRows);
    for (let rowIdx = table.rowCount - 1; rowIdx >= startIdx; rowIdx -= 1) {
      const baseOffset = rowIdx * table.columnCount;
      const rawStep = stepColIdx >= 0 ? table.values[baseOffset + stepColIdx] : undefined;
      const rawT = tColIdx >= 0 ? table.values[baseOffset + tColIdx] : undefined;
      const values: Record<string, number> = {};
      for (let colIdx = 0; colIdx < table.columns.length; colIdx += 1) {
        if (colIdx === stepColIdx || colIdx === tColIdx) continue;
        const col = table.columns[colIdx]!;
        const val = table.values[baseOffset + colIdx];
        if (typeof val === "number" && Number.isFinite(val)) {
          values[col.column_id] = val;
        }
      }
      rows.push({
        step: typeof rawStep === "number" && Number.isFinite(rawStep) ? rawStep : null,
        tSI: typeof rawT === "number" && Number.isFinite(rawT) ? rawT : null,
        values,
      });
    }
    return rows;
  }

  // Fallback when only series arrays exist (e.g. legacy energy history).
  const first = seriesList.find((item) => item.points.length > 0);
  if (!first) return [];
  const count = first.points.length;
  const startIdx = Math.max(0, count - maxRows);
  const isTime = isLiveChartTimeXAxisId(xAxisId);
  const isStep = xAxisId === "step";
  const rows: LiveChartRecentRow[] = [];
  for (let i = count - 1; i >= startIdx; i -= 1) {
    const xVal = first.points[i]!.x;
    const values: Record<string, number> = {};
    for (const s of seriesList) {
      const pt = s.points[i];
      if (pt && Number.isFinite(pt.y)) {
        const key = s.columnId || s.quantity || s.id;
        values[key] = pt.y;
      }
    }
    rows.push({
      step: isStep && Number.isFinite(xVal) ? xVal : null,
      tSI: isTime && Number.isFinite(xVal) ? xVal : null,
      values,
    });
  }
  return rows;
}

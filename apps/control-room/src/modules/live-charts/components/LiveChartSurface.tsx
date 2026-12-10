"use client";

import { Activity, LayoutGrid, PlusCircle } from "lucide-react";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent as ReactDragEvent,
} from "react";

import { exportChartData } from "@/shared/analysis-charts/chartExport";
import type {
  ChartDeltaCursors,
  ChartStageMarker,
} from "@/shared/analysis-charts/chartRenderer";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

import {
  canonicalLiveChartColumnKey,
  liveChartExportModel,
  liveChartPhysicsSymbol,
} from "../liveChartsPresentation";
import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
  type LiveChartWindowId,
} from "../liveChartsUiStore";
import type { LiveChartsViewProps } from "../liveChartsViewTypes";
import { LiveChartDeltaStrip } from "./LiveChartDeltaStrip";
import { LiveChartMinimapBrush } from "./LiveChartMinimapBrush";
import { LiveChartPaneCard } from "./LiveChartPaneCard";
import { LiveChartSnapOverlay } from "./LiveChartSnapOverlay";
import { readLiveChartSnapGeometry } from "./liveChartsSnapStage";
import { LiveChartStageRibbon } from "./LiveChartStageRibbon";
import {
  buildOverviewPaneSlices,
  liveChartPaneModels,
} from "./LiveChartSurface.model";
import {
  computeLiveChartSnapTarget,
  type LiveChartSnapCardRect,
  type LiveChartSnapTarget,
} from "./liveChartsSnapLayout";

export type LiveChartSurfaceProps = Omit<
  Pick<
    LiveChartsViewProps,
    | "activeStudyModules"
    | "descriptorId"
    | "exportErrorFormat"
    | "fitRequest"
    | "fmrSeries"
    | "hysteresisMetricsLabel"
    | "hysteresisSeries"
    | "initialRange"
    | "onChartSelected"
    | "onExport"
    | "onFit"
    | "onOpen2dSplit"
    | "onPointSelected"
    | "onRangeSelected"
    | "onRequestedExportFailed"
    | "onRequestedExportHandled"
    | "onSendWindowToFft"
    | "onSeriesChange"
    | "overviewSeries"
    | "presentation"
    | "requestedExportRequest"
    | "selectedSeriesIds"
    | "series"
    | "stages"
    | "title"
    | "xAxisId"
    | "xAxisLabel"
  >,
  "descriptorId" | "onFit"
> & {
  descriptorId?: LiveChartsViewProps["descriptorId"];
  onFit?: LiveChartsViewProps["onFit"];
};

const SYNC_GROUP_ID = "live-charts-sync";

function computeXExtent(
  seriesList: readonly ChartSeries[],
): readonly [number, number] | null {
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  for (const s of seriesList) {
    for (const pt of s.points) {
      if (!Number.isFinite(pt.x)) continue;
      if (pt.x < min) min = pt.x;
      if (pt.x > max) max = pt.x;
    }
  }
  return Number.isFinite(min) && Number.isFinite(max) ? [min, max] : null;
}

function snapTargetsEquivalent(
  left: LiveChartSnapTarget | null,
  right: LiveChartSnapTarget | null,
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  return (
    left.kind === right.kind &&
    left.targetId === right.targetId &&
    Math.round(left.rect.left) === Math.round(right.rect.left) &&
    Math.round(left.rect.top) === Math.round(right.rect.top) &&
    Math.round(left.rect.width) === Math.round(right.rect.width) &&
    Math.round(left.rect.height) === Math.round(right.rect.height)
  );
}

function parseChannelTransfer(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.startsWith("pane:")) return null;
  return trimmed.startsWith("channel:")
    ? trimmed.slice("channel:".length)
    : trimmed;
}

function paneCodeForSlice(id: LiveChartWindowId, index: number): string {
  switch (id) {
    case "mag":
      return "P1";
    case "energy":
      return "P2";
    case "conv":
      return "P3";
    case "dt":
      return "P4";
    case "hysteresis":
      return "HY";
    case "fmr":
      return "FM";
    default: {
      const match = /^custom:(p\d+)$/i.exec(id);
      return match?.[1] ? match[1].toUpperCase() : `P${index + 1}`;
    }
  }
}

export function LiveChartSurface({
  activeStudyModules,
  descriptorId,
  exportErrorFormat,
  fitRequest,
  fmrSeries = [],
  hysteresisMetricsLabel = null,
  hysteresisSeries = [],
  initialRange = null,
  onChartSelected,
  onFit,
  onOpen2dSplit,
  onPointSelected,
  onRangeSelected,
  onRequestedExportFailed,
  onRequestedExportHandled,
  onSendWindowToFft,
  onSeriesChange,
  overviewSeries,
  presentation,
  requestedExportRequest,
  selectedSeriesIds,
  series,
  stages = [],
  title,
  xAxisId = "t",
  xAxisLabel,
}: LiveChartSurfaceProps) {
  const uiState = useLiveChartsUiSelector((state) => state);
  const {
    cursorAFrac,
    cursorBFrac,
    customPanes,
    deltaEnabled,
    draggingChannelId,
    draggingPaneId,
    focusedPaneId,
    focusedWindowId,
    gridCols,
    layoutMode,
    overviewHiddenSeriesIds,
    paneOrder,
    paneSpans,
    panes,
    splitPrimaryPaneId,
    stageMarkersEnabled,
    viewTab,
    visiblePaneIds,
    xDomain,
  } = uiState;

  const stageRef = useRef<HTMLDivElement | null>(null);
  const activeSnapRef = useRef<LiveChartSnapTarget | null>(null);
  const [activeSnap, setActiveSnap] = useState<LiveChartSnapTarget | null>(null);
  const [newPaneDropActive, setNewPaneDropActive] = useState(false);

  const handleFit = onFit ?? (() => liveChartsUiStore.resetAllAxes());

  const isHysteresisView =
    viewTab === "hysteresis" && Boolean(activeStudyModules?.hysteresis);
  const isFmrView = viewTab === "fmr" && Boolean(activeStudyModules?.fmr);
  const isSpecialStudyView = isHysteresisView || isFmrView;

  const effectiveFocusedId: LiveChartWindowId | null =
    focusedWindowId ?? focusedPaneId;

  // Use studio multi-window overview when viewTab === "overview" AND unified
  // `overviewSeries` is supplied by the controller (keeps standalone unit-pane
  // surface tests backward-compatible).
  const overviewCandidateSeries = useMemo(
    () => overviewSeries ?? [],
    [overviewSeries],
  );
  const inOverviewMode =
    !isSpecialStudyView &&
    viewTab === "overview" &&
    overviewCandidateSeries.length > 0;

  const { overviewSlices, snapWindows } = useMemo(() => {
    if (!inOverviewMode) return { overviewSlices: [], snapWindows: undefined };
    const input = {
      allSeries: overviewCandidateSeries, customPanes, focusedPaneId, focusedWindowId,
      hiddenSeriesIds: overviewHiddenSeriesIds, layoutMode, paneOrder, paneSpans, panes, visiblePaneIds, xAxisLabel,
    };
    const overviewSlices = buildOverviewPaneSlices(input);
    // Snap exits focus mode. Both pointer and keyboard need the resulting overview's actual panes.
    const windows = effectiveFocusedId ? buildOverviewPaneSlices({
      ...input, focusedPaneId: null, focusedWindowId: null,
      visiblePaneIds: [...visiblePaneIds, effectiveFocusedId],
    }) : overviewSlices;
    return { overviewSlices, snapWindows: JSON.stringify(windows.map((pane) => pane.windowId)) };
  }, [
    customPanes, effectiveFocusedId, focusedPaneId, focusedWindowId, inOverviewMode, layoutMode,
    overviewCandidateSeries, overviewHiddenSeriesIds, paneOrder, paneSpans, panes, visiblePaneIds, xAxisLabel,
  ]);
  const useOverviewMode = inOverviewMode && overviewSlices.length > 0;
  const allOverviewWindowsHidden = inOverviewMode && overviewSlices.length === 0;

  // Unit-separated pane models for focused presets (`<m>`, `E`, `τ`, `Custom`)
  // or standalone `<LiveChartSurface />` callers.
  const unitPanes = useMemo(
    () =>
      !isSpecialStudyView && !inOverviewMode
        ? liveChartPaneModels({
            descriptorId,
            selectedSeriesIds,
            series,
            title,
            xAxisLabel,
          })
        : [],
    [
      descriptorId,
      inOverviewMode,
      isSpecialStudyView,
      selectedSeriesIds,
      series,
      title,
      xAxisLabel,
    ],
  );

  const activeSeriesForTools = useMemo(() => {
    if (isHysteresisView) return hysteresisSeries;
    if (isFmrView) return fmrSeries;
    if (useOverviewMode) {
      return overviewSlices.flatMap((slice) => slice.visibleSeries);
    }
    const selectedSet = new Set(selectedSeriesIds);
    return series.filter((item) => selectedSet.has(item.id));
  }, [
    fmrSeries,
    hysteresisSeries,
    isFmrView,
    isHysteresisView,
    overviewSlices,
    selectedSeriesIds,
    series,
    useOverviewMode,
  ]);

  const xExtent = useMemo(
    () =>
      computeXExtent(
        inOverviewMode ? overviewCandidateSeries : activeSeriesForTools,
      ),
    [activeSeriesForTools, inOverviewMode, overviewCandidateSeries],
  );

  const xUnit = useMemo(() => {
    const source = inOverviewMode ? overviewCandidateSeries : series;
    return (
      source.find((item) => item.xUnit)?.xUnit ??
      (xAxisId === "step" ? "1" : "s")
    );
  }, [inOverviewMode, overviewCandidateSeries, series, xAxisId]);

  const stageMarkers = useMemo<readonly ChartStageMarker[] | undefined>(() => {
    if (!stageMarkersEnabled || isSpecialStudyView || stages.length === 0) {
      return undefined;
    }
    const markers: ChartStageMarker[] = [];
    for (let idx = 1; idx < stages.length; idx += 1) {
      const stage = stages[idx]!;
      if (stage.xStart !== null && Number.isFinite(stage.xStart)) {
        markers.push({
          label: stage.shortLabel,
          stageName: stage.label,
          x: stage.xStart,
          ...(stage.xEnd !== null && Number.isFinite(stage.xEnd)
            ? { xEnd: stage.xEnd }
            : {}),
        });
      }
    }
    return markers.length > 0 ? markers : undefined;
  }, [isSpecialStudyView, stageMarkersEnabled, stages]);

  const deltaCursors = useMemo<ChartDeltaCursors | null>(() => {
    if (!deltaEnabled || isSpecialStudyView || !xExtent) return null;
    const span = xExtent[1] - xExtent[0];
    if (!Number.isFinite(span) || span <= 0) return null;
    return {
      a: xExtent[0] + cursorAFrac * span,
      b: xExtent[0] + cursorBFrac * span,
      enabled: true,
    };
  }, [cursorAFrac, cursorBFrac, deltaEnabled, isSpecialStudyView, xExtent]);

  const exportRequest = requestedExportRequest ?? null;
  const completedPngPanes = useRef(new Set<string>());
  const pngRequestHandled = useRef<string | null>(null);
  const failedPngRequest = useRef<string | null>(null);
  const handledDataExport = useRef<string | null>(null);
  const activePngRequestId =
    exportRequest?.format === "png" ? exportRequest.requestId : null;

  const expectedPngPaneKeys = useMemo(() => {
    if (isHysteresisView) return hysteresisSeries.length > 0 ? ["hysteresis"] : [];
    if (isFmrView) return fmrSeries.length > 0 ? ["fmr"] : [];
    if (useOverviewMode) {
      return overviewSlices
        .filter((slice) => !slice.isCustom || slice.allSeries.length > 0)
        .map((slice) => slice.windowId);
    }
    return unitPanes.map((item) => item.pane.unit);
  }, [
    fmrSeries.length,
    hysteresisSeries.length,
    isFmrView,
    isHysteresisView,
    overviewSlices,
    unitPanes,
    useOverviewMode,
  ]);

  const dataExportModel = useMemo(
    () =>
      liveChartExportModel(
        activeSeriesForTools,
        title,
        xAxisLabel,
        presentation,
      ),
    [activeSeriesForTools, presentation, title, xAxisLabel],
  );

  useEffect(() => {
    if (!exportRequest) {
      completedPngPanes.current.clear();
      pngRequestHandled.current = null;
      failedPngRequest.current = null;
      handledDataExport.current = null;
      return;
    }
    if (exportRequest.format === "png") {
      if (expectedPngPaneKeys.length === 0) {
        if (pngRequestHandled.current !== exportRequest.requestId) {
          pngRequestHandled.current = exportRequest.requestId;
          onRequestedExportHandled();
        }
        return;
      }
      if (
        pngRequestHandled.current !== exportRequest.requestId &&
        expectedPngPaneKeys.every((key) =>
          completedPngPanes.current.has(`${exportRequest.requestId}:${key}`),
        )
      ) {
        pngRequestHandled.current = exportRequest.requestId;
        onRequestedExportHandled();
      }
      return;
    }
    if (handledDataExport.current === exportRequest.requestId) return;
    let exported = true;
    if (activeSeriesForTools.some((item) => item.points.length > 0)) {
      exported = exportChartData(dataExportModel, exportRequest.format);
    }
    // An empty selection also acknowledges a command, so it cannot block the queue.
    handledDataExport.current = exportRequest.requestId;
    if (exported) onRequestedExportHandled();
    else acknowledgeExportFailure(onRequestedExportFailed, onRequestedExportHandled);
  }, [
    activeSeriesForTools,
    dataExportModel,
    expectedPngPaneKeys,
    exportRequest,
    onRequestedExportFailed,
    onRequestedExportHandled,
  ]);

  const handlePanePngHandled = (paneToken: string) => {
    if (
      activePngRequestId === null ||
      failedPngRequest.current === activePngRequestId
    ) {
      return;
    }
    completedPngPanes.current.add(`${activePngRequestId}:${paneToken}`);
    if (
      pngRequestHandled.current !== activePngRequestId &&
      expectedPngPaneKeys.every((key) =>
        completedPngPanes.current.has(`${activePngRequestId}:${key}`),
      )
    ) {
      pngRequestHandled.current = activePngRequestId;
      onRequestedExportHandled();
    }
  };

  const handlePanePngFailed = () => {
    if (
      activePngRequestId === null ||
      failedPngRequest.current === activePngRequestId
    ) {
      return;
    }
    failedPngRequest.current = activePngRequestId;
    acknowledgeExportFailure(onRequestedExportFailed, onRequestedExportHandled);
  };

  // Single-container macOS Sequoia snap tiling controller (zero child dragleave flicker).
  const computeStageSnapTarget = (
    clientX: number,
    clientY: number,
    draggedId: LiveChartWindowId,
  ): LiveChartSnapTarget | null => {
    const stageEl = stageRef.current;
    if (!stageEl) return null;
    const geometry = readLiveChartSnapGeometry(stageEl);
    if (!geometry) return null;
    const sr = stageEl.getBoundingClientRect();
    const cardEls = stageEl.querySelectorAll<HTMLElement>("[data-pane-id]");
    const cardRects: LiveChartSnapCardRect[] = [];
    cardEls.forEach((el) => {
      const paneId = el.dataset.paneId as LiveChartWindowId | undefined;
      if (!paneId) return;
      const cr = el.getBoundingClientRect();
      cardRects.push({
        paneId,
        label: el.dataset.paneCode || paneId,
        title: el.dataset.paneTitle || paneId,
        rect: {
          left: cr.left,
          top: cr.top,
          width: cr.width,
          height: cr.height,
        },
      });
    });

    return computeLiveChartSnapTarget({
      clientX,
      clientY,
      stageRect: {
        left: sr.left,
        top: sr.top,
        width: sr.width,
        height: sr.height,
      },
      cardRects,
      draggingPaneId: draggedId,
      layout: { state: liveChartsUiStore.getSnapshot(), ...geometry },
    });
  };

  const clearSnapPreview = () => {
    activeSnapRef.current = null;
    setActiveSnap(null);
  };

  const handleStageDragOver = (event: ReactDragEvent<HTMLDivElement>) => {
    const draggedId = liveChartsUiStore.getSnapshot().draggingPaneId;
    if (!draggedId) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "move";
    const nextSnap = computeStageSnapTarget(
      event.clientX,
      event.clientY,
      draggedId,
    );
    if (!snapTargetsEquivalent(activeSnapRef.current, nextSnap)) {
      activeSnapRef.current = nextSnap;
      setActiveSnap(nextSnap);
    }
  };

  const handleStageDragLeave = (event: ReactDragEvent<HTMLDivElement>) => {
    if (!liveChartsUiStore.getSnapshot().draggingPaneId) return;
    if (
      event.relatedTarget instanceof Node &&
      event.currentTarget.contains(event.relatedTarget)
    ) {
      return;
    }
    clearSnapPreview();
  };

  const handleStageDrop = (event: ReactDragEvent<HTMLDivElement>) => {
    const draggedId = liveChartsUiStore.getSnapshot().draggingPaneId;
    if (!draggedId) return;
    event.preventDefault();
    const snap = computeStageSnapTarget(event.clientX, event.clientY, draggedId);
    clearSnapPreview();
    liveChartsUiStore.setDraggingPaneId(null);
    if (snap) {
      liveChartsUiStore.applySnapCommit(draggedId, snap);
    }
  };

  const handleNewPaneDragOver = (event: ReactDragEvent<HTMLDivElement>) => {
    if (!liveChartsUiStore.getSnapshot().draggingChannelId) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
    if (!newPaneDropActive) setNewPaneDropActive(true);
  };

  const handleNewPaneDragLeave = () => {
    if (newPaneDropActive) setNewPaneDropActive(false);
  };

  const handleNewPaneDrop = (event: ReactDragEvent<HTMLDivElement>) => {
    event.preventDefault();
    setNewPaneDropActive(false);
    const storeChannelId = liveChartsUiStore.getSnapshot().draggingChannelId;
    const transferChannelId = parseChannelTransfer(
      event.dataTransfer.getData("text/plain"),
    );
    const channelId = storeChannelId ?? transferChannelId;
    liveChartsUiStore.setDraggingChannelId(null);
    if (!channelId) return;

    const catalog = inOverviewMode ? overviewCandidateSeries : series;
    const normalized = channelId.trim().toLowerCase();
    const match = catalog.find(
      (entry) =>
        entry.id === channelId ||
        entry.columnId === channelId ||
        entry.quantity === channelId ||
        canonicalLiveChartColumnKey(entry) === normalized,
    );
    const titleLabel = match
      ? `${match.label || liveChartPhysicsSymbol(match).plain}`
      : undefined;
    liveChartsUiStore.addCustomPane([channelId], titleLabel);
  };

  const isSplitLayout =
    useOverviewMode &&
    effectiveFocusedId === null &&
    overviewSlices.length >= 2 &&
    (layoutMode === "split-left" || layoutMode === "split-right");

  const effectiveSplitPrimaryId: LiveChartWindowId | null = isSplitLayout
    ? overviewSlices.some((s) => s.windowId === splitPrimaryPaneId)
      ? splitPrimaryPaneId
      : (overviewSlices[0]?.windowId ?? null)
    : null;

  const gridMode:
    | "hero"
    | "stack"
    | "grid"
    | "split-left"
    | "split-right"
    | "single" = isSpecialStudyView
    ? "single"
    : useOverviewMode
      ? effectiveFocusedId !== null || overviewSlices.length <= 1
        ? "single"
        : layoutMode
      : unitPanes.length <= 1
        ? "single"
        : "stack";

  const gridColsAttr =
    gridMode === "single"
      ? "single"
      : gridMode === "stack"
        ? "1"
        : gridMode === "grid"
          ? String(gridCols)
          : "2";

  const splitGridStyle = isSplitLayout
    ? {
        gridTemplateRows: `repeat(${Math.max(1, overviewSlices.length - 1)}, minmax(175px, 1fr))`,
      }
    : undefined;

  const activeBrushRange: readonly [number, number] | null = xDomain
    ? xDomain
    : initialRange
      ? [initialRange.fromValue, initialRange.toValue]
      : null;

  const hasAnyPane = isHysteresisView
    ? true
    : isFmrView
      ? true
      : inOverviewMode
        ? overviewSlices.length > 0
        : unitPanes.length > 0;

  const dndMode = draggingPaneId
    ? "pane"
    : draggingChannelId
      ? "channel"
      : undefined;

  const effectiveActiveSnap = draggingPaneId ? activeSnap : null;

  return (
    <>
      {exportErrorFormat ? (
        <p className="fm-live-charts__export-error" role="alert">
          {exportErrorFormat.toUpperCase()} export failed. Try again.
        </p>
      ) : null}

      {!isSpecialStudyView ? (
        <LiveChartStageRibbon
          stages={stages}
          xAxisId={xAxisId}
          xExtent={xExtent}
          xUnit={xUnit}
          onResetStageRange={handleFit}
          onSelectStageRange={onRangeSelected}
        />
      ) : null}

      {!isSpecialStudyView ? (
        <LiveChartDeltaStrip
          energyDisplayUnit={panes.energy.displayUnitOverride}
          series={inOverviewMode ? overviewCandidateSeries : series}
          torqueDisplayUnit={panes.conv.displayUnitOverride}
          xAxisId={xAxisId}
          xExtent={xExtent}
          xUnit={xUnit}
          onSendWindowToFft={onSendWindowToFft}
        />
      ) : null}

      <div
        ref={stageRef}
        className="fm-lc-stage"
        data-dnd-mode={dndMode}
        data-snap-windows={snapWindows}
        data-testid="live-chart-stage"
        onDragLeave={handleStageDragLeave}
        onDragOver={handleStageDragOver}
        onDrop={handleStageDrop}
      >
        <div
          className="fm-lc-grid"
          data-cols={gridColsAttr}
          data-mode={gridMode}
          data-pane-count={
            isSpecialStudyView
              ? 1
              : useOverviewMode
                ? overviewSlices.length
                : unitPanes.length
          }
          style={splitGridStyle}
        >
          {allOverviewWindowsHidden ? (
            <div className="fm-lc-empty-stage" role="status">
              <span aria-hidden="true" className="fm-lc-empty-stage__icon">
                <LayoutGrid size={22} />
              </span>
              <strong>All chart windows are hidden</strong>
              <span>
                Re-enable windows from the toolbar Windows menu or drag a channel
                from the Data Explorer.
              </span>
              <button
                className="fm-lc-empty-stage__restore"
                type="button"
                onClick={() => liveChartsUiStore.applyStudioPreset("hero")}
              >
                Restore default layout
              </button>
            </div>
          ) : null}

          {!allOverviewWindowsHidden && !hasAnyPane ? (
            <article className="fm-lc-pane">
              <div className="fm-lc-pane__head fm-lc-pane__hdr">
                <div className="fm-lc-pane__title-wrap">
                  <h3 className="fm-lc-pane__title">{title}</h3>
                </div>
              </div>
              <div className="fm-live-charts__empty" role="status">
                <Activity aria-hidden="true" size={28} />
                <strong>
                  {series.length > 0
                    ? "Select at least one signal"
                    : emptySeriesMessage(presentation)}
                </strong>
                <span>
                  {series.length > 0
                    ? "Choose signals from the Live charts rail or switch to Overview."
                    : "Recorded scalar quantities will appear here as the simulation advances."}
                </span>
              </div>
            </article>
          ) : null}

          {/* Dynamically Mounted Hysteresis M(H) Contextual View */}
          {isHysteresisView ? (
            <LiveChartPaneCard
              allAvailableSeries={hysteresisSeries}
              allSeries={hysteresisSeries}
              allowLogToggle={false}
              allowMagnitudeLock={true}
              allowTwinY={false}
              canDrag={false}
              canExpand={false}
              canHide={false}
              canSpanToggle={false}
              dataExportModel={dataExportModel}
              extraAction={
                onOpen2dSplit
                  ? {
                      label: "Open in 2D",
                      title: "Inspect hysteresis state in 2D Field Map",
                      onClick: onOpen2dSplit,
                    }
                  : null
              }
              fitRequest={fitRequest}
              paneKey="hysteresis"
              presentation={
                hysteresisSeries.length > 0
                  ? {
                      kind: "ready",
                      revision: hysteresisSeries[0]?.dataRevision ?? 1,
                    }
                  : presentation
              }
              requestedExportRequest={
                exportRequest?.format === "png" ? exportRequest : null
              }
              selectedSeriesIds={hysteresisSeries.map((s) => s.id)}
              staticUnitTag="mT"
              subtitleBadge={hysteresisMetricsLabel}
              surface={{
                ariaLabel: "Hysteresis M(H) live sweep",
                chartId: `live-charts:hysteresis:${activeStudyModules?.hysteresis?.stageId ?? "active"}`,
                presentationCopy: {
                  empty: "Waiting for hysteresis sweep points",
                  error: "Hysteresis data unavailable",
                  loading: "Loading hysteresis sweep",
                },
                provenance: {
                  dataRevision: hysteresisSeries[0]?.dataRevision ?? null,
                  decimation: "none",
                  descriptorId: "live:hysteresis",
                  query: "Hysteresis M(H)",
                  resourceKey:
                    hysteresisSeries[0]?.source.resourceKey ??
                    "analysis/hysteresis/points",
                },
              }}
              title="Hysteresis Sweep"
              visibleSeries={hysteresisSeries}
              windowId="hysteresis"
              xAxisId="field_mT"
              xAxisLabel="μ₀H [mT]"
              xExtent={computeXExtent(hysteresisSeries)}
              onChartSelected={onChartSelected}
              onFit={handleFit}
              onPointSelected={onPointSelected}
              onRangeSelected={onRangeSelected}
              onRequestedExportFailed={handlePanePngFailed}
              onRequestedExportHandled={() => handlePanePngHandled("hysteresis")}
              onSeriesChange={() => undefined}
            />
          ) : null}

          {/* Dynamically Mounted FMR χ″(f) Contextual View */}
          {isFmrView ? (
            <LiveChartPaneCard
              allAvailableSeries={fmrSeries}
              allSeries={fmrSeries}
              allowLogToggle={true}
              allowMagnitudeLock={false}
              allowTwinY={false}
              canDrag={false}
              canExpand={false}
              canHide={false}
              canSpanToggle={false}
              dataExportModel={dataExportModel}
              fitRequest={fitRequest}
              paneKey="fmr"
              presentation={
                fmrSeries.length > 0
                  ? { kind: "ready", revision: fmrSeries[0]?.dataRevision ?? 1 }
                  : presentation
              }
              requestedExportRequest={
                exportRequest?.format === "png" ? exportRequest : null
              }
              selectedSeriesIds={fmrSeries.map((s) => s.id)}
              staticUnitTag={fmrSeries[0]?.xUnit || "GHz"}
              surface={{
                ariaLabel: "FMR absorption spectrum",
                chartId: `live-charts:fmr:${activeStudyModules?.fmr?.stageId ?? "active"}`,
                presentationCopy: {
                  empty: "Waiting for FMR frequency sweep samples",
                  error: "FMR spectrum unavailable",
                  loading: "Loading FMR spectrum",
                },
                provenance: {
                  dataRevision: fmrSeries[0]?.dataRevision ?? null,
                  decimation: "none",
                  descriptorId: "live:fmr",
                  query: "FMR χ″(f)",
                  resourceKey:
                    fmrSeries[0]?.source.resourceKey ??
                    "analysis/frequency-domain/response",
                },
              }}
              title="FMR Absorption Spectrum"
              visibleSeries={fmrSeries}
              windowId="fmr"
              xAxisId="frequency"
              xAxisLabel="Frequency"
              xExtent={computeXExtent(fmrSeries)}
              onChartSelected={onChartSelected}
              onFit={handleFit}
              onPointSelected={onPointSelected}
              onRangeSelected={onRangeSelected}
              onRequestedExportFailed={handlePanePngFailed}
              onRequestedExportHandled={() => handlePanePngHandled("fmr")}
              onSeriesChange={() => undefined}
            />
          ) : null}

          {/* Overview Mode: User-Managed Draggable & macOS-Snap-Tiled Glass Windows */}
          {useOverviewMode
            ? overviewSlices.map((slice, idx) => {
                const effectiveSpan: 1 | 2 =
                  isSplitLayout ||
                  gridColsAttr === "1" ||
                  effectiveFocusedId !== null
                    ? 1
                    : slice.span;
                return (
                  <LiveChartPaneCard
                    key={slice.windowId}
                    allAvailableSeries={overviewCandidateSeries}
                    allSeries={slice.allSeries}
                    allowLogToggle={slice.allowLogToggle}
                    allowMagnitudeLock={slice.allowMagnitudeLock}
                    allowTwinY={slice.allowTwinY}
                    canDrag={true}
                    canExpand={
                      overviewSlices.length > 1 || effectiveFocusedId !== null
                    }
                    canHide={true}
                    canSpanToggle={gridColsAttr !== "1" && !isSplitLayout}
                    dataExportModel={dataExportModel}
                    defaultRightKeys={slice.defaultRightKeys}
                    deltaCursors={deltaCursors}
                    fitRequest={fitRequest}
                    hero={
                      (slice.hero || slice.span === 2) &&
                      (gridMode === "hero" || gridMode === "grid")
                    }
                    hideXLabels={
                      gridMode === "stack" && idx < overviewSlices.length - 1
                    }
                    initialRange={initialRange}
                    isCustom={slice.isCustom}
                    paneCode={paneCodeForSlice(slice.windowId, idx)}
                    paneKey={slice.paneKey}
                    presentation={presentation}
                    requestedExportRequest={
                      exportRequest?.format === "png" ? exportRequest : null
                    }
                    selectedSeriesIds={slice.visibleSeries.map((s) => s.id)}
                    span={effectiveSpan}
                    splitPrimary={
                      isSplitLayout &&
                      slice.windowId === effectiveSplitPrimaryId
                    }
                    stageMarkers={stageMarkers}
                    staticUnitTag={slice.staticUnitTag}
                    surface={slice.surface}
                    syncGroupId={SYNC_GROUP_ID}
                    title={slice.title}
                    unitCycleOptions={slice.unitCycleOptions}
                    visibleSeries={slice.visibleSeries}
                    windowId={slice.windowId}
                    xAxisId={xAxisId}
                    xAxisLabel={xAxisLabel}
                    xExtent={xExtent}
                    onChartSelected={onChartSelected}
                    onFit={handleFit}
                    onPaneDragEnd={clearSnapPreview}
                    onPointSelected={onPointSelected}
                    onRangeSelected={onRangeSelected}
                    onRequestedExportFailed={handlePanePngFailed}
                    onRequestedExportHandled={() =>
                      handlePanePngHandled(slice.windowId)
                    }
                    onSeriesChange={onSeriesChange}
                    onToggleSeries={(seriesId, solo) => {
                      if (solo) {
                        liveChartsUiStore.soloOverviewPaneSeries(
                          slice.allSeries.map((s) => s.id),
                          seriesId,
                        );
                      } else {
                        liveChartsUiStore.toggleOverviewSeries(seriesId);
                      }
                    }}
                  />
                );
              })
            : null}

          {/* Focused Single Preset or Unit-Separated Custom Mode */}
          {!isSpecialStudyView && !inOverviewMode
            ? unitPanes.map(
                ({ pane, paneKey, paneSeries, panelTitle, surface, visible }, idx) => (
                  <LiveChartPaneCard
                    key={pane.unit}
                    allAvailableSeries={series}
                    allSeries={paneSeries}
                    allowLogToggle={paneKey === "conv" || paneKey === "dt"}
                    allowMagnitudeLock={paneKey === "mag"}
                    allowTwinY={paneKey === "mag" || paneKey === "energy"}
                    canDrag={false}
                    canExpand={
                      unitPanes.length > 1 || effectiveFocusedId !== null
                    }
                    canHide={false}
                    canSpanToggle={false}
                    dataExportModel={dataExportModel}
                    defaultRightKeys={
                      paneKey === "mag"
                        ? ["mx", "my"]
                        : paneKey === "energy"
                          ? ["e_total", "total"]
                          : []
                    }
                    deltaCursors={deltaCursors}
                    fitRequest={fitRequest}
                    hideXLabels={
                      gridMode === "stack" && idx < unitPanes.length - 1
                    }
                    initialRange={initialRange}
                    paneKey={paneKey as LiveChartPaneKey}
                    presentation={presentation}
                    requestedExportRequest={
                      exportRequest?.format === "png" ? exportRequest : null
                    }
                    selectedSeriesIds={selectedSeriesIds}
                    stageMarkers={stageMarkers}
                    surface={surface}
                    syncGroupId={SYNC_GROUP_ID}
                    title={panelTitle}
                    unitCycleOptions={
                      paneKey === "energy"
                        ? ["aJ", "fJ", "pJ"]
                        : paneKey === "conv"
                          ? ["A/m", "mT"]
                          : undefined
                    }
                    visibleSeries={visible}
                    xAxisId={xAxisId}
                    xAxisLabel={xAxisLabel}
                    xExtent={xExtent}
                    onChartSelected={onChartSelected}
                    onFit={handleFit}
                    onPointSelected={onPointSelected}
                    onRangeSelected={onRangeSelected}
                    onRequestedExportFailed={handlePanePngFailed}
                    onRequestedExportHandled={() =>
                      handlePanePngHandled(pane.unit)
                    }
                    onSeriesChange={onSeriesChange}
                  />
                ),
              )
            : null}
        </div>

        {/* macOS Sequoia Live Translucent Frosted-Glass Snap Overlay */}
        <LiveChartSnapOverlay
          activeSnap={effectiveActiveSnap}
          draggingPaneId={draggingPaneId}
        />
      </div>

      {/* Bottom Drop Banner to Create a Brand-New Separate Chart Window */}
      {!isSpecialStudyView && draggingChannelId !== null ? (
        <div
          aria-label="Drop channel here to create a new separate chart window"
          className="fm-lc-new-pane-drop"
          data-active={newPaneDropActive ? "true" : "false"}
          data-testid="live-chart-new-pane-drop"
          onDragLeave={handleNewPaneDragLeave}
          onDragOver={handleNewPaneDragOver}
          onDrop={handleNewPaneDrop}
        >
          <PlusCircle aria-hidden="true" size={16} />
          <span>
            + Drop channel here to create a{" "}
            <strong>new separate chart window</strong>
          </span>
        </div>
      ) : null}

      {!isSpecialStudyView ? (
        <LiveChartMinimapBrush
          activeRange={activeBrushRange}
          series={inOverviewMode ? overviewCandidateSeries : series}
          stages={stages}
          xAxisId={xAxisId}
          xExtent={xExtent}
          xUnit={xUnit}
          onRangeChange={onRangeSelected}
        />
      ) : null}
    </>
  );
}

function acknowledgeExportFailure(
  onRequestedExportFailed: (() => void) | undefined,
  onRequestedExportHandled: () => void,
): void {
  if (onRequestedExportFailed) {
    onRequestedExportFailed();
  } else {
    // Never leave a command waiting forever when a legacy caller has no
    // dedicated failure channel.
    onRequestedExportHandled();
  }
}

function emptySeriesMessage(
  presentation: LiveChartsViewProps["presentation"],
): string {
  switch (presentation.kind) {
    case "initial-loading":
      return "Loading live samples";
    case "error":
      return "Live samples unavailable";
    case "unsupported":
      return presentation.reason;
    case "empty":
      return "No live samples";
    default:
      return "Waiting for live samples";
  }
}

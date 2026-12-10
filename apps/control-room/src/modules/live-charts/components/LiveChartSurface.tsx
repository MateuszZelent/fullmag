"use client";

import { Activity } from "lucide-react";
import { useEffect, useMemo, useRef } from "react";

import { exportChartData } from "@/shared/analysis-charts/chartExport";
import type {
  ChartDeltaCursors,
  ChartStageMarker,
} from "@/shared/analysis-charts/chartRenderer";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

import { liveChartExportModel } from "../liveChartsPresentation";
import {
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
} from "../liveChartsUiStore";
import type { LiveChartsViewProps } from "../liveChartsViewTypes";
import { LiveChartDeltaStrip } from "./LiveChartDeltaStrip";
import { LiveChartMinimapBrush } from "./LiveChartMinimapBrush";
import { LiveChartPaneCard } from "./LiveChartPaneCard";
import { LiveChartStageRibbon } from "./LiveChartStageRibbon";
import {
  buildOverviewPaneSlices,
  liveChartPaneModels,
} from "./LiveChartSurface.model";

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

export function LiveChartSurface({
  activeStudyModules,
  descriptorId,
  exportErrorFormat,
  fitRequest,
  fmrSeries = [],
  hysteresisMetricsLabel = null,
  hysteresisSeries = [],
  initialRange = null,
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
    deltaEnabled,
    focusedPaneId,
    layoutMode,
    overviewHiddenSeriesIds,
    stageMarkersEnabled,
    viewTab,
    xDomain,
  } = uiState;

  const handleFit = onFit ?? (() => liveChartsUiStore.resetAllAxes());

  const isHysteresisView =
    viewTab === "hysteresis" && Boolean(activeStudyModules?.hysteresis);
  const isFmrView = viewTab === "fmr" && Boolean(activeStudyModules?.fmr);
  const isSpecialStudyView = isHysteresisView || isFmrView;

  // Use Hero (1+2) / Stack / 2x2 overview ONLY when viewTab === "overview" AND
  // unified `overviewSeries` is supplied by the controller (keeps standalone unit-pane
  // surface tests backward-compatible).
  const overviewCandidateSeries = useMemo(() => overviewSeries ?? [], [overviewSeries]);
  const overviewSlices = useMemo(
    () =>
      !isSpecialStudyView &&
      viewTab === "overview" &&
      overviewCandidateSeries.length > 0
        ? buildOverviewPaneSlices({
            allSeries: overviewCandidateSeries,
            focusedPaneId,
            hiddenSeriesIds: overviewHiddenSeriesIds,
            layoutMode,
            xAxisLabel,
          })
        : [],
    [
      focusedPaneId,
      isSpecialStudyView,
      layoutMode,
      overviewCandidateSeries,
      overviewHiddenSeriesIds,
      viewTab,
      xAxisLabel,
    ],
  );
  const useOverviewMode =
    !isSpecialStudyView && viewTab === "overview" && overviewSlices.length > 0;

  // Unit-separated pane models for focused presets (`<m>`, `E`, `τ`, `Custom`)
  // or standalone `<LiveChartSurface />` callers.
  const unitPanes = useMemo(
    () =>
      !isSpecialStudyView && !useOverviewMode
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
      isSpecialStudyView,
      selectedSeriesIds,
      series,
      title,
      useOverviewMode,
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
        useOverviewMode ? overviewCandidateSeries : activeSeriesForTools,
      ),
    [activeSeriesForTools, overviewCandidateSeries, useOverviewMode],
  );

  const xUnit = useMemo(() => {
    const source = useOverviewMode ? overviewCandidateSeries : series;
    return source.find((item) => item.xUnit)?.xUnit ?? (xAxisId === "step" ? "1" : "s");
  }, [overviewCandidateSeries, series, useOverviewMode, xAxisId]);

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
    if (useOverviewMode) return overviewSlices.map((slice) => slice.paneKey);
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

  const gridMode: "hero" | "stack" | "grid" | "split-left" | "split-right" | "single" = isSpecialStudyView
    ? "single"
    : useOverviewMode
      ? focusedPaneId || overviewSlices.length === 1
        ? "single"
        : layoutMode
      : unitPanes.length <= 1
        ? "single"
        : "stack";

  const activeBrushRange: readonly [number, number] | null = xDomain
    ? xDomain
    : initialRange
      ? [initialRange.fromValue, initialRange.toValue]
      : null;

  const hasAnyPane = isHysteresisView
    ? true
    : isFmrView
      ? true
      : useOverviewMode
        ? overviewSlices.length > 0
        : unitPanes.length > 0;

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
          energyDisplayUnit={uiState.panes.energy.displayUnitOverride}
          series={useOverviewMode ? overviewCandidateSeries : series}
          torqueDisplayUnit={uiState.panes.conv.displayUnitOverride}
          xAxisId={xAxisId}
          xExtent={xExtent}
          xUnit={xUnit}
          onSendWindowToFft={onSendWindowToFft}
        />
      ) : null}

      <div
        className="fm-lc-grid"
        data-mode={gridMode}
        data-pane-count={
          isSpecialStudyView
            ? 1
            : useOverviewMode
              ? overviewSlices.length
              : unitPanes.length
        }
      >
        {!hasAnyPane ? (
          <article className="fm-lc-pane">
            <div className="fm-lc-pane__head">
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
            allSeries={hysteresisSeries}
            allowLogToggle={false}
            allowMagnitudeLock={true}
            allowTwinY={false}
            canExpand={false}
            dataExportModel={dataExportModel}
            fitRequest={fitRequest}
            presentation={
              hysteresisSeries.length > 0
                ? { kind: "ready", revision: hysteresisSeries[0]?.dataRevision ?? 1 }
                : presentation
            }
            paneKey="hysteresis"
            requestedExportRequest={
              exportRequest?.format === "png" ? exportRequest : null
            }
            selectedSeriesIds={hysteresisSeries.map((s) => s.id)}
            staticUnitTag="mT"
            subtitleBadge={hysteresisMetricsLabel}
            extraAction={
              onOpen2dSplit
                ? {
                    label: "Open in 2D",
                    title: "Inspect hysteresis state in 2D Field Map",
                    onClick: onOpen2dSplit,
                  }
                : null
            }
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
            xAxisId="field_mT"
            xAxisLabel="μ₀H [mT]"
            xExtent={computeXExtent(hysteresisSeries)}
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
            allSeries={fmrSeries}
            allowLogToggle={true}
            allowMagnitudeLock={false}
            allowTwinY={false}
            canExpand={false}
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
            xAxisId="frequency"
            xAxisLabel="Frequency"
            xExtent={computeXExtent(fmrSeries)}
            onFit={handleFit}
            onPointSelected={onPointSelected}
            onRangeSelected={onRangeSelected}
            onRequestedExportFailed={handlePanePngFailed}
            onRequestedExportHandled={() => handlePanePngHandled("fmr")}
            onSeriesChange={() => undefined}
          />
        ) : null}

        {/* Overview Mode: Synchronized Hero (1+2) / Stack / 2x2 Panes */}
        {useOverviewMode
          ? overviewSlices.map((slice, idx) => (
              <LiveChartPaneCard
                key={slice.paneKey}
                allSeries={slice.allSeries}
                allowLogToggle={slice.allowLogToggle}
                allowMagnitudeLock={slice.allowMagnitudeLock}
                allowTwinY={slice.allowTwinY}
                canExpand={overviewSlices.length > 1 || focusedPaneId !== null}
                dataExportModel={dataExportModel}
                defaultRightKeys={slice.defaultRightKeys}
                deltaCursors={deltaCursors}
                fitRequest={fitRequest}
                hero={slice.hero && gridMode === "hero"}
                hideXLabels={gridMode === "stack" && idx < overviewSlices.length - 1}
                initialRange={initialRange}
                paneKey={slice.paneKey}
                presentation={presentation}
                requestedExportRequest={
                  exportRequest?.format === "png" ? exportRequest : null
                }
                selectedSeriesIds={slice.visibleSeries.map((s) => s.id)}
                stageMarkers={stageMarkers}
                staticUnitTag={slice.staticUnitTag}
                surface={slice.surface}
                syncGroupId={SYNC_GROUP_ID}
                title={slice.title}
                unitCycleOptions={slice.unitCycleOptions}
                visibleSeries={slice.visibleSeries}
                xAxisId={xAxisId}
                xAxisLabel={xAxisLabel}
                xExtent={xExtent}
                onFit={handleFit}
                onPointSelected={onPointSelected}
                onRangeSelected={onRangeSelected}
                onRequestedExportFailed={handlePanePngFailed}
                onRequestedExportHandled={() => handlePanePngHandled(slice.paneKey)}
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
            ))
          : null}

        {/* Focused Single Preset or Unit-Separated Custom Mode */}
        {!isSpecialStudyView && !useOverviewMode
          ? unitPanes.map(({ pane, paneKey, paneSeries, panelTitle, surface, visible }, idx) => (
              <LiveChartPaneCard
                key={pane.unit}
                allSeries={paneSeries}
                allowLogToggle={paneKey === "conv" || paneKey === "dt"}
                allowMagnitudeLock={paneKey === "mag"}
                allowTwinY={paneKey === "mag" || paneKey === "energy"}
                canExpand={unitPanes.length > 1 || focusedPaneId !== null}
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
                hideXLabels={gridMode === "stack" && idx < unitPanes.length - 1}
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
                onFit={handleFit}
                onPointSelected={onPointSelected}
                onRangeSelected={onRangeSelected}
                onRequestedExportFailed={handlePanePngFailed}
                onRequestedExportHandled={() => handlePanePngHandled(pane.unit)}
                onSeriesChange={onSeriesChange}
              />
            ))
          : null}
      </div>

      {!isSpecialStudyView ? (
        <LiveChartMinimapBrush
          activeRange={activeBrushRange}
          series={useOverviewMode ? overviewCandidateSeries : series}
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

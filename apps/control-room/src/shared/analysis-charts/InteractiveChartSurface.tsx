"use client";

import { useEffect, useMemo, useRef, useState } from "react";

import type { ChartDataPresentationState } from "./chartPresentationState";
import { ChartExportControls } from "./ChartExportControls";
import { exportChartData, exportChartPng } from "./chartExport";
import type { ChartExportRequest } from "./chartExport";
import { EChartsCanvasSurface } from "./EChartsCanvasSurface";
import { PointsTableDialog } from "./PointsTableDialog";
import type {
  ChartAxisDomain,
  ChartAxisRangeChangePayload,
  ChartAxisSlot,
  ChartDeltaCursors,
  ChartGridStyle,
  ChartPointSelectionPayload,
  ChartReferenceLine,
  ChartRendererInstance,
  ChartRendererOwner,
  ChartRenderModel,
  ChartStageMarker,
  ChartTwinXAxis,
  ChartYScaleMode,
} from "./chartRenderer";
import type { ChartColorName } from "./fullmagChartTokens";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import {
  chartPointFromEChartsClick,
  chartPointSelectionFromEChartsClick,
  chartSeriesRenderModel,
  type ChartSeriesStyleOverride,
  type InteractiveChartSurfaceIdentity,
} from "./interactiveChartModel";

export interface ChartInteractionCallbacks {
  onAxisRangeChange?: (range: ChartAxisRangeChangePayload) => void;
  onCursorChange?: (cursor: "a" | "b", xSI: number) => void;
  onExportRequested?: (format: "csv" | "tsv" | "png") => void;
  /** Emits real physical `{ xSI, ySI, unit, xUnit, seriesId, seriesLabel, pointIndex, rowIndex, stageLabel }`. */
  onPointClick?: (point: ChartPointSelectionPayload) => void;
  /** Alias of `onPointClick` emitting the same real physical point payload. */
  onPointSelect?: (point: ChartPointSelectionPayload) => void;
  onPointSelected?: (seriesId: string, pointIndex: number) => void;
  onRangeSelected?: (fromSI: number, toSI: number) => void;
  onRequestedExportFailed?: () => void;
  onResetZoom?: (axis: "all" | "x" | "y1" | "y2") => void;
}

export interface InteractiveChartSurfaceProps extends ChartInteractionCallbacks {
  allSeries?: readonly ChartSeries[];
  /** Optional model used by CSV/TSV controls when the visible pane is only a view. */
  dataExportModel?: ChartRenderModel;
  dataStatus?: string;
  deltaCursors?: ChartDeltaCursors | null;
  diagnostics?: {
    instanceCreated?: (instance: ChartRendererInstance) => void | (() => void);
    instanceDisposed?: () => void;
    modelUpdated?: (model: ChartRenderModel) => void;
    resized?: () => void;
    setOption?: () => void;
  };
  emphasizedSeriesIds?: ReadonlySet<string> | readonly string[];
  enableBoxZoom?: boolean;
  fitRequest?: number;
  gridStyle?: ChartGridStyle;
  /** Hide the built-in bottom `ChartExportControls` bar when the host provides its own export menu. */
  hideExportControls?: boolean;
  hideXLabels?: boolean;
  highlightedSeriesId?: string | null;
  initialRange?: { fromValue: number; toValue: number } | null;
  presentation?: ChartDataPresentationState;
  referenceLine?: ChartReferenceLine | null;
  requestedExportRequest?: ChartExportRequest | null;
  series: readonly ChartSeries[];
  seriesAxisMap?: Readonly<Record<string, ChartAxisSlot>>;
  seriesColorMap?: Readonly<Record<string, ChartColorName | number>>;
  seriesStyles?: Readonly<Record<string, ChartSeriesStyleOverride>>;
  seriesSymbolLabels?: Readonly<Record<string, string>>;
  singleSeriesAreaFill?: boolean;
  stageMarkers?: readonly ChartStageMarker[];
  surface: InteractiveChartSurfaceIdentity;
  syncGroupId?: string;
  twinXAxis?: ChartTwinXAxis | null;
  twinY?: boolean;
  ownerStatus?: string;
  xAxisLabel?: string;
  xDomain?: ChartAxisDomain | null;
  y1Domain?: ChartAxisDomain | null;
  y1Label?: string;
  y2Domain?: ChartAxisDomain | null;
  y2Label?: string;
  yAxisScales?: readonly ChartYScaleMode[];
  yScale?: ChartYScaleMode;
  onRequestedExportHandled?: () => void;
}

export function InteractiveChartSurface({
  allSeries,
  dataStatus,
  dataExportModel,
  deltaCursors,
  diagnostics,
  emphasizedSeriesIds,
  enableBoxZoom = false,
  fitRequest = 0,
  gridStyle,
  hideExportControls = false,
  hideXLabels,
  highlightedSeriesId,
  initialRange = null,
  onAxisRangeChange,
  onCursorChange,
  onExportRequested,
  onPointClick,
  onPointSelect,
  onPointSelected,
  onRangeSelected,
  onRequestedExportHandled,
  onRequestedExportFailed,
  onResetZoom,
  presentation,
  referenceLine,
  requestedExportRequest,
  series,
  seriesAxisMap,
  seriesColorMap,
  seriesStyles,
  seriesSymbolLabels,
  singleSeriesAreaFill,
  stageMarkers,
  surface,
  syncGroupId,
  twinXAxis,
  twinY,
  ownerStatus,
  xAxisLabel,
  xDomain,
  y1Domain,
  y1Label,
  y2Domain,
  y2Label,
  yAxisScales,
  yScale,
}: InteractiveChartSurfaceProps) {
  const [isTableOpen, setIsTableOpen] = useState(false);
  const [rendererReady, setRendererReady] = useState(false);
  const exportRef = useRef<ChartRendererOwner | null>(null);
  const rendererErrorRef = useRef(false);
  const handledExportRequestRef = useRef<string | null>(null);
  const exportRequest = requestedExportRequest ?? null;
  const model = useMemo(
    () =>
      chartSeriesRenderModel(
        series,
        allSeries ?? series,
        surface,
        xAxisLabel,
        dataStatus,
        presentation,
        {
          deltaCursors,
          emphasizedSeriesIds,
          gridStyle,
          hideXLabels,
          highlightedSeriesId,
          referenceLine,
          seriesAxisMap,
          seriesColorMap,
          seriesStyles,
          seriesSymbolLabels,
          singleSeriesAreaFill,
          stageMarkers,
          twinXAxis,
          twinY,
          xDomain,
          y1Domain,
          y1Label,
          y2Domain,
          y2Label,
          yAxisScales,
          yScale,
        },
      ),
    [
      allSeries,
      dataStatus,
      deltaCursors,
      emphasizedSeriesIds,
      gridStyle,
      hideXLabels,
      highlightedSeriesId,
      presentation,
      referenceLine,
      series,
      seriesAxisMap,
      seriesColorMap,
      seriesStyles,
      seriesSymbolLabels,
      singleSeriesAreaFill,
      stageMarkers,
      surface,
      twinXAxis,
      twinY,
      xAxisLabel,
      xDomain,
      y1Domain,
      y1Label,
      y2Domain,
      y2Label,
      yAxisScales,
      yScale,
    ],
  );

  useEffect(() => {
    if (fitRequest > 0) exportRef.current?.fitView();
  }, [fitRequest, rendererReady]);
  useEffect(() => {
    if (!exportRequest) {
      handledExportRequestRef.current = null;
      return;
    }
    if (handledExportRequestRef.current === exportRequest.requestId) return;
    if (exportRequest.format === "png" && rendererErrorRef.current) {
      handledExportRequestRef.current = exportRequest.requestId;
      acknowledgeExportFailure(onRequestedExportFailed, onRequestedExportHandled);
      return;
    }
    if (exportRequest.format === "png" && !rendererReady) return;
    let exported = false;
    try {
      onExportRequested?.(exportRequest.format);
      if (exportRequest.format === "png") {
        exported = exportChartPng(model, exportRef);
      } else {
        exported = exportChartData(dataExportModel ?? model, exportRequest.format);
      }
    } catch {
      exported = false;
    }
    handledExportRequestRef.current = exportRequest.requestId;
    if (!exported) {
      acknowledgeExportFailure(onRequestedExportFailed, onRequestedExportHandled);
      return;
    }
    onRequestedExportHandled?.();
  }, [dataExportModel, exportRequest, model, onExportRequested, onRequestedExportFailed, onRequestedExportHandled, rendererReady]);

  return (
    <div className="fm-analysis-plots__chart-frame">
      <EChartsCanvasSurface
        diagnostics={diagnostics}
        enableBoxZoom={enableBoxZoom}
        exportRef={exportRef}
        initialRange={initialRange}
        model={model}
        syncGroupId={syncGroupId}
        onAxisRangeChange={onAxisRangeChange}
        onCursorChange={onCursorChange}
        onResetZoom={onResetZoom}
        onRendererReady={() => {
          rendererErrorRef.current = false;
          setRendererReady(true);
        }}
        onRendererError={() => {
          rendererErrorRef.current = true;
          if (exportRequest?.format === "png" && handledExportRequestRef.current !== exportRequest.requestId) {
            handledExportRequestRef.current = exportRequest.requestId;
            acknowledgeExportFailure(onRequestedExportFailed, onRequestedExportHandled);
          }
        }}
        presentation={presentation}
        ownerStatus={ownerStatus}
        onClick={(event) => {
          const point = chartPointFromEChartsClick(event, series);
          if (point) onPointSelected?.(point.seriesId, point.pointIndex);
          if (onPointClick || onPointSelect) {
            const payload = chartPointSelectionFromEChartsClick(event, series, stageMarkers);
            if (payload) {
              onPointClick?.(payload);
              onPointSelect?.(payload);
            }
          }
        }}
        onDataZoom={(event) => {
          const range = chartRangeFromDataZoomEvent(event);
          if (range) onRangeSelected?.(range.fromValue, range.toValue);
        }}
      />
      {hideExportControls ? null : (
        <ChartExportControls
          model={model}
          dataModel={dataExportModel}
          pngReady={rendererReady}
          rendererRef={exportRef}
          onExportRequested={onExportRequested}
          onOpenPointsTable={() => setIsTableOpen(true)}
        />
      )}
      {hideExportControls ? null : (
        <PointsTableDialog
          model={model}
          open={isTableOpen}
          onClose={() => setIsTableOpen(false)}
          onPointSelected={onPointSelected}
        />
      )}
    </div>
  );
}

function acknowledgeExportFailure(
  onRequestedExportFailed: (() => void) | undefined,
  onRequestedExportHandled: (() => void) | undefined,
): void {
  if (onRequestedExportFailed) {
    onRequestedExportFailed();
  } else {
    // A request must always reach a terminal acknowledgement. Callers that do
    // not expose a failure channel still need to release their command queue.
    onRequestedExportHandled?.();
  }
}

function chartRangeFromDataZoomEvent(event: unknown): { fromValue: number; toValue: number } | null {
  const record = event && typeof event === "object" ? event : null;
  if (!record) return null;
  const batch = "batch" in record ? record.batch : null;
  const entry = Array.isArray(batch) && batch.length > 0 ? batch[0] : record;
  if (!entry || typeof entry !== "object") return null;
  const startValue = "startValue" in entry ? Number(entry.startValue) : NaN;
  const endValue = "endValue" in entry ? Number(entry.endValue) : NaN;
  if (!Number.isFinite(startValue) || !Number.isFinite(endValue)) return null;
  return { fromValue: Math.min(startValue, endValue), toValue: Math.max(startValue, endValue) };
}

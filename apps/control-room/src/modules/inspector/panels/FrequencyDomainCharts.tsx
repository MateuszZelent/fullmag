"use client";

import { useMemo, useRef, useState, type ReactNode } from "react";
import { Eye } from "lucide-react";

import { EChartsCanvasSurface } from "@/shared/analysis-charts/EChartsCanvasSurface";
import { ChartExportControls } from "@/shared/analysis-charts/ChartExportControls";
import type { ChartRendererOwner, ChartRenderModel } from "@/shared/analysis-charts/chartRenderer";
import {
  compatibleFrequencySeries,
  frequencySeriesRenderModel,
  isReferenceChartQuantity,
} from "@/shared/analysis-charts/frequencyRenderModels";

import type {
  EigenDispersionPoint,
  EigenSpectrumPoint,
  FrequencyDomainChartBuildResult,
  FrequencyDomainChartSeries,
  FrequencyResponsePoint,
} from "@/shared/domain/analysis/frequencyDomainChartModels";
import { eigenModeFieldAvailable } from "@/shared/domain/analysis/frequencyDomainChartModels";
import { HYBRIDIZATION_GRADIENT_CSS } from "@/modules/analysis-dispersion/hybridizationColorScale";
import { formatFrequencyHz } from "@/shared/domain/analysis/frequencyUnits";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { keyedOccurrences } from "@/shared/utils/keyedOccurrences";

function formatNumber(value: number): string {
  if (!Number.isFinite(value)) return "—";
  if (Math.abs(value) >= 1e4 || (value !== 0 && Math.abs(value) < 1e-3)) {
    return value.toExponential(3);
  }
  return Number(value.toPrecision(5)).toLocaleString("en-US");
}

/** Preserve the modal artifact axes: display mode rank versus physical Hz. */
export function frequencyDomainSpectrumChartRenderModel(
  model: FrequencyDomainChartBuildResult<EigenSpectrumPoint>,
): ChartRenderModel {
  return frequencySeriesRenderModel(
    model.series,
    "FMR / eigen modal spectrum",
    "mode rank",
  );
}

export function FrequencyDomainSpectrumChart({
  model,
  onPlotMode,
  onSelectMode,
  selectedModeKey,
}: {
  model: FrequencyDomainChartBuildResult<EigenSpectrumPoint>;
  onPlotMode?: (point: EigenSpectrumPoint) => void;
  onSelectMode?: (point: EigenSpectrumPoint) => void;
  selectedModeKey?: string | null;
}) {
  const chartModel = frequencyDomainSpectrumChartRenderModel(model);
  const data = model.points.map((point, rowIndex) => {
    return {
      dampingRateHz: point.dampingRateHz,
      frequencyLabel: formatFrequencyHz(point.frequencyHz),
      hasField: eigenModeFieldAvailable(point),
      leakage: point.tangentLeakageMax,
      mode: point.displayModeIndex,
      name: `mode ${point.displayModeIndex}`,
      rowIndex,
      residualNorm: point.residualNorm,
      sample: point.sampleIndex,
      selected:
        selectedModeKey === `${point.sampleIndex}:${point.rawModeIndex}`,
    };
  });
  const resolvePoint = (event: unknown) => {
    const rowIndex = frequencyDomainSeriesPointIndexFromChartEvent(event);
    return rowIndex == null ? null : model.points[rowIndex] ?? null;
  };

  return (
    <FrequencyDomainEChartsFrame
      model={chartModel}
      droppedPointCount={model.droppedPointCount}
      onChartClick={(event) => {
        const point = resolvePoint(event);
        if (point) onSelectMode?.(point);
      }}
      pointCount={chartModel.series.reduce(
        (count, series) => count + series.points.length,
        0,
      )}
      title="FMR / eigen modal spectrum"
    >
      {chartModel.series.slice(0, 4).map((series) => (
        <span key={series.id}>
          {series.label}: {series.points.length} samples
        </span>
      ))}
      {data.map((point) => (
        <div
          className="fm-frequency-domain-chart__point-actions"
          key={`${point.sample}:${point.mode}:${point.rowIndex}`}
        >
        <Button
          aria-label={`Select mode ${point.mode} at ${point.frequencyLabel}, ${point.hasField ? "3D field available" : "3D field missing"}`}
          className="fm-frequency-domain-chart__mode"
          data-selected={point.selected ? "true" : undefined}
          size="sm"
          type="button"
          variant={point.selected ? "primary" : "secondary"}
          onClick={() => onSelectMode?.(model.points[point.rowIndex]!)}
        >
          <Eye aria-hidden="true" size={13} />
          <span>
            mode {point.mode}: {point.frequencyLabel}
          </span>
          <small>
            {point.hasField ? "3D ready" : "field missing"}
            {point.residualNorm != null
              ? ` | residual ${formatNumber(point.residualNorm)}`
              : ""}
            {point.dampingRateHz != null
              ? ` | damping ${formatFrequencyHz(point.dampingRateHz)}`
              : ""}
            {point.leakage != null
              ? ` | leakage ${formatNumber(point.leakage)}`
              : ""}
          </small>
        </Button>
        <Button
          aria-label={`Load mode ${point.mode} in 3D`}
          className="fm-frequency-domain-chart__mode"
          disabled={!point.hasField}
          size="sm"
          type="button"
          variant="secondary"
          onClick={() => onPlotMode?.(model.points[point.rowIndex]!)}
        >
          Load in 3D
        </Button>
        </div>
      ))}
    </FrequencyDomainEChartsFrame>
  );
}

export function FrequencyDomainDispersionChart({
  model,
  onSelectPoint,
}: {
  model: FrequencyDomainChartBuildResult<EigenDispersionPoint>;
  onSelectPoint?: (point: EigenDispersionPoint) => void;
}) {
  const resolvePoint = (event: unknown) => {
    const rowIndex = frequencyDomainSelectableSeriesPointIndexFromChartEvent(
      event,
      model.series,
    );
    return rowIndex == null ? null : model.points[rowIndex] ?? null;
  };

  const hasHybridizationData = model.points.some(
    (point) =>
      typeof point.modeHybridizationIndex === "number" &&
      Number.isFinite(point.modeHybridizationIndex),
  );

  return (
    <FrequencyDomainSeriesChart
      droppedPointCount={model.droppedPointCount}
      onChartClick={(event) => {
        const point = resolvePoint(event);
        if (point) onSelectPoint?.(point);
      }}
      series={model.series}
      title="Bloch / Floquet dispersion"
      xLabel="k-path s [rad/m]"
    >
      {hasHybridizationData ? (
        <div
          aria-label="Mode hybridization index legend"
          className="flex w-full items-center gap-2 text-[11px] text-[var(--fm-text-muted)]"
        >
          <span>Magnon (χ_ph = 0)</span>
          <span
            aria-hidden="true"
            className="h-2 flex-1 rounded-full"
            style={{ background: HYBRIDIZATION_GRADIENT_CSS }}
          />
          <span>Polaron (0.5)</span>
          <span>Phonon (1)</span>
        </div>
      ) : null}
      {model.points.slice(0, 4).map((point) => {
        const pointLabel = dispersionPointLabel(point);
        return (
          <Button
            aria-label={`Select dispersion ${pointLabel}`}
            className="fm-frequency-domain-chart__mode"
            key={`${point.sampleIndex}:${point.rawModeIndex}:${point.pathS}`}
            size="sm"
            type="button"
            variant="secondary"
            onClick={() => onSelectPoint?.(point)}
          >
            <Eye aria-hidden="true" size={13} />
            <span>{pointLabel}</span>
            <small>
              {formatFrequencyHz(point.frequencyHz)}
              {point.branchId ? ` | branch ${point.branchId}` : ""}
              {point.modeHybridizationIndex != null
                ? ` | χ_ph ${point.modeHybridizationIndex.toFixed(2)}`
                : ""}
              {point.linewidthHz != null
                ? ` | linewidth ${formatFrequencyHz(point.linewidthHz)}`
                : ""}
            </small>
          </Button>
        );
      })}
    </FrequencyDomainSeriesChart>
  );
}

function dispersionPointLabel(point: EigenDispersionPoint): string {
  const sample = `sample ${point.sampleIndex}`;
  const mode = `mode ${point.rawModeIndex}`;
  return point.sampleLabel
    ? `${point.sampleLabel} ${sample}, ${mode}`
    : `${sample}, ${mode}`;
}

export function FrequencyDomainResponseChart({
  model,
  onPlotPoint,
  onSelectPoint,
}: {
  model: FrequencyDomainChartBuildResult<FrequencyResponsePoint>;
  onPlotPoint?: (point: FrequencyResponsePoint) => void;
  onSelectPoint?: (point: FrequencyResponsePoint) => void;
}) {
  const observableOptions = useMemo(
    () => responseObservableOptions(model.points),
    [model.points],
  );
  const [selectedObservable, setSelectedObservable] = useState(
    () => observableOptions[0]?.value ?? "response",
  );
  const effectiveObservable =
    observableOptions.find((option) => option.value === selectedObservable)
      ?.value ??
    observableOptions[0]?.value ??
    "response";
  const quantityOptions = useMemo(
    () => responseQuantityOptions(model.series, model.points, effectiveObservable),
    [effectiveObservable, model.points, model.series],
  );
  const [selectedQuantity, setSelectedQuantity] = useState("amplitude");
  const effectiveQuantity =
    quantityOptions.find((option) => option.value === selectedQuantity)?.value ??
    quantityOptions[0]?.value ??
    "amplitude";
  const chartSeries = useMemo(
    () =>
      filterResponseChartSeries(
        model.series,
        model.points,
        effectiveObservable,
        effectiveQuantity,
      ),
    [effectiveObservable, effectiveQuantity, model.points, model.series],
  );
  const chartPoints = useMemo(
    () =>
      model.points.filter((point) => point.observableId === effectiveObservable),
    [effectiveObservable, model.points],
  );
  const resolvePoint = (event: unknown) => {
    const rowIndex = frequencyDomainSeriesPointIndexFromChartEvent(event);
    return rowIndex == null ? null : model.points[rowIndex] ?? null;
  };

  return (
    <FrequencyDomainSeriesChart
      droppedPointCount={model.droppedPointCount}
      onChartClick={(event) => {
        const point = resolvePoint(event);
        if (point) onSelectPoint?.(point);
      }}
      onChartDoubleClick={(event) => {
        const point = resolvePoint(event);
        if (point) onPlotPoint?.(point);
      }}
      series={chartSeries}
      title="Driven FMR frequency response"
      xLabel="frequency"
    >
      <div className="fm-frequency-domain-chart__controls">
        <div className="fm-frequency-domain-chart__control">
          <span>Response component</span>
          <SegmentedControl
            aria-label="Response component"
            options={observableOptions}
            value={effectiveObservable}
            onValueChange={setSelectedObservable}
          />
        </div>
        <div className="fm-frequency-domain-chart__control">
          <span>Chart quantity</span>
          <SegmentedControl
            aria-label="Chart quantity"
            options={quantityOptions.map((option) => ({
              label: `${option.label} [${option.unit}]`,
              value: option.value,
            }))}
            value={effectiveQuantity}
            onValueChange={setSelectedQuantity}
          />
        </div>
      </div>
      {keyedOccurrences(chartPoints, (point) => JSON.stringify([
        point.observableId,
        point.frequencyIndex ?? point.frequencyHz,
        point.fieldId,
      ])).map(({ item: point, key }, index) => {
        const pointIndex = point.frequencyIndex ?? index;
        const frequencyLabel = formatFrequencyHz(point.frequencyHz);
        return (
          <div
            className="fm-frequency-domain-chart__point-actions"
            key={key}
          >
            <Button
              aria-label={`Select response point ${pointIndex} at ${frequencyLabel}`}
              className="fm-frequency-domain-chart__mode"
              size="sm"
              type="button"
              variant="secondary"
              onClick={() => onSelectPoint?.(point)}
            >
              <Eye aria-hidden="true" size={13} />
              <span>
                {point.observableId}: {frequencyLabel}
              </span>
              <small>{point.fieldId ? "field ready" : "field missing"}</small>
            </Button>
            <Button
              aria-label={`Load response field ${pointIndex} at ${frequencyLabel}`}
              className="fm-frequency-domain-chart__mode"
              disabled={!point.fieldId}
              size="sm"
              type="button"
              variant="secondary"
              onClick={() => onPlotPoint?.(point)}
            >
              Load in 3D
            </Button>
          </div>
        );
      })}
    </FrequencyDomainSeriesChart>
  );
}

interface ResponseChartOption {
  label: string;
  unit?: string;
  value: string;
}

function responseObservableOptions(
  points: readonly FrequencyResponsePoint[],
): ResponseChartOption[] {
  const seen = new Set<string>();
  const options: ResponseChartOption[] = [];
  for (const point of points) {
    if (seen.has(point.observableId)) continue;
    seen.add(point.observableId);
    options.push({
      label: responseObservableLabel(point.observableId),
      value: point.observableId,
    });
  }
  return options.length > 0
    ? options.toSorted((left, right) =>
        responseObservableSortKey(left.value) - responseObservableSortKey(right.value) ||
        left.label.localeCompare(right.label),
      )
    : [{ label: "response", value: "response" }];
}

function responseQuantityOptions(
  series: readonly FrequencyDomainChartSeries[],
  points: readonly FrequencyResponsePoint[],
  observableId: string,
): ResponseChartOption[] {
  const rowIndices = new Set(
    points.flatMap((point, rowIndex) =>
      point.observableId === observableId ? [rowIndex] : [],
    ),
  );
  const options = series.flatMap((entry) =>
    entry.points.some((point) => rowIndices.has(point.rowIndex))
      ? [
          {
            label: entry.label,
            unit: entry.unit,
            value: entry.quantity,
          },
        ]
      : [],
  );
  return options.length > 0
    ? options
    : [{ label: "Amplitude", unit: "not published", value: "amplitude" }];
}

function filterResponseChartSeries(
  series: readonly FrequencyDomainChartSeries[],
  points: readonly FrequencyResponsePoint[],
  observableId: string,
  quantity: string,
): FrequencyDomainChartSeries[] {
  const rowIndices = new Set(
    points.flatMap((point, rowIndex) =>
      point.observableId === observableId ? [rowIndex] : [],
    ),
  );
  return series.flatMap((entry) => {
    if (entry.quantity !== quantity) return [];
    const filteredPoints = entry.points.filter((point) =>
      rowIndices.has(point.rowIndex),
    );
    return filteredPoints.length > 0 ? [{ ...entry, points: filteredPoints }] : [];
  });
}

function responseObservableLabel(value: string): string {
  switch (value) {
    case "mx":
    case "m_x":
      return "mx";
    case "my":
    case "m_y":
      return "my";
    case "mz":
    case "m_z":
      return "mz";
    case "magnitude":
    case "mag":
    case "|m|":
      return "|m|";
    default:
      return value;
  }
}

function responseObservableSortKey(value: string): number {
  switch (responseObservableLabel(value)) {
    case "mx":
      return 0;
    case "my":
      return 1;
    case "mz":
      return 2;
    case "|m|":
      return 3;
    default:
      return 10;
  }
}

function FrequencyDomainSeriesChart({
  children,
  droppedPointCount,
  onChartClick,
  onChartDoubleClick,
  series,
  title,
  xLabel,
}: {
  children?: ReactNode;
  droppedPointCount: number;
  onChartClick?: (event: unknown) => void;
  onChartDoubleClick?: (event: unknown) => void;
  series: readonly FrequencyDomainChartSeries[];
  title: string;
  xLabel: string;
}) {
  const chartSeries = series.filter((entry) => entry.points.length > 0);
  const pointCount = chartSeries.reduce(
    (count, entry) => count + entry.points.length,
    0,
  );

  return (
    <FrequencyDomainEChartsFrame
      droppedPointCount={droppedPointCount}
      onChartClick={onChartClick}
      onChartDoubleClick={onChartDoubleClick}
      model={frequencySeriesRenderModel(chartSeries, title, xLabel)}
      pointCount={pointCount}
      title={title}
    >
      {chartSeries.slice(0, 4).map((entry) => (
        <span key={entry.id}>
          {entry.label}: {entry.points.length} samples
        </span>
      ))}
      {children}
    </FrequencyDomainEChartsFrame>
  );
}

function FrequencyDomainEChartsFrame({
  children, droppedPointCount, model, onChartClick, onChartDoubleClick, pointCount, title,
}: {
  children: ReactNode;
  droppedPointCount: number;
  model: ChartRenderModel;
  onChartClick?: (event: unknown) => void;
  onChartDoubleClick?: (event: unknown) => void;
  pointCount: number;
  title: string;
}) {
  const exportRef = useRef<ChartRendererOwner | null>(null);
  return (
    <div role="group" aria-label={title} className="fm-frequency-domain-chart" data-renderer="echarts">
      <div className="fm-frequency-domain-chart__header">
        <span>{title}</span>
        <small>
          ECharts, {pointCount} points
          {droppedPointCount > 0 ? `, ${droppedPointCount} dropped` : ""}
        </small>
      </div>
      {pointCount > 0 ? (
        <EChartsCanvasSurface
          className="fm-frequency-domain-chart__canvas"
          exportRef={exportRef}
          model={model}
          onClick={onChartClick}
          onDoubleClick={onChartDoubleClick}
        >
          <div className="fm-frequency-domain-chart__summary">{children}</div>
        </EChartsCanvasSurface>
      ) : (
        <div className="fm-frequency-domain-chart__empty">No chartable frequency-domain samples.</div>
      )}
      <ChartExportControls model={model} rendererRef={exportRef} />
    </div>
  );
}

export function spectrumPointIndexFromChartEvent(event: unknown): number | null {
  const data =
    event && typeof event === "object" && "data" in event
      ? (event as { data?: unknown }).data
      : null;
  if (!Array.isArray(data)) return null;
  const rowIndex = data[2];
  return typeof rowIndex === "number" && Number.isInteger(rowIndex)
    ? rowIndex
    : null;
}

export function frequencyDomainSeriesPointIndexFromChartEvent(
  event: unknown,
): number | null {
  const data =
    event && typeof event === "object" && "data" in event
      ? (event as { data?: unknown }).data
      : null;
  const value =
    data && typeof data === "object" && !Array.isArray(data) && "value" in data
      ? (data as { value?: unknown }).value
      : data;
  if (!Array.isArray(value)) return null;
  const rowIndex = value[2];
  return typeof rowIndex === "number" && Number.isInteger(rowIndex)
    ? rowIndex
    : null;
}

export function frequencyDomainSelectableSeriesPointIndexFromChartEvent(
  event: unknown,
  series: readonly FrequencyDomainChartSeries[],
): number | null {
  const record = event && typeof event === "object"
    ? event as { seriesId?: unknown; seriesIndex?: unknown }
    : null;
  if (
    !record ||
    typeof record.seriesId !== "string" ||
    record.seriesId.length === 0
  ) {
    return null;
  }
  if (
    typeof record.seriesIndex !== "number" ||
    !Number.isInteger(record.seriesIndex) ||
    record.seriesIndex < 0
  ) {
    return null;
  }

  const selectedSeries = compatibleFrequencySeries(series)[record.seriesIndex];
  if (
    !selectedSeries ||
    selectedSeries.id !== record.seriesId ||
    isReferenceChartQuantity(selectedSeries.quantity)
  ) {
    return null;
  }

  const rowIndex = frequencyDomainSeriesPointIndexFromChartEvent(event);
  return rowIndex != null && rowIndex >= 0 ? rowIndex : null;
}

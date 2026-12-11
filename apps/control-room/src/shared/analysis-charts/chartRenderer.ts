import type { EChartsOption } from "echarts";

import {
  escapeHtml,
  formatPhysicsSymbolHtml,
  logAxisLabelFormatter,
  parseLabelAndUnit,
  sanitizeLabelText,
  scaledAxisLabelFormatter,
  type AxisScale,
} from "./scientificChartFormatting";
import {
  chartAxisName,
  chartValueExtrema,
  createChartDisplayTransform,
  createChartYAxisDisplayTransforms,
  type ChartDisplayTransform,
} from "./chartScalePolicy";
import {
  DEFAULT_CHART_TOKENS,
  rgbaWithAlpha,
  type ChartColorName,
  type FullmagChartTokens,
} from "./fullmagChartTokens";
import type { ChartScientificTrust } from "./chartScientificTrust";
import { resolveStageLabelForX } from "./chartAxisInteraction";
import {
  interpolateHybridizationColor,
  meanHybridizationIndex,
  type HybridizationColorStops,
} from "@/shared/domain/analysis/hybridizationColorScale";

const MAX_TOTAL_INTERACTIVE_LINE_POINTS = 5_000;

export type ChartYScaleMode = "linear" | "log";
export type ChartAxisSlot = 0 | 1;
export type ChartGridStyle = "subtle" | "full" | "none";

export interface ChartTwinXAxis {
  label: string;
  unit: string;
  samples: readonly { x: number; value: number }[];
}

export interface ChartReferenceLine {
  value: number;
  label?: string;
}

export interface ChartAxisDomain {
  min?: number | null;
  max?: number | null;
}

export interface ChartStageMarker {
  /** Stage start X coordinate in canonical SI units (or step index matching xAxis). */
  x: number;
  /** Quiet top label for the vertical dashed boundary hairline. */
  label: string;
  /** Optional stage end X coordinate so tooltips can display the active stage label. */
  xEnd?: number;
  /** Optional fuller stage name for tooltip header (falls back to `label`). */
  stageName?: string;
}

export interface ChartDeltaCursors {
  /** Cursor A position in canonical X units. */
  a: number;
  /** Cursor B position in canonical X units. */
  b: number;
  /** Whether A/B cursors & shaded measurement span are visible. */
  enabled: boolean;
}

export interface ChartPointSelectionPayload {
  xSI: number;
  ySI: number;
  unit: string;
  xUnit: string;
  seriesId: string;
  seriesLabel: string;
  pointIndex: number;
  rowIndex: number;
  stageLabel?: string | null;
}

export interface ChartAxisRangeChangePayload {
  axis: "x" | "y1" | "y2";
  min: number;
  max: number;
}

export type ChartRenderStatus =
  | "loading"
  | "ready"
  | "stale"
  | "unsupported"
  | "empty"
  | "degraded"
  | "error"
  | "aborted";

export interface ChartRenderPoint {
  branchId?: string | null;
  breakBefore?: boolean;
  itemId?: string | null;
  modeHybridizationIndex?: number | null;
  rowIndex: number;
  sampleId?: string | null;
  x: number;
  y: number;
}

export interface ChartRenderResultCoordinate {
  axisId: string;
  label: string | null;
  scalarSI: number | null;
  token: string;
  vector3SI: readonly [number, number, number] | null;
}

export interface ChartRenderResultSelectionRef {
  branchId: string | null;
  itemId: string | null;
  ordinal: number;
  sampleId: string | null;
}

export interface ChartRenderSeries {
  /** Stable palette slot supplied by the model builder when visibility is filtered. */
  colorIndex?: number;
  /** Explicit Catppuccin token name (e.g. "blue", "teal", "green", "peach", "mauve"). */
  colorToken?: ChartColorName;
  /** Emphasized primary trace (renders at 2.0px instead of 1.8px). */
  emphasized?: boolean;
  /** Optional physics symbol label (e.g. "⟨m_z⟩", "E_tot", "τ_max") for rich tooltip. */
  symbolLabel?: string;
  /** Optional stroke dash override (`"solid" | "dashed" | "dotted"`). */
  lineStyleType?: "solid" | "dashed" | "dotted";
  /** Optional stroke width override in pixels. */
  lineWidth?: number;
  /** Optional explicit area gradient fill override (overrides single-series default when set). */
  areaFill?: boolean;
  /** Optional explicit visible point markers override. */
  showMarkers?: boolean;
  id: string;
  kind: "line" | "scatter";
  label: string;
  points: readonly ChartRenderPoint[];
  /** Whether points may be used as semantic selection targets; defaults to true. */
  selectable?: boolean;
  unit: string;
  yAxis: number;
}

export interface ChartRenderYAxis {
  label: string;
  unit: string;
  scale?: ChartYScaleMode;
  domain?: ChartAxisDomain | null;
  tag?: string;
}

export interface ChartRenderModel {
  ariaLabel: string;
  droppedPointCount?: number;
  key: string;
  provenance?: {
    artifactPath?: string | null;
    contentDigest?: string | null;
    dataRevision: string | number | null;
    decimation: string;
    datasetId?: string | null;
    datasetRevision?: string | null;
    descriptorId?: string;
    displayUnits?: Record<string, string>;
    fixedCoordinates?: readonly ChartRenderResultCoordinate[];
    projectionId?: string | null;
    projectionRevision?: string | null;
    query: string;
    resourceKey: string;
    selectionRefs?: readonly ChartRenderResultSelectionRef[];
    sessionId?: string | null;
    runId?: string | null;
    stageId?: string | null;
    backend?: string | null;
    device?: string | null;
    precision?: string | null;
    provenance?: string | null;
    qualification?: string | null;
    schemaVersion?: string | null;
    scientificTrust?: ChartScientificTrust;
  };
  series: readonly ChartRenderSeries[];
  status: ChartRenderStatus;
  statusMessage?: string;
  xAxis: { label: string; unit: string; domain?: ChartAxisDomain | null };
  yAxes: readonly ChartRenderYAxis[];
  /** Global Y1 scale mode (`"linear" | "log"`); per-axis `yAxes[i].scale` overrides when set. */
  yScale?: ChartYScaleMode;
  /** Enable Twin Y1 | Y2 visual indicators on axes and tooltip. */
  twinY?: boolean;
  /** Explicit X axis numeric bounds (in canonical X units). */
  xDomain?: ChartAxisDomain | null;
  /** Explicit left Y1 axis numeric bounds (in canonical Y1 units). */
  y1Domain?: ChartAxisDomain | null;
  /** Explicit right Y2 axis numeric bounds (in canonical Y2 units). */
  y2Domain?: ChartAxisDomain | null;
  /** Vertical dashed stage boundary hairlines (ZERO colored background stage tint boxes). */
  stageMarkers?: readonly ChartStageMarker[];
  /** Synchronized A/B delta measurement cursors. */
  deltaCursors?: ChartDeltaCursors | null;
  /** Hovered legend series ID to isolate cleanly (dims sibling traces to 0.2 opacity, ZERO glow). */
  highlightedSeriesId?: string | null;
  /** Subtle top-to-bottom area gradient fill ONLY when exactly 1 line series is rendered (default: true). */
  singleSeriesAreaFill?: boolean;
  /** Hide X-axis tick labels (useful for stacked synchronized panes). */
  hideXLabels?: boolean;
  /** Optional secondary top X2 axis (Twin X). */
  twinXAxis?: ChartTwinXAxis | null;
  /** Optional horizontal dashed reference/threshold line on Y1. */
  referenceLine?: ChartReferenceLine | null;
  /** Background split-line grid density (`"subtle"` horizontal-only default, `"full"`, or `"none"`). */
  gridStyle?: ChartGridStyle;
}

export type ChartResultExportContext = Pick<
  NonNullable<ChartRenderModel["provenance"]>,
  | "datasetId"
  | "datasetRevision"
  | "fixedCoordinates"
  | "projectionId"
  | "projectionRevision"
  | "runId"
  | "selectionRefs"
  | "stageId"
> & Partial<Pick<NonNullable<ChartRenderModel["provenance"]>, "decimation" | "provenance">>;

export type ChartRendererEventName = "click" | "dblclick" | "dataZoom" | "legendselectchanged";

interface ChartRendererDispatchAction {
  type: string;
  start?: number;
  end?: number;
  startValue?: number;
  endValue?: number;
}

interface ChartRendererDispatchOptions {
  flush?: boolean;
  silent?: boolean;
}

export interface ChartRendererInstance {
  convertFromPixel?(
    finder: string | { seriesIndex?: number; gridIndex?: number; xAxisIndex?: number; yAxisIndex?: number },
    value: number | number[],
  ): number | number[];
  convertToPixel?(
    finder: string | { seriesIndex?: number; gridIndex?: number; xAxisIndex?: number; yAxisIndex?: number },
    value: number | number[],
  ): number | number[];
  dispatchAction?(action: ChartRendererDispatchAction, options?: ChartRendererDispatchOptions): void;
  dispose(): void;
  getDataURL(options?: { pixelRatio?: number; type?: string }): string;
  getOption?(): unknown;
  group?: string;
  off?(name: ChartRendererEventName, listener: (event: unknown) => void): void;
  on?(name: ChartRendererEventName, listener: (event: unknown) => void): void;
  resize(): void;
  setOption(
    option: EChartsOption,
    options?: boolean | { notMerge?: boolean; replaceMerge?: string | string[] },
  ): void;
}

export interface ChartRendererEngine {
  init(element: HTMLElement): ChartRendererInstance;
}

export interface ChartRendererListeners {
  click?: (event: unknown) => void;
  dblclick?: (event: unknown) => void;
  dataZoom?: (event: unknown) => void;
  legendselectchanged?: (event: unknown) => void;
}

export interface ChartRendererOwner {
  dispose(): void;
  exportPng(): string | null;
  fitView(): void;
  mount(element: HTMLElement): void;
  setRange(fromValue: number, toValue: number): void;
  resize(): void;
  update(model: ChartRenderModel, tokens?: FullmagChartTokens): void;
}

export function createChartRendererOwner(
  engine: ChartRendererEngine,
  listeners: ChartRendererListeners = {},
): ChartRendererOwner {
  let chart: ChartRendererInstance | null = null;
  let disposed = false;
  let hasUsedTwinX = false;
  const entries = Object.entries(listeners) as [
    ChartRendererEventName,
    (event: unknown) => void,
  ][];
  const boundEntries: [ChartRendererEventName, (event: unknown) => void][] = [];
  return {
    dispose() {
      if (disposed) return;
      disposed = true;
      if (chart) {
        for (const [name, listener] of boundEntries) chart.off?.(name, listener);
        chart.dispose();
      }
      boundEntries.length = 0;
      chart = null;
    },
    exportPng() {
      return disposed || !chart
        ? null
        : chart.getDataURL({ pixelRatio: 2, type: "png" });
    },
    fitView() {
      if (!disposed && chart) {
        chart.dispatchAction?.({ type: "dataZoom", start: 0, end: 100 }, { silent: true });
      }
    },
    setRange(fromValue, toValue) {
      if (!disposed && chart) {
        chart.dispatchAction?.(
          { type: "dataZoom", startValue: fromValue, endValue: toValue },
          { silent: true },
        );
      }
    },
    mount(element) {
      if (disposed || chart) return;
      chart = engine.init(element);
      for (const [name, listener] of entries) {
        const boundListener = name === "dataZoom"
          ? (event: unknown) => listener(normalizeDataZoomEvent(chart, event))
          : listener;
        boundEntries.push([name, boundListener]);
        chart.on?.(name, boundListener);
      }
    },
    resize() {
      if (!disposed) chart?.resize();
    },
    update(model, tokens) {
      if (!disposed && chart) {
        if (model.twinXAxis) hasUsedTwinX = true;
        chart.setOption(chartRenderModelToEChartsOption(model, tokens), {
          notMerge: false,
          replaceMerge: hasUsedTwinX ? ["series", "xAxis", "yAxis"] : ["series", "yAxis"],
        });
      }
    },
  };
}

type DataZoomRecord = Record<string, unknown>;

function asDataZoomRecord(value: unknown): DataZoomRecord | null {
  return value && typeof value === "object" ? value as DataZoomRecord : null;
}

function finiteDataZoomNumber(value: unknown): number | null {
  if (typeof value !== "number" && typeof value !== "string") return null;
  if (typeof value === "string" && value.trim() === "") return null;
  const number = Number(value);
  return Number.isFinite(number) ? number : null;
}

function dataZoomOptions(chart: ChartRendererInstance | null): DataZoomRecord[] {
  if (!chart?.getOption) return [];
  const option = asDataZoomRecord(chart.getOption());
  if (!option) return [];
  const dataZoom = option.dataZoom;
  const entries = Array.isArray(dataZoom) ? dataZoom : dataZoom ? [dataZoom] : [];
  return entries.map(asDataZoomRecord).filter((entry): entry is DataZoomRecord => entry !== null);
}

function dataZoomOptionForEvent(
  options: readonly DataZoomRecord[],
  event: DataZoomRecord,
): DataZoomRecord | null {
  const eventId = event.dataZoomId;
  const dataZoomIndex = finiteDataZoomNumber(event.dataZoomIndex);
  const index = dataZoomIndex !== null && Number.isInteger(dataZoomIndex) && dataZoomIndex >= 0
    ? dataZoomIndex
    : null;

  if (eventId !== undefined && eventId !== null) {
    const byId = options.find((option) => option.id === eventId) ?? null;
    if (!byId) return null;
    if (index !== null && options[index] !== byId) return null;
    return byId;
  }
  if (index !== null) return options[index] ?? null;
  return options.length === 1 ? options[0] ?? null : null;
}

function normalizeDataZoomEntry(
  entry: unknown,
  options: readonly DataZoomRecord[],
): unknown {
  const record = asDataZoomRecord(entry);
  if (!record) return entry;

  // Keep value-based actions authoritative; only percentage-only user actions
  // need the calculated values exposed by ECharts' public option snapshot.
  const explicitStartValue = finiteDataZoomNumber(record.startValue);
  const explicitEndValue = finiteDataZoomNumber(record.endValue);
  if (explicitStartValue !== null && explicitEndValue !== null) return entry;
  if ("startValue" in record || "endValue" in record) return entry;

  const option = dataZoomOptionForEvent(options, record);
  if (!option) return entry;
  const startValue = finiteDataZoomNumber(option.startValue);
  const endValue = finiteDataZoomNumber(option.endValue);
  if (startValue === null || endValue === null) return entry;

  return { ...record, startValue, endValue };
}

function normalizeDataZoomEvent(chart: ChartRendererInstance | null, event: unknown): unknown {
  const record = asDataZoomRecord(event);
  if (!record) return event;
  const options = dataZoomOptions(chart);
  const batch = record.batch;
  if (Array.isArray(batch)) {
    return {
      ...record,
      batch: batch.map((entry) => normalizeDataZoomEntry(entry, options)),
    };
  }
  return normalizeDataZoomEntry(record, options);
}

// ===== Scale computation =====

function computeXScale(model: ChartRenderModel): ChartDisplayTransform {
  return createChartDisplayTransform(
    model.xAxis.unit,
    chartValueExtrema(iterateXValues(model.series)),
    model.provenance?.displayUnits?.x,
  );
}

function computeYScales(
  model: ChartRenderModel,
  axes: readonly { label: string; unit: string }[],
): ChartDisplayTransform[] {
  const preferredUnits = axes.map((_, axisIndex) => {
    const requested: string[] = [];
    for (const series of model.series) {
      if (series.yAxis !== axisIndex) continue;
      const unit = model.provenance?.displayUnits?.[`y:${series.id}`];
      if (unit) requested.push(unit);
    }
    return requested.length > 0 && requested.every((unit) => unit === requested[0])
      ? requested[0]
      : null;
  });
  return createChartYAxisDisplayTransforms(axes, model.series, preferredUnits);
}

function axisScale(transform: ChartDisplayTransform): AxisScale {
  return { factor: transform.factor, prefix: "" };
}

function seriesDisplayName(
  series: ChartRenderSeries,
  transforms: readonly ChartDisplayTransform[],
): string {
  const transform =
    transforms[series.yAxis] ?? createChartDisplayTransform(series.unit, null);
  return sanitizeLabelText(chartAxisName(series.label, transform));
}

function chartYAxisCount(series: readonly ChartRenderSeries[]): number {
  let count = 1;
  for (const entry of series) count = Math.max(count, entry.yAxis + 1);
  return count;
}

function* iterateXValues(series: readonly ChartRenderSeries[]): Iterable<number> {
  for (const entry of series) {
    for (const point of entry.points) yield point.x;
  }
}

function chartSeriesColor(
  series: ChartRenderSeries,
  visibleIndex: number,
  tokens: FullmagChartTokens,
): string | undefined {
  if (series.colorToken && tokens.chartColors?.[series.colorToken]) {
    return tokens.chartColors[series.colorToken];
  }
  const palette = tokens.palette;
  if (palette.length === 0) return undefined;
  const explicitIndex =
    Number.isInteger(series.colorIndex) && series.colorIndex! >= 0
      ? series.colorIndex!
      : null;
  if (explicitIndex !== null) {
    return palette[explicitIndex % palette.length];
  }
  const defaultPalette =
    tokens.shadcnPalette && tokens.shadcnPalette.length > 0 && tokens.palette === DEFAULT_CHART_TOKENS.palette
      ? tokens.shadcnPalette
      : palette;
  return defaultPalette[visibleIndex % defaultPalette.length];
}

function resolveAxisScaleMode(
  model: ChartRenderModel,
  axisIndex: number,
): ChartYScaleMode {
  const axisScaleMode = model.yAxes[axisIndex]?.scale;
  if (axisScaleMode === "log" || axisScaleMode === "linear") return axisScaleMode;
  if (axisIndex === 0 && (model.yScale === "log" || model.yScale === "linear")) {
    return model.yScale;
  }
  return "linear";
}

function resolveDomainBound(
  value: number | null | undefined,
  isLog: boolean,
): number | undefined {
  if (value === null || value === undefined || !Number.isFinite(value)) return undefined;
  if (isLog && value <= 0) return undefined;
  return value;
}

function computeAxisRangesForDecorations(
  model: ChartRenderModel,
): { xMin: number | null; xMax: number | null; y1Min: number | null; y1Max: number | null } {
  let xMin = Number.POSITIVE_INFINITY;
  let xMax = Number.NEGATIVE_INFINITY;
  let y1Min = Number.POSITIVE_INFINITY;
  let y1Max = Number.NEGATIVE_INFINITY;
  for (const entry of model.series) {
    for (const point of entry.points) {
      if (Number.isFinite(point.x)) {
        if (point.x < xMin) xMin = point.x;
        if (point.x > xMax) xMax = point.x;
      }
      if (entry.yAxis === 0 && Number.isFinite(point.y)) {
        if (point.y < y1Min) y1Min = point.y;
        if (point.y > y1Max) y1Max = point.y;
      }
    }
  }
  return {
    xMin: Number.isFinite(xMin) ? xMin : null,
    xMax: Number.isFinite(xMax) ? xMax : null,
    y1Min: Number.isFinite(y1Min) ? y1Min : null,
    y1Max: Number.isFinite(y1Max) ? y1Max : null,
  };
}

/**
 * Converts a neutral ChartRenderModel to pure shadcn/ui Catppuccin ECharts options.
 *
 * Key invariants:
 * - `animation: false` for all live/scientific updates (zero re-animation jitter).
 * - `sampling` is NEVER set; data is already server-decimated (minmax_lttb).
 * - ZERO `shadowBlur` / `shadowColor` neon glow on curves.
 * - Horizontal-only dashed gridlines (`[3, 3]`), `axisLine: { show: false }`, `axisTick: { show: false }`.
 * - Crisp `y = 0` solid reference line when zero lies inside a linear Y1 range.
 * - Pure crisp lines (`width: 1.8`, no `areaStyle`) for multi-series charts; subtle
 *   top-to-bottom linear gradient `areaStyle` (`0.16 -> 0`) ONLY for single-series line charts.
 * - Rich HTML-escaped shadcn `<ChartTooltipContent>` tooltip with `8×8px rounded-[2px]`
 *   color squares, STIX physics symbols, tabular numerals, and active stage label.
 * - Canvas receives resolved token values, never CSS variable strings.
 */
export function chartRenderModelToEChartsOption(
  model: ChartRenderModel,
  tokens?: FullmagChartTokens,
): EChartsOption {
  const resolvedTokens = tokens ?? DEFAULT_CHART_TOKENS;
  const palette = resolvedTokens.palette;

  // Compute Y-axis count from series & explicit yAxes
  const yAxisCount = Math.max(chartYAxisCount(model.series), model.twinY ? 2 : 1);
  const yAxes: readonly ChartRenderYAxis[] =
    model.yAxes.length > 0 ? model.yAxes : [{ label: "", unit: "" }];
  const normalizedYAxes: ChartRenderYAxis[] = Array.from({ length: yAxisCount }, (_, idx) => {
    const existing = yAxes[idx];
    return existing ?? { label: "", unit: "" };
  });

  const selectableLinePointCount = model.series.reduce(
    (count, series) =>
      count + (series.kind === "line" && series.selectable !== false
        ? series.points.length
        : 0),
    0,
  );
  const linePointTargetsWithinBudget =
    selectableLinePointCount <= MAX_TOTAL_INTERACTIVE_LINE_POINTS;

  // Auto-scale axes
  const xScale = computeXScale(model);
  const yScales = computeYScales(model, normalizedYAxes);
  const hybridizationStops: HybridizationColorStops | null =
    palette.length >= 6
      ? {
          magnon: palette[0]!,
          polaron: palette[4]!,
          phonon: palette[5]!,
        }
      : null;
  const seriesByDisplayName = new Map<string, { series: ChartRenderSeries; color: string }>();
  const seriesColors: string[] = [];
  const seriesHybridization: boolean[] = [];
  model.series.forEach((series, visibleIndex) => {
    const seriesMeanChiPh = hybridizationStops
      ? meanHybridizationIndex(
          series.points.map((point) => point.modeHybridizationIndex),
        )
      : null;
    const hasHybridizationColoring =
      hybridizationStops !== null && seriesMeanChiPh !== null;
    const color = hasHybridizationColoring
      ? interpolateHybridizationColor(seriesMeanChiPh, hybridizationStops)
      : (chartSeriesColor(series, visibleIndex, resolvedTokens) ?? resolvedTokens.accent);
    seriesColors.push(color);
    seriesHybridization.push(hasHybridizationColoring);
    seriesByDisplayName.set(seriesDisplayName(series, yScales), { series, color });
  });

  const textMuted = resolvedTokens.textMuted;
  const textSecondary = resolvedTokens.textSecondary;
  const textPrimary = resolvedTokens.textPrimary;
  const textInverse = resolvedTokens.textInverse;
  const fontFamily = resolvedTokens.fontFamily;
  const fontMono = resolvedTokens.fontMono;
  const fontSymbol = resolvedTokens.fontSymbol;
  const borderStrong = resolvedTokens.borderStrong;
  const borderSubtle = resolvedTokens.borderSubtle;
  const bgPopover = resolvedTokens.bgPopover;
  const bgField = resolvedTokens.bgField;
  const y2AccentColor = resolvedTokens.chartColors?.peach ?? resolvedTokens.accent;
  const accentColor = resolvedTokens.accent;
  const warningHue = resolvedTokens.warningHue;
  const isLightTheme = resolvedTokens.theme === "light";

  const hasTwinY = Boolean(model.twinY) || yAxisCount > 1;
  const ranges = computeAxisRangesForDecorations(model);
  const y1ScaleMode = resolveAxisScaleMode(model, 0);
  const effectiveY1Min = model.y1Domain?.min ?? normalizedYAxes[0]?.domain?.min ?? ranges.y1Min;
  const effectiveY1Max = model.y1Domain?.max ?? normalizedYAxes[0]?.domain?.max ?? ranges.y1Max;

  // Build shared markLine decorations (crisp y=0 line, stage boundary hairlines, A/B delta cursors)
  const markLineData: Array<Record<string, unknown>> = [];
  if (
    y1ScaleMode === "linear" &&
    effectiveY1Min !== null &&
    effectiveY1Max !== null &&
    effectiveY1Min < 0 &&
    effectiveY1Max > 0
  ) {
    markLineData.push({
      yAxis: 0,
      silent: true,
      lineStyle: { color: borderStrong, width: 1, type: "solid" },
      label: { show: false },
    });
  }

  if (model.stageMarkers && model.stageMarkers.length > 0) {
    const hasNonDegenerateXSpan =
      ranges.xMin !== null && ranges.xMax !== null && ranges.xMax > ranges.xMin;
    for (const marker of model.stageMarkers) {
      if (!Number.isFinite(marker.x)) continue;
      // Skip stage boundary sitting flush on the left axis edge when multi-stage span exists
      if (hasNonDegenerateXSpan && ranges.xMin !== null && marker.x <= ranges.xMin) {
        continue;
      }
      markLineData.push({
        xAxis: marker.x,
        silent: true,
        lineStyle: { color: borderStrong, width: 1, type: [3, 3] },
        label: {
          show: Boolean(marker.label),
          formatter: sanitizeLabelText(marker.label),
          position: "insideEndTop",
          color: textMuted,
          fontFamily,
          fontSize: 9.5,
          fontWeight: 500,
          distance: [4, 2],
        },
      });
    }
  }

  if (model.referenceLine && Number.isFinite(model.referenceLine.value)) {
    const refValue = model.referenceLine.value;
    const canRenderOnY1 = y1ScaleMode !== "log" || refValue > 0;
    if (canRenderOnY1) {
      const refLabel = model.referenceLine.label
        ? sanitizeLabelText(model.referenceLine.label)
        : "";
      markLineData.push({
        yAxis: refValue,
        silent: true,
        lineStyle: { color: warningHue, width: 1.4, type: [6, 4] },
        label: {
          show: Boolean(refLabel),
          formatter: refLabel,
          position: "insideEndTop",
          color: warningHue,
          fontFamily,
          fontSize: 10,
          fontWeight: 600,
          distance: [4, 2],
        },
      });
    }
  }

  let deltaMarkArea: Record<string, unknown> | undefined;
  if (
    model.deltaCursors?.enabled &&
    Number.isFinite(model.deltaCursors.a) &&
    Number.isFinite(model.deltaCursors.b)
  ) {
    const cursorA = model.deltaCursors.a;
    const cursorB = model.deltaCursors.b;
    markLineData.push(
      {
        xAxis: cursorA,
        silent: true,
        lineStyle: { color: accentColor, width: 1.5, type: [5, 3] },
        label: {
          show: true,
          formatter: "A",
          position: "insideEndTop",
          backgroundColor: accentColor,
          color: textInverse,
          borderRadius: 4,
          padding: [2, 5],
          fontFamily,
          fontSize: 9.5,
          fontWeight: 700,
        },
      },
      {
        xAxis: cursorB,
        silent: true,
        lineStyle: { color: warningHue, width: 1.5, type: [5, 3] },
        label: {
          show: true,
          formatter: "B",
          position: "insideEndTop",
          backgroundColor: warningHue,
          color: textInverse,
          borderRadius: 4,
          padding: [2, 5],
          fontFamily,
          fontSize: 9.5,
          fontWeight: 700,
        },
      },
    );
    deltaMarkArea = {
      silent: true,
      animation: false,
      itemStyle: {
        color: rgbaWithAlpha(accentColor, 0.08),
      },
      data: [
        [
          { xAxis: Math.min(cursorA, cursorB) },
          { xAxis: Math.max(cursorA, cursorB) },
        ],
      ],
    };
  }

  const highlightedId = model.highlightedSeriesId ?? null;
  const chartHasHighlight =
    highlightedId !== null && model.series.some((entry) => entry.id === highlightedId);
  const isSingleLineChart =
    model.series.length === 1 &&
    model.series[0]?.kind === "line" &&
    model.singleSeriesAreaFill !== false;

  const xDomain = model.xDomain ?? model.xAxis.domain;
  const xMinBound = resolveDomainBound(xDomain?.min, false) ?? (model.twinXAxis ? ranges.xMin ?? undefined : undefined);
  const xMaxBound = resolveDomainBound(xDomain?.max, false) ?? (model.twinXAxis ? ranges.xMax ?? undefined : undefined);
  const hasTwinX = Boolean(model.twinXAxis);
  const gridStyle: ChartGridStyle = model.gridStyle ?? "subtle";

  const primaryXAxis = {
    axisLabel: {
      show: !model.hideXLabels,
      color: textMuted,
      fontFamily,
      fontSize: 10,
      formatter: scaledAxisLabelFormatter(axisScale(xScale), 4),
      hideOverlap: true,
      margin: 8,
    },
    axisLine: { show: false },
    axisTick: { show: false },
    ...(xMinBound !== undefined ? { min: xMinBound } : {}),
    ...(xMaxBound !== undefined ? { max: xMaxBound } : {}),
    name: model.hideXLabels
      ? ""
      : chartAxisName(
          parseLabelAndUnit(model.xAxis.label, model.xAxis.unit).baseLabel,
          xScale,
        ),
    nameGap: 24,
    nameLocation: "middle" as const,
    nameTextStyle: {
      color: textMuted,
      fontFamily,
      fontSize: 10.5,
      fontWeight: 500,
    },
    splitLine:
      gridStyle === "full"
        ? {
            show: true,
            lineStyle: {
              color: borderSubtle,
              type: [3, 3] as [number, number],
              width: 1,
            },
          }
        : { show: false },
    type: "value" as const,
  };

  let xAxisOption: EChartsOption["xAxis"] = primaryXAxis;
  if (model.twinXAxis) {
    const x2 = model.twinXAxis;
    const ticks = x2.samples.filter(({ x }) =>
      (xMinBound === undefined || x >= xMinBound) && (xMaxBound === undefined || x <= xMaxBound));
    // Keep the label budget bounded and draw each label at an observed primary coordinate.
    const maxTicks = 12;
    const sampledTicks = ticks.length <= maxTicks ? ticks : Array.from({ length: maxTicks },
      (_, i) => ticks[Math.round(i * (ticks.length - 1) / (maxTicks - 1))]!);
    const tickValues = new Map(sampledTicks.map(({ x, value }) => [x, value]));
    const x2Scale = createChartDisplayTransform(x2.unit, chartValueExtrema(ticks.map(({ value }) => value)));
    const formatTick = scaledAxisLabelFormatter(axisScale(x2Scale), 4);
    const secondaryTopXAxis = {
      axisLabel: {
        show: true,
        color: resolvedTokens.accent,
        fontFamily,
        fontSize: 10,
        customValues: [...tickValues.keys()],
        formatter: (x: number) => {
          const value = tickValues.get(x);
          return value === undefined ? "" : formatTick(value);
        },
        hideOverlap: true,
        margin: 6,
      },
      axisLine: { show: false },
      axisTick: { show: false },
      ...(xMinBound !== undefined ? { min: xMinBound } : {}),
      ...(xMaxBound !== undefined ? { max: xMaxBound } : {}),
      name: chartAxisName(
        parseLabelAndUnit(x2.label, x2.unit).baseLabel,
        x2Scale,
      ),
      nameGap: 20,
      nameLocation: "middle" as const,
      nameTextStyle: {
        color: resolvedTokens.accent,
        fontFamily,
        fontSize: 10,
        fontWeight: 500,
      },
      position: "top" as const,
      splitLine: { show: false },
      type: "value" as const,
    };
    xAxisOption = [primaryXAxis, secondaryTopXAxis];
  }

  return {
    // Live data: no animation on updates. Series hide/show done by filtering series array externally.
    animation: false,

    color: [...palette],
    aria: { enabled: true, decal: { show: false } },

    dataZoom: [
      {
        id: "fullmag-x-window",
        ...(hasTwinX ? { xAxisIndex: [0, 1] } : {}),
        filterMode: "none",
        type: "inside",
        zoomOnMouseWheel: "ctrl",
      },
    ],

    grid: {
      bottom: model.hideXLabels ? 12 : 42,
      containLabel: true,
      left: 10,
      right: hasTwinY ? (yAxisCount > 2 ? 64 + (yAxisCount - 2) * 58 : 56) : 24,
      top: hasTwinX ? 46 : hasTwinY ? 32 : 28,
    },

    // External ChartLegend component is the single source of truth for series visibility.
    legend: { show: false },

    series: model.series.map((series, visibleIndex) => {
      const hasHybridizationColoring = seriesHybridization[visibleIndex] ?? false;
      const color = seriesColors[visibleIndex];
      const axisScaleMode = resolveAxisScaleMode(model, series.yAxis);
      const isLogSeries = axisScaleMode === "log";
      const isHighlighted = chartHasHighlight && series.id === highlightedId;
      const isDimmed = chartHasHighlight && !isHighlighted;
      const linePointHitTargets =
        series.kind === "line" &&
        series.selectable !== false &&
        linePointTargetsWithinBudget;

      const dataPoints: Array<
        | [number, number | null, number | null]
        | {
            value: [number, number | null, number | null, number];
            itemStyle: { color: string };
          }
      > = [];
      for (const point of series.points) {
        if (series.kind === "line" && point.breakBefore) {
          dataPoints.push([point.x, null, null]);
        }
        const safeY =
          !Number.isFinite(point.y) || (isLogSeries && point.y <= 0)
            ? null
            : point.y;
        const safeRowIndex = safeY === null ? null : point.rowIndex;
        if (
          hasHybridizationColoring &&
          hybridizationStops &&
          point.modeHybridizationIndex != null &&
          Number.isFinite(point.modeHybridizationIndex)
        ) {
          const pointColor = interpolateHybridizationColor(
            point.modeHybridizationIndex,
            hybridizationStops,
          );
          dataPoints.push({
            value: [point.x, safeY, safeRowIndex, point.modeHybridizationIndex],
            itemStyle: { color: pointColor },
          });
        } else {
          dataPoints.push([point.x, safeY, safeRowIndex]);
        }
      }

      const baseLineWidth =
        typeof series.lineWidth === "number" &&
        Number.isFinite(series.lineWidth) &&
        series.lineWidth > 0
          ? series.lineWidth
          : series.emphasized
            ? 2.0
            : 1.8;
      const lineWidth = isHighlighted ? Math.max(2.25, baseLineWidth + 0.45) : baseLineWidth;
      const lineStyle = {
        color,
        width: lineWidth,
        ...(series.lineStyleType && series.lineStyleType !== "solid"
          ? { type: series.lineStyleType }
          : {}),
        ...(isDimmed ? { opacity: 0.2 } : {}),
      };

      const wantAreaFill =
        series.areaFill !== undefined ? series.areaFill : isSingleLineChart;
      const areaStyle =
        wantAreaFill && !isDimmed && color
          ? {
              color: {
                type: "linear" as const,
                x: 0,
                y: 0,
                x2: 0,
                y2: 1,
                colorStops: [
                  { offset: 0, color: rgbaWithAlpha(color, isLightTheme ? 0.14 : 0.16) },
                  { offset: 1, color: rgbaWithAlpha(color, 0) },
                ],
              },
            }
          : undefined;

      const explicitMarkers = series.showMarkers === true;
      const attachDecorations = visibleIndex === 0;

      return {
        // NOTE: No `sampling` property — data is already server-decimated.
        connectNulls: false,
        data: dataPoints,
        emphasis: {
          itemStyle: (linePointHitTargets || explicitMarkers) && color ? { color } : undefined,
          lineStyle: { color, width: Math.max(2.4, lineWidth + 0.4) },
          scale: false,
        },
        // `showSymbol: false` removes LineView's per-datum event targets. Keep
        // bounded lines point-selectable with transparent (but hit-testable)
        // fills; opacity zero is culled by ZRender and cannot receive clicks.
        itemStyle:
          hasHybridizationColoring || explicitMarkers
            ? color
              ? { color, ...(isDimmed ? { opacity: 0.2 } : {}) }
              : undefined
            : linePointHitTargets
              ? { color: "transparent" }
              : color
                ? { color, ...(isDimmed ? { opacity: 0.2 } : {}) }
                : undefined,
        lineStyle,
        ...(areaStyle ? { areaStyle } : {}),
        ...(attachDecorations && markLineData.length > 0
          ? {
              markLine: {
                silent: true,
                animation: false,
                symbol: ["none", "none"],
                data: markLineData,
              },
            }
          : {}),
        ...(attachDecorations && deltaMarkArea ? { markArea: deltaMarkArea } : {}),
        id: series.id,
        name: seriesDisplayName(series, yScales),
        progressive: 0,
        silent: series.selectable === false,
        showSymbol:
          explicitMarkers ||
          series.kind === "scatter" ||
          hasHybridizationColoring ||
          linePointHitTargets,
        symbol: "circle",
        symbolSize:
          explicitMarkers || hasHybridizationColoring
            ? 5
            : series.kind === "line"
              ? 2
              : 4,
        type: series.kind,
        yAxisIndex: series.yAxis,
      };
    }) as EChartsOption["series"],

    tooltip: {
      className: "fm-chart-tooltip",
      backgroundColor: bgPopover,
      borderColor: borderSubtle,
      borderWidth: 1,
      extraCssText:
        "border-radius: 10px; box-shadow: 0 4px 14px -2px rgba(0, 0, 0, 0.22); backdrop-filter: blur(16px); min-width: 184px; font-variant-numeric: tabular-nums;",
      axisPointer: {
        type: "line",
        lineStyle: {
          color: rgbaWithAlpha(textPrimary, 0.42),
          width: 1,
          type: "solid",
        },
      },
      // Rich HTML-escaped shadcn <ChartTooltipContent> formatter
      formatter: (params: unknown) => {
        if (!Array.isArray(params) || params.length === 0) return "";
        const first = params[0] as { axisValue?: unknown; data?: unknown[] };
        const rawXVal = typeof first.axisValue === "number" ? first.axisValue : null;
        const xVal = rawXVal !== null
          ? xScale.formatValue(rawXVal)
          : sanitizeLabelText(String(first.axisValue ?? ""));
        const xBaseLabel = parseLabelAndUnit(model.xAxis.label || "x", model.xAxis.unit).baseLabel || "x";
        const activeStage = rawXVal !== null
          ? resolveStageLabelForX(rawXVal, model.stageMarkers)
          : null;

        const headerHtml =
          `<div style="display:flex;justify-content:space-between;align-items:baseline;gap:12px;padding-bottom:5px;margin-bottom:5px;border-bottom:1px solid ${escapeHtml(borderSubtle)};font-weight:600;color:${escapeHtml(textPrimary)};">` +
          `<span>${escapeHtml(sanitizeLabelText(xBaseLabel))}: ${escapeHtml(xVal)}</span>` +
          (activeStage
            ? `<span style="color:${escapeHtml(textMuted)};font-weight:500;font-size:10.5px;">${escapeHtml(sanitizeLabelText(activeStage))}</span>`
            : "") +
          `</div>`;

        const rowsHtml: string[] = [];
        for (const p of params as Array<{
          color?: unknown;
          seriesName?: string;
          value?: unknown[];
        }>) {
          const rawYVal =
            Array.isArray(p.value) && typeof p.value[1] === "number"
              ? p.value[1]
              : null;
          const match = seriesByDisplayName.get(p.seriesName ?? "");
          const axisIndex = match?.series.yAxis ?? 0;
          const yScale = yScales[axisIndex] ?? createChartDisplayTransform("", null);
          const yVal = rawYVal !== null
            ? yScale.formatValue(rawYVal)
            : Array.isArray(p.value)
              ? sanitizeLabelText(String(p.value[1] ?? "—"))
              : "—";
          const rawChiPh =
            Array.isArray(p.value) &&
            typeof p.value[3] === "number" &&
            Number.isFinite(p.value[3])
              ? p.value[3]
              : null;
          const chiSuffix = rawChiPh !== null ? ` (χ_ph = ${rawChiPh.toFixed(3)})` : "";
          const swatchColor =
            rawChiPh !== null && typeof p.color === "string" && p.color !== "transparent"
              ? p.color
              : (match?.color ??
                (typeof p.color === "string" && p.color !== "transparent" ? p.color : resolvedTokens.accent));
          const rawLabel = match?.series.symbolLabel ?? match?.series.label ?? p.seriesName ?? "";
          const formattedLabelHtml = formatPhysicsSymbolHtml(rawLabel);
          const axisTagHtml = hasTwinY
            ? `<span style="font-family:${escapeHtml(fontMono)};font-size:9px;font-weight:600;padding:0 4px;border-radius:4px;line-height:14px;background:${escapeHtml(axisIndex === 1 ? rgbaWithAlpha(y2AccentColor, 0.14) : bgField)};color:${escapeHtml(axisIndex === 1 ? y2AccentColor : textMuted)};border:1px solid ${escapeHtml(axisIndex === 1 ? rgbaWithAlpha(y2AccentColor, 0.32) : borderSubtle)};">Y${axisIndex + 1}</span>`
            : "";

          rowsHtml.push(
            `<div style="display:flex;align-items:center;justify-content:space-between;gap:12px;padding:1.5px 0;">` +
              `<span style="display:inline-flex;align-items:center;gap:6px;color:${escapeHtml(textSecondary)};">` +
                `<span style="display:inline-block;width:8px;height:8px;border-radius:2px;background:${escapeHtml(swatchColor)};flex:none;"></span>` +
                `<span style="font-family:${escapeHtml(fontSymbol)};font-style:italic;font-size:12px;">${formattedLabelHtml}</span>` +
                axisTagHtml +
              `</span>` +
              `<strong style="font-weight:600;color:${escapeHtml(textPrimary)};font-family:${escapeHtml(fontMono)};font-size:11px;font-variant-numeric:tabular-nums;">${escapeHtml(`${yVal}${chiSuffix}`)}</strong>` +
            `</div>`,
          );
        }

        return `${headerHtml}${rowsHtml.join("")}`;
      },
      padding: [8, 10],
      textStyle: {
        color: textPrimary,
        fontFamily,
        fontSize: 11.5,
      },
      trigger: "axis",
    },

    // ── X Axis (single primary X1, or [X1 bottom, X2 top] when Twin X is enabled) ─
    xAxis: xAxisOption,

    // ── Y Axes — Linear or Log, Twin Y1 | Y2, horizontal dashed gridlines ────
    yAxis: normalizedYAxes.map((axis, index) => {
      const yScale = yScales[index] ?? createChartDisplayTransform(axis.unit, null);
      const scaleMode = resolveAxisScaleMode(model, index);
      const isLog = scaleMode === "log";
      const domain =
        index === 0
          ? (model.y1Domain ?? axis.domain)
          : index === 1
            ? (model.y2Domain ?? axis.domain)
            : axis.domain;
      const minBound = resolveDomainBound(domain?.min, isLog);
      const maxBound = resolveDomainBound(domain?.max, isLog);
      const baseAxisName = chartAxisName(
        parseLabelAndUnit(axis.label, axis.unit).baseLabel,
        yScale,
      );
      const explicitTag = axis.tag ?? (model.twinY ? `Y${index + 1}` : undefined);
      const formattedAxisName = explicitTag
        ? baseAxisName
          ? index === 0
            ? `{tag|${explicitTag}} ${baseAxisName}`
            : `${baseAxisName} {tag|${explicitTag}}`
          : `{tag|${explicitTag}}`
        : baseAxisName;

      const isExtraRightAxis = index >= 2;
      const commonYAxis = {
        axisLabel: {
          color: textMuted,
          fontFamily,
          fontSize: 10,
          formatter: isLog
            ? logAxisLabelFormatter(axisScale(yScale))
            : scaledAxisLabelFormatter(axisScale(yScale), 4),
          hideOverlap: true,
          margin: 6,
        },
        axisLine: { show: false },
        axisTick: { show: false },
        ...(minBound !== undefined ? { min: minBound } : {}),
        ...(maxBound !== undefined ? { max: maxBound } : {}),
        name: formattedAxisName,
        nameGap: isExtraRightAxis ? 42 : 10,
        nameLocation: isExtraRightAxis ? ("middle" as const) : ("end" as const),
        ...(isExtraRightAxis ? { nameRotate: 90 } : {}),
        nameTextStyle: {
          align: isExtraRightAxis
            ? ("center" as const)
            : index === 0
              ? ("left" as const)
              : ("right" as const),
          color: textMuted,
          fontFamily,
          fontSize: 10,
          fontWeight: 500,
          ...(explicitTag
            ? {
                rich: {
                  tag: {
                    color: index === 1 ? y2AccentColor : textMuted,
                    fontFamily: fontMono,
                    fontSize: 9,
                    fontWeight: 600,
                  },
                },
              }
            : {}),
        },
        position: index === 0 ? ("left" as const) : ("right" as const),
        ...(isExtraRightAxis ? { offset: (index - 1) * 58 } : {}),
        splitLine: {
          lineStyle: {
            color: borderSubtle,
            type: [3, 3] as [number, number],
            width: 1,
          },
          show: index === 0 && gridStyle !== "none",
        },
      };

      return isLog
        ? { ...commonYAxis, logBase: 10, type: "log" as const }
        : { ...commonYAxis, type: "value" as const };
    }),
  };
}

import type { ChartDataPresentationState } from "./chartPresentationState";
import type {
  ChartAxisDomain,
  ChartAxisSlot,
  ChartDeltaCursors,
  ChartGridStyle,
  ChartPointSelectionPayload,
  ChartReferenceLine,
  ChartRenderModel,
  ChartStageMarker,
  ChartTwinXAxis,
  ChartYScaleMode,
} from "./chartRenderer";
import type { ChartColorName } from "./fullmagChartTokens";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import type { ScalarTableChartSeries } from "@/shared/domain/analysis/scalarTableChart";
import { resolveStageLabelForX } from "./chartAxisInteraction";

export interface InteractiveChartSurfaceIdentity {
  ariaLabel: string;
  chartId: string;
  presentationCopy: {
    empty: string;
    error: string;
    hidden?: string;
    loading: string;
  };
  provenance: NonNullable<ChartRenderModel["provenance"]>;
}

export interface ChartSeriesStyleOverride {
  colorName?: ChartColorName;
  mode?: "line" | "area" | "markers";
  dash?: "solid" | "dash" | "dot";
  width?: number;
}

export interface ChartSeriesRenderModelOptions {
  /** Global Y1 scale mode (`"linear" | "log"`). */
  yScale?: ChartYScaleMode;
  /** Optional per-axis Y scale overrides (`[y1Scale, y2Scale]`). */
  yAxisScales?: readonly ChartYScaleMode[];
  /** Enable Twin Y1 | Y2 visual layout & axis tags. */
  twinY?: boolean;
  /** Explicit per-series (keyed by series id or columnId/quantity) Y1 (0) / Y2 (1) axis assignment. */
  seriesAxisMap?: Readonly<Record<string, ChartAxisSlot>>;
  /** Explicit per-series color assignment (Catppuccin token name or palette index). */
  seriesColorMap?: Readonly<Record<string, ChartColorName | number>>;
  /** Optional physics symbol labels per series (e.g. `{ mz: "⟨m_z⟩" }`). */
  seriesSymbolLabels?: Readonly<Record<string, string>>;
  /** Optional emphasized series IDs/columnIds (2.0px stroke). */
  emphasizedSeriesIds?: ReadonlySet<string> | readonly string[];
  /** Custom Y1 / Y2 axis labels when Twin Y is enabled. */
  y1Label?: string;
  y2Label?: string;
  /** Explicit X / Y1 / Y2 domain bounds in canonical SI units. */
  xDomain?: ChartAxisDomain | null;
  y1Domain?: ChartAxisDomain | null;
  y2Domain?: ChartAxisDomain | null;
  /** Stage boundary hairlines. */
  stageMarkers?: readonly ChartStageMarker[];
  /** Synchronized A/B delta measurement cursors. */
  deltaCursors?: ChartDeltaCursors | null;
  /** Hovered series ID to highlight/isolate cleanly without glow. */
  highlightedSeriesId?: string | null;
  /** Enable subtle area fill for single-series line charts (default: true). */
  singleSeriesAreaFill?: boolean;
  /** Hide X-axis tick labels (stacked multi-pane layouts). */
  hideXLabels?: boolean;
  /** Optional secondary top X2 axis (Twin X). */
  twinXAxis?: ChartTwinXAxis | null;
  /** Optional horizontal dashed reference/threshold line on Y1. */
  referenceLine?: ChartReferenceLine | null;
  /** Background split-line grid style (`"subtle" | "full" | "none"`). */
  gridStyle?: ChartGridStyle;
  /** Optional per-series visual overrides (color, line/area/markers mode, dash, stroke width). */
  seriesStyles?: Readonly<Record<string, ChartSeriesStyleOverride>>;
}

function lookupSeriesOverride<T>(
  map: Readonly<Record<string, T>> | undefined,
  item: ChartSeries,
): T | undefined {
  if (!map) return undefined;
  if (item.id in map) return map[item.id];
  if (item.columnId && item.columnId in map) return map[item.columnId];
  if (item.quantity in map) return map[item.quantity];
  return undefined;
}

function isSeriesEmphasized(
  emphasized: ReadonlySet<string> | readonly string[] | undefined,
  item: ChartSeries,
): boolean {
  if (!emphasized) return false;
  if (Array.isArray(emphasized)) {
    return (
      emphasized.includes(item.id) ||
      (item.columnId ? emphasized.includes(item.columnId) : false) ||
      emphasized.includes(item.quantity)
    );
  }
  const set = emphasized as ReadonlySet<string>;
  return (
    set.has(item.id) ||
    (item.columnId ? set.has(item.columnId) : false) ||
    set.has(item.quantity)
  );
}

export function chartSeriesRenderModel(
  series: readonly ChartSeries[],
  allSeries: readonly ChartSeries[],
  surface: InteractiveChartSurfaceIdentity,
  xAxisLabel?: string,
  dataStatus?: string,
  presentation?: ChartDataPresentationState,
  options?: ChartSeriesRenderModelOptions,
): ChartRenderModel {
  const allSeriesHaveSamples = allSeries.some((item) => item.points.length > 0);
  const xUnit =
    series.find((item) => item.xUnit)?.xUnit ??
    allSeries.find((item) => item.xUnit)?.xUnit ??
    "";
  const colorIndexBySeriesId = new Map<string, number>();
  allSeries.forEach((item, index) => {
    if (!colorIndexBySeriesId.has(item.id)) colorIndexBySeriesId.set(item.id, index);
  });

  // Axis dimensions and their transforms follow the visible data, including derived quantities.
  const axisSeries = series.length ? series : allSeries;
  const hasExplicitAxisAssignment =
    Boolean(options?.seriesAxisMap) ||
    Boolean(options?.twinY) ||
    axisSeries.some(
      (item) => (item as ScalarTableChartSeries).yAxisIndex !== undefined,
    );

  // Preserve ALL distinct unit families when no explicit Twin Y map is given (never silently drop 3rd unit).
  const distinctUnits = [...new Set(axisSeries.map((item) => item.unit))];
  const requestedAxis = (item: ChartSeries): number => {
    const explicit = lookupSeriesOverride(options?.seriesAxisMap, item) ??
      (item as ScalarTableChartSeries).yAxisIndex;
    return explicit === 0 || explicit === 1 ? explicit : Math.min(1, Math.max(0, distinctUnits.indexOf(item.unit)));
  };
  const slotUnits: (string | undefined)[] = [undefined, undefined];
  if (hasExplicitAxisAssignment) {
    for (const item of axisSeries) {
      slotUnits[requestedAxis(item)] ??= item.unit;
    }
  }
  const axisById = new Map<string, number>();
  for (const item of axisSeries) {
    let index = distinctUnits.indexOf(item.unit);
    if (hasExplicitAxisAssignment) {
      const requested = requestedAxis(item);
      index = slotUnits[requested] === item.unit ? requested : slotUnits.indexOf(item.unit);
      if (index < 0) {
        const available = slotUnits.indexOf(undefined);
        index = available >= 0 ? available : slotUnits.length;
        slotUnits[index] = item.unit;
      }
    }
    axisById.set(item.id, index);
  }
  const resolveYAxis = (item: ChartSeries): number => axisById.get(item.id) ?? 0;

  let yAxes: ChartRenderModel["yAxes"];
  if (hasExplicitAxisAssignment) {
    const axis0Series = axisSeries.filter((item) => resolveYAxis(item) === 0);
    const axis1Series = axisSeries.filter((item) => resolveYAxis(item) === 1);
    const hasY2Series = axis1Series.length > 0 || Boolean(options?.twinY);
    const y1Unit = axis0Series[0]?.unit ?? distinctUnits[0] ?? "";
    const y2Unit = axis1Series[0]?.unit ?? axis0Series[0]?.unit ?? distinctUnits[1] ?? "";
    yAxes = [
      {
        label: options?.y1Label ?? quantityLabelForUnit(y1Unit, axis0Series.length > 0 ? axis0Series : axisSeries),
        unit: y1Unit,
        ...(options?.yAxisScales?.[0] ?? options?.yScale ? { scale: options?.yAxisScales?.[0] ?? options?.yScale } : {}),
        ...(options?.y1Domain ? { domain: options.y1Domain } : {}),
      },
      ...(hasY2Series
        ? [{
            label: options?.y2Label ?? quantityLabelForUnit(y2Unit, axis1Series.length > 0 ? axis1Series : axisSeries),
            unit: y2Unit,
            ...(options?.yAxisScales?.[1] ? { scale: options.yAxisScales[1] } : {}),
            ...(options?.y2Domain ? { domain: options.y2Domain } : {}),
          }]
        : []),
      ...slotUnits.slice(2).map((unit) => ({
        unit: unit ?? "", label: quantityLabelForUnit(unit ?? "", axisSeries),
      })),
    ];
  } else {
    yAxes = (distinctUnits.length > 0 ? distinctUnits : [""]).map((unit, idx) => ({
      label:
        idx === 0 && options?.y1Label
          ? options.y1Label
          : idx === 1 && options?.y2Label
            ? options.y2Label
            : quantityLabelForUnit(unit, axisSeries),
      unit,
      ...(options?.yAxisScales?.[idx] ?? (idx === 0 ? options?.yScale : undefined)
        ? { scale: options?.yAxisScales?.[idx] ?? (idx === 0 ? options?.yScale : undefined) }
        : {}),
      ...(idx === 0 && options?.y1Domain
        ? { domain: options.y1Domain }
        : idx === 1 && options?.y2Domain
          ? { domain: options.y2Domain }
          : {}),
    }));
  }

  const status = renderStatusForPresentation(
    presentation,
    dataStatus,
    series.some((item) => item.points.length > 0),
  );
  return {
    ariaLabel: surface.ariaLabel,
    key: surface.chartId,
    provenance: surface.provenance,
    series: series.map((item, visibleIndex) => {
      const colorOverride = lookupSeriesOverride(options?.seriesColorMap, item);
      const styleOverride = lookupSeriesOverride(options?.seriesStyles, item);
      const symbolLabel = lookupSeriesOverride(options?.seriesSymbolLabels, item);
      const emphasized = isSeriesEmphasized(options?.emphasizedSeriesIds, item);
      const effectiveColorToken =
        styleOverride?.colorName ??
        (typeof colorOverride === "string" ? colorOverride : undefined);
      const lineStyleType =
        styleOverride?.dash === "dash"
          ? "dashed"
          : styleOverride?.dash === "dot"
            ? "dotted"
            : styleOverride?.dash === "solid"
              ? "solid"
              : undefined;
      const areaFill =
        styleOverride?.mode === "area"
          ? true
          : styleOverride?.mode === "line" || styleOverride?.mode === "markers"
            ? false
            : undefined;
      const showMarkers =
        styleOverride?.mode === "markers"
          ? true
          : styleOverride?.mode === "line" || styleOverride?.mode === "area"
            ? false
            : undefined;
      return {
        colorIndex:
          typeof colorOverride === "number"
            ? colorOverride
            : (colorIndexBySeriesId.get(item.id) ?? visibleIndex),
        ...(effectiveColorToken ? { colorToken: effectiveColorToken } : {}),
        ...(symbolLabel ? { symbolLabel } : {}),
        ...(emphasized ? { emphasized: true } : {}),
        ...(lineStyleType ? { lineStyleType } : {}),
        ...(typeof styleOverride?.width === "number" ? { lineWidth: styleOverride.width } : {}),
        ...(areaFill !== undefined ? { areaFill } : {}),
        ...(showMarkers !== undefined ? { showMarkers } : {}),
        id: item.id,
        kind: item.kind ?? "line",
        label: item.label || item.quantity,
        points: item.points,
        selectable: item.selectable,
        unit: item.unit,
        yAxis: resolveYAxis(item),
      };
    }),
    status,
    statusMessage: presentationMessage(
      presentation,
      status,
      allSeriesHaveSamples,
      dataStatus,
      surface.presentationCopy,
    ),
    xAxis: {
      label: xAxisLabel ?? "x",
      unit: xUnit,
      ...(options?.xDomain ? { domain: options.xDomain } : {}),
    },
    yAxes,
    ...(options?.yScale ? { yScale: options.yScale } : {}),
    ...(options?.twinY !== undefined ? { twinY: options.twinY } : {}),
    ...(options?.xDomain ? { xDomain: options.xDomain } : {}),
    ...(options?.y1Domain ? { y1Domain: options.y1Domain } : {}),
    ...(options?.y2Domain ? { y2Domain: options.y2Domain } : {}),
    ...(options?.stageMarkers ? { stageMarkers: options.stageMarkers } : {}),
    ...(options?.deltaCursors ? { deltaCursors: options.deltaCursors } : {}),
    ...(options?.highlightedSeriesId !== undefined
      ? { highlightedSeriesId: options.highlightedSeriesId }
      : {}),
    ...(options?.singleSeriesAreaFill !== undefined
      ? { singleSeriesAreaFill: options.singleSeriesAreaFill }
      : {}),
    ...(options?.hideXLabels !== undefined ? { hideXLabels: options.hideXLabels } : {}),
    ...(options?.twinXAxis !== undefined ? { twinXAxis: options.twinXAxis } : {}),
    ...(options?.referenceLine !== undefined ? { referenceLine: options.referenceLine } : {}),
    ...(options?.gridStyle !== undefined ? { gridStyle: options.gridStyle } : {}),
  };
}

export function chartPointSelectionFromEChartsClick(
  event: unknown,
  chartSeries: readonly ChartSeries[],
  stageMarkers?: readonly ChartStageMarker[],
): ChartPointSelectionPayload | null {
  const hit = chartPointFromEChartsClick(event, chartSeries);
  if (!hit) return null;
  const series = chartSeries.find((candidate) => candidate.id === hit.seriesId);
  const point = series?.points[hit.pointIndex];
  if (!series || !point || !Number.isFinite(point.x) || !Number.isFinite(point.y)) {
    return null;
  }
  return {
    xSI: point.x,
    ySI: point.y,
    unit: series.unit,
    xUnit: series.xUnit,
    seriesId: series.id,
    seriesLabel: series.label || series.quantity,
    pointIndex: hit.pointIndex,
    rowIndex: point.rowIndex,
    stageLabel: resolveStageLabelForX(point.x, stageMarkers),
  };
}

export function chartPointFromEChartsClick(
  event: unknown,
  chartSeries: readonly ChartSeries[],
): { pointIndex: number; seriesId: string } | null {
  const record =
    event && typeof event === "object"
      ? (event as Record<string, unknown>)
      : null;
  if (!record) return null;

  let series: ChartSeries | undefined;
  if ("seriesId" in record) {
    const seriesId = record.seriesId;
    if (typeof seriesId !== "string" || seriesId.trim().length === 0) {
      return null;
    }
    series = chartSeries.find((candidate) => candidate.id === seriesId);
  } else {
    const seriesIndex = Number(record.seriesIndex);
    if (!Number.isInteger(seriesIndex) || seriesIndex < 0) return null;
    series = chartSeries[seriesIndex];
  }
  if (!series) return null;

  if ("data" in record) {
    if (!Array.isArray(record.data)) return null;
    const sourceRowIndex = record.data[2];
    if (
      typeof sourceRowIndex !== "number" ||
      !Number.isInteger(sourceRowIndex)
    ) {
      return null;
    }
    const pointIndex = series.points.findIndex(
      (point) => point.rowIndex === sourceRowIndex,
    );
    return pointIndex >= 0 ? { pointIndex, seriesId: series.id } : null;
  }

  const pointIndex = "dataIndex" in record ? Number(record.dataIndex) : NaN;
  return Number.isInteger(pointIndex) && pointIndex >= 0 && series.points[pointIndex]
    ? { pointIndex, seriesId: series.id }
    : null;
}

function renderStatusForPresentation(
  presentation: ChartDataPresentationState | undefined,
  dataStatus: string | undefined,
  hasPoints: boolean,
): ChartRenderModel["status"] {
  switch (presentation?.kind) {
    case "initial-loading":
      return "loading";
    case "empty":
      return "empty";
    case "unsupported":
      return "unsupported";
    case "error":
      return "error";
    default:
      return dataStatus === "error"
        ? "error"
        : dataStatus === "loading"
          ? "loading"
          : dataStatus === "stale"
            ? "stale"
            : hasPoints
              ? "ready"
              : "empty";
  }
}

function presentationMessage(
  presentation: ChartDataPresentationState | undefined,
  status: ChartRenderModel["status"],
  allSeriesHaveSamples: boolean,
  dataStatus: string | undefined,
  copy: InteractiveChartSurfaceIdentity["presentationCopy"],
): string | undefined {
  switch (presentation?.kind) {
    case "initial-loading":
      return copy.loading;
    case "refreshing":
      return "Updating";
    case "stale":
      return `Refresh failed: ${presentation.error.message}`;
    case "paused":
      return "Paused";
    case "unsupported":
      return presentation.reason;
    case "error":
      return presentation.error.message;
    default:
      return status === "empty"
        ? allSeriesHaveSamples
          ? copy.hidden ?? copy.empty
          : copy.empty
        : status === "error"
          ? copy.error
          : dataStatus === "loading" || dataStatus === "stale"
            ? copy.loading
            : undefined;
  }
}

function quantityLabelForUnit(
  unit: string,
  series: readonly ChartSeries[],
): string {
  const match = series.find((entry) => entry.unit === unit);
  if (!match) return "Value";
  const sameUnit = series.filter((entry) => entry.unit === unit);
  const labels = sameUnit.map((entry) => entry.quantity.toLowerCase());
  if (
    unit === "1" &&
    labels.every((label) => ["mx", "my", "mz", "m"].includes(label))
  ) {
    return "Normalized magnetization m";
  }
  if (labels.every((label) => label === "absorbed_power")) return "Absorbed power";
  if (sameUnit.length === 1) return match.label || match.quantity;
  if (labels.every((label) => label.includes("torque"))) return "Torque";
  if (labels.every((label) => label.includes("residual"))) return "Residual";
  return "Value";
}

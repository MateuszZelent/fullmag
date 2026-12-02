import type {
  ChartAxisDomain,
  ChartPointSelectionPayload,
  ChartRenderModel,
  ChartStageMarker,
} from "./chartRenderer";

export type ChartInteractionZone = "y1" | "y2" | "x" | "plot";

export interface ChartPlotGeometry {
  padL: number;
  padR: number;
  padT: number;
  padB: number;
  width: number;
  height: number;
  hasY2: boolean;
}

export function estimateChartPlotGeometry(
  width: number,
  height: number,
  model: ChartRenderModel,
): ChartPlotGeometry {
  const hasY2 =
    Boolean(model.twinY) ||
    model.yAxes.length > 1 ||
    model.series.some((entry) => entry.yAxis === 1);
  return {
    padL: 52,
    padR: hasY2 ? 56 : 18,
    padT: hasY2 ? 26 : 20,
    padB: model.hideXLabels ? 12 : 38,
    width: Math.max(1, width),
    height: Math.max(1, height),
    hasY2,
  };
}

export function hitChartInteractionZone(
  localX: number,
  localY: number,
  geom: ChartPlotGeometry,
): ChartInteractionZone {
  const plotRight = geom.width - geom.padR;
  const plotBottom = geom.height - geom.padB;
  if (localX < geom.padL && localY >= geom.padT && localY <= plotBottom) {
    return "y1";
  }
  if (geom.hasY2 && localX > plotRight && localY >= geom.padT && localY <= plotBottom) {
    return "y2";
  }
  if (localY > plotBottom && localX >= geom.padL && localX <= plotRight) {
    return "x";
  }
  return "plot";
}

export function computeSeriesDataBounds(model: ChartRenderModel): {
  x: [number, number] | null;
  y1: [number, number] | null;
  y2: [number, number] | null;
} {
  let xMin = Number.POSITIVE_INFINITY;
  let xMax = Number.NEGATIVE_INFINITY;
  let y1Min = Number.POSITIVE_INFINITY;
  let y1Max = Number.NEGATIVE_INFINITY;
  let y2Min = Number.POSITIVE_INFINITY;
  let y2Max = Number.NEGATIVE_INFINITY;
  const y1Log = (model.yAxes[0]?.scale ?? model.yScale) === "log";
  const y2Log = model.yAxes[1]?.scale === "log";

  for (const series of model.series) {
    for (const point of series.points) {
      if (Number.isFinite(point.x)) {
        if (point.x < xMin) xMin = point.x;
        if (point.x > xMax) xMax = point.x;
      }
      if (!Number.isFinite(point.y)) continue;
      if (series.yAxis === 1) {
        if (y2Log && point.y <= 0) continue;
        if (point.y < y2Min) y2Min = point.y;
        if (point.y > y2Max) y2Max = point.y;
      } else {
        if (y1Log && point.y <= 0) continue;
        if (point.y < y1Min) y1Min = point.y;
        if (point.y > y1Max) y1Max = point.y;
      }
    }
  }

  return {
    x: Number.isFinite(xMin) && Number.isFinite(xMax) ? [xMin, xMax] : null,
    y1: Number.isFinite(y1Min) && Number.isFinite(y1Max) ? [y1Min, y1Max] : null,
    y2: Number.isFinite(y2Min) && Number.isFinite(y2Max) ? [y2Min, y2Max] : null,
  };
}

export function resolveEffectiveDomain(
  explicit: ChartAxisDomain | null | undefined,
  dataBounds: [number, number] | null,
  isLog = false,
): [number, number] | null {
  const minCandidate = explicit?.min ?? dataBounds?.[0] ?? null;
  const maxCandidate = explicit?.max ?? dataBounds?.[1] ?? null;
  if (minCandidate == null || maxCandidate == null) return null;
  if (!Number.isFinite(minCandidate) || !Number.isFinite(maxCandidate)) return null;
  if (isLog) {
    const safeMin = Math.max(1e-30, minCandidate);
    const safeMax = Math.max(safeMin * 10, maxCandidate);
    return [safeMin, safeMax];
  }
  if (maxCandidate <= minCandidate) {
    const pad = Math.max(1e-12, Math.abs(minCandidate) * 0.1 || 1);
    return [minCandidate - pad, maxCandidate + pad];
  }
  return [minCandidate, maxCandidate];
}

export function computeAxisPan(
  min: number,
  max: number,
  deltaPx: number,
  spanPx: number,
  options: { invert?: boolean; isLog?: boolean } = {},
): { min: number; max: number } {
  const safeSpanPx = Math.max(24, spanPx);
  const direction = options.invert ? -1 : 1;
  if (options.isLog) {
    const logMin = Math.log10(Math.max(1e-30, min));
    const logMax = Math.log10(Math.max(1e-29, max));
    const shift = direction * (deltaPx / safeSpanPx) * (logMax - logMin);
    return {
      min: Math.pow(10, logMin + shift),
      max: Math.pow(10, logMax + shift),
    };
  }
  const shift = direction * (deltaPx / safeSpanPx) * (max - min);
  return { min: min + shift, max: max + shift };
}

export function computeAxisZoom(
  min: number,
  max: number,
  anchorFrac: number,
  zoomFactor: number,
  options: { isLog?: boolean } = {},
): { min: number; max: number } {
  const clampedFrac = Math.max(0, Math.min(1, anchorFrac));
  if (options.isLog) {
    const logMin = Math.log10(Math.max(1e-30, min));
    const logMax = Math.log10(Math.max(1e-29, max));
    const span = Math.max(0.2, logMax - logMin);
    const anchor = logMin + clampedFrac * span;
    const nextSpan = Math.max(0.2, Math.min(24, span * zoomFactor));
    return {
      min: Math.pow(10, anchor - clampedFrac * nextSpan),
      max: Math.pow(10, anchor + (1 - clampedFrac) * nextSpan),
    };
  }
  const span = Math.max(1e-18, max - min);
  const anchor = min + clampedFrac * span;
  const nextSpan = Math.max(1e-18, span * zoomFactor);
  return {
    min: anchor - clampedFrac * nextSpan,
    max: anchor + (1 - clampedFrac) * nextSpan,
  };
}

export function resolveStageLabelForX(
  x: number,
  stageMarkers?: readonly ChartStageMarker[],
): string | null {
  if (!stageMarkers || stageMarkers.length === 0 || !Number.isFinite(x)) {
    return null;
  }
  for (const marker of stageMarkers) {
    if (marker.xEnd !== undefined && Number.isFinite(marker.xEnd)) {
      if (x >= marker.x && x <= marker.xEnd) {
        return marker.stageName ?? marker.label;
      }
    }
  }
  // Fallback: latest stage boundary whose start x <= current x
  let active: ChartStageMarker | null = null;
  for (const marker of stageMarkers) {
    if (Number.isFinite(marker.x) && marker.x <= x) {
      if (!active || marker.x >= active.x) active = marker;
    }
  }
  return active ? (active.stageName ?? active.label) : null;
}

export function resolvePointSelectionFromEvent(
  event: unknown,
  model: ChartRenderModel,
): ChartPointSelectionPayload | null {
  const record =
    event && typeof event === "object"
      ? (event as Record<string, unknown>)
      : null;
  if (!record) return null;

  let series = undefined as ChartRenderModel["series"][number] | undefined;
  if (typeof record.seriesId === "string" && record.seriesId.trim().length > 0) {
    series = model.series.find((candidate) => candidate.id === record.seriesId);
  } else {
    const seriesIndex = Number(record.seriesIndex);
    if (Number.isInteger(seriesIndex) && seriesIndex >= 0) {
      series = model.series[seriesIndex];
    }
  }
  if (!series || series.selectable === false) return null;

  let pointIndex = -1;
  if (Array.isArray(record.data)) {
    const sourceRowIndex = record.data[2];
    if (typeof sourceRowIndex === "number" && Number.isInteger(sourceRowIndex)) {
      pointIndex = series.points.findIndex((pt) => pt.rowIndex === sourceRowIndex);
    }
  }
  if (pointIndex < 0 && "dataIndex" in record) {
    const idx = Number(record.dataIndex);
    if (Number.isInteger(idx) && idx >= 0 && idx < series.points.length) {
      pointIndex = idx;
    }
  }
  if (pointIndex < 0) return null;
  const point = series.points[pointIndex];
  if (!point || !Number.isFinite(point.x) || !Number.isFinite(point.y)) return null;

  return {
    xSI: point.x,
    ySI: point.y,
    unit: series.unit,
    xUnit: model.xAxis.unit,
    seriesId: series.id,
    seriesLabel: series.label,
    pointIndex,
    rowIndex: point.rowIndex,
    stageLabel: resolveStageLabelForX(point.x, model.stageMarkers),
  };
}

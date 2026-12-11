import type { InteractiveChartSurfaceIdentity } from "@/shared/analysis-charts/interactiveChartModel";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

type ChartSeriesPoint = ChartSeries["points"][number];

import {
  canonicalLiveChartColumnKey,
  classifyLiveChartSeriesPane,
  isRedundantDefaultConvergenceSeries,
  visibleLiveChartPanes,
} from "../liveChartsPresentation";
import {
  isBuiltinLiveChartPaneKey,
  type LiveChartPaneKey,
  type LiveChartPaneMeasurement,
  type LiveChartPaneTransforms,
  type LiveChartPaneUiState,
  type LiveChartWindowId,
  type LiveChartsLayoutMode,
} from "../liveChartsUiStore";
import type { LiveChartsViewProps } from "../liveChartsViewTypes";

const LIVE_CHART_PRESENTATION_COPY: InteractiveChartSurfaceIdentity["presentationCopy"] = {
  empty: "No live samples",
  error: "Live samples unavailable",
  hidden: "All selected series are hidden",
  loading: "Loading live samples",
};

export interface LiveChartPaneModel {
  pane: ReturnType<typeof visibleLiveChartPanes>[number];
  paneKey: LiveChartPaneKey;
  paneSeries: LiveChartsViewProps["series"];
  panelTitle: string;
  surface: InteractiveChartSurfaceIdentity;
  visible: LiveChartsViewProps["series"];
}

export interface OverviewPaneSlice {
  paneKey: LiveChartPaneKey;
  windowId: LiveChartWindowId;
  span: 1 | 2;
  isCustom: boolean;
  title: string;
  hero: boolean;
  allSeries: readonly ChartSeries[];
  visibleSeries: readonly ChartSeries[];
  surface: InteractiveChartSurfaceIdentity;
  allowTwinY: boolean;
  defaultRightKeys: readonly string[];
  allowMagnitudeLock: boolean;
  allowLogToggle: boolean;
  unitCycleOptions?: readonly string[];
  staticUnitTag?: string | null;
}

/**
 * Pure non-invasive signal view transforms:
 * 1. Baseline delta (`y - y0`)
 * 2. Exponential moving average smoothing (`emaWindow`)
 * 3. Central finite-difference derivative (`dy / dx`)
 * 4. Peak absolute normalization (`y / max|y|`)
 */
export function applyLiveChartTransforms(
  series: readonly ChartSeries[],
  transforms?: LiveChartPaneTransforms,
): ChartSeries[] {
  if (
    !transforms ||
    (!transforms.baselineDelta &&
      !transforms.derivative &&
      !transforms.normalize &&
      transforms.emaWindow === 0)
  ) {
    return [...series];
  }

  const { baselineDelta, derivative, normalize, emaWindow } = transforms;

  return series.map((item) => {
    const points = item.points;
    if (points.length === 0) return item;

    const n = points.length;
    let ys = new Array<number>(n);
    for (let i = 0; i < n; i += 1) {
      ys[i] = points[i]!.y;
    }

    if (baselineDelta) {
      let y0: number | null = null;
      for (let i = 0; i < n; i += 1) {
        const val = ys[i]!;
        if (Number.isFinite(val)) {
          y0 = val;
          break;
        }
      }
      if (y0 !== null) {
        const shifted = new Array<number>(n);
        for (let i = 0; i < n; i += 1) {
          const val = ys[i]!;
          shifted[i] = Number.isFinite(val) ? val - y0 : val;
        }
        ys = shifted;
      }
    }

    if (emaWindow > 0 && n > 1) {
      const alpha = 2 / (emaWindow + 1);
      const smoothed = new Array<number>(n);
      let acc: number | null = null;
      for (let i = 0; i < n; i += 1) {
        const val = ys[i]!;
        if (!Number.isFinite(val)) {
          smoothed[i] = val;
          continue;
        }
        acc = acc === null ? val : alpha * val + (1 - alpha) * acc;
        smoothed[i] = acc;
      }
      ys = smoothed;
    }

    if (derivative) {
      const derived = points.map((point, i) => {
        if (!Number.isFinite(point.x) || !Number.isFinite(ys[i])) return Number.NaN;
        const previous = !point.breakBefore ? points[i - 1] : undefined;
        const next = points[i + 1]?.breakBefore ? undefined : points[i + 1];
        const h0 = previous ? point.x - previous.x : 0;
        const h1 = next ? next.x - point.x : 0;
        if ((previous && !(h0 > 0)) || (next && !(h1 > 0))) return Number.NaN;
        const backward = previous ? (ys[i]! - ys[i - 1]!) / h0 : Number.NaN;
        const forward = next ? (ys[i + 1]! - ys[i]!) / h1 : Number.NaN;
        if (!previous) return forward;
        if (!next) return backward;
        // The three-point derivative on an irregular (adaptive) primary grid.
        return (h1 * backward + h0 * forward) / (h0 + h1);
      });
      ys = derived;
    }

    if (normalize) {
      let maxAbs = 0;
      for (let i = 0; i < n; i += 1) {
        const val = ys[i]!;
        if (Number.isFinite(val)) {
          const abs = Math.abs(val);
          if (abs > maxAbs) maxAbs = abs;
        }
      }
      if (maxAbs > 0) {
        const normalized = new Array<number>(n);
        for (let i = 0; i < n; i += 1) {
          const val = ys[i]!;
          normalized[i] = Number.isFinite(val) ? val / maxAbs : val;
        }
        ys = normalized;
      }
    }

    const nextPoints: ChartSeriesPoint[] = new Array<ChartSeriesPoint>(n);
    for (let i = 0; i < n; i += 1) {
      nextPoints[i] = { ...points[i]!, y: ys[i]! };
    }

    let nextUnit = item.unit;
    if (normalize) {
      nextUnit = "1";
    } else if (derivative && item.xUnit && item.xUnit !== "1") {
      nextUnit =
        item.unit && item.unit !== "1" ? `${item.unit}/${item.xUnit}` : `1/${item.xUnit}`;
    }

    return {
      ...item,
      points: nextPoints,
      unit: nextUnit,
    };
  });
}

/** Join recorded samples by source row, or across resources by an unambiguous common coordinate. */
export function buildParametricXYSeries(
  series: readonly ChartSeries[],
  xParamSeries: ChartSeries | undefined,
): ChartSeries[] {
  const xByRow = new Map<number, ChartSeriesPoint>();
  const xByCoordinate = new Map<number, ChartSeriesPoint | null>();
  for (const point of xParamSeries?.points ?? []) {
    if (!Number.isFinite(point.x)) continue;
    xByRow.set(point.rowIndex, point);
    xByCoordinate.set(point.x, xByCoordinate.has(point.x) ? null : point);
  }
  return series.map((item) => {
    const sameTable = xParamSeries?.source.kind === item.source.kind &&
      xParamSeries.source.resourceKey === item.source.resourceKey &&
      xParamSeries.source.tableId === item.source.tableId;
    const validClock = item.xUnit === xParamSeries?.xUnit &&
      (!sameTable || item.dataRevision === xParamSeries?.dataRevision) &&
      item.sourceIdentity?.runId === xParamSeries?.sourceIdentity?.runId &&
      item.sourceIdentity?.stageId === xParamSeries?.sourceIdentity?.stageId;
    const alignedPoints: ChartSeriesPoint[] = [];
    const duplicateTargetCoordinates = new Set<number>();
    if (!sameTable) {
      const seen = new Set<number>();
      for (const point of item.points) {
        if (seen.has(point.x)) duplicateTargetCoordinates.add(point.x);
        seen.add(point.x);
      }
    }
    let gap = false;
    for (const point of item.points) {
      const match = validClock && (sameTable ? xByRow.get(point.rowIndex) : xByCoordinate.get(point.x));
      if (!match || match.x !== point.x || duplicateTargetCoordinates.has(point.x) || !Number.isFinite(match.y)) {
        gap = true;
        continue;
      }
      alignedPoints.push({
        ...point, x: match.y,
        ...(gap && alignedPoints.length ? { breakBefore: true } : {}),
      });
      gap = false;
    }
    return { ...item, points: alignedPoints, xUnit: xParamSeries?.unit ?? "" };
  });
}

/** Resolve each secondary tick only where its value is unique at a recorded primary coordinate. */
export function liveChartTwinXSamples(points: readonly { x: number; y: number }[]): { x: number; value: number }[] {
  const values = new Map<number, number | null>();
  for (const { x, y } of points) {
    if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
    if (!values.has(x)) values.set(x, y);
    else if (values.get(x) !== y) values.set(x, null);
  }
  return [...values].flatMap(([x, value]) => value === null ? [] : [{ x, value }])
    .sort((left, right) => left.x - right.x);
}

/** Sample the rendered points at the same A/B coordinates as the ECharts overlays. */
export function measureLiveChartPane(
  paneId: LiveChartWindowId,
  xAxisId: string,
  series: readonly ChartSeries[],
  a: number,
  b: number,
): LiveChartPaneMeasurement {
  const lower = Math.min(a, b);
  const upper = Math.max(a, b);
  const bySeriesId: Record<string, LiveChartPaneMeasurement["bySeriesId"][string]> = {};
  for (const item of series) {
    let pointA: ChartSeriesPoint | undefined;
    let pointB: ChartSeriesPoint | undefined;
    let min = Infinity;
    let max = -Infinity;
    for (const point of item.points) {
      if (!Number.isFinite(point.x) || !Number.isFinite(point.y)) continue;
      if (!pointA || nearerPoint(point, pointA, a)) pointA = point;
      if (!pointB || nearerPoint(point, pointB, b)) pointB = point;
      if (point.x >= lower && point.x <= upper) {
        min = Math.min(min, point.y);
        max = Math.max(max, point.y);
      }
    }
    bySeriesId[item.id] = {
      unit: item.unit,
      dy: pointA && pointB ? pointB.y - pointA.y : null,
      min: Number.isFinite(min) ? min : null,
      max: Number.isFinite(max) ? max : null,
    };
  }
  return { paneId, xAxisId, xUnit: series[0]?.xUnit ?? "", a, b, bySeriesId };
}

function nearerPoint(point: ChartSeriesPoint, current: ChartSeriesPoint, x: number): boolean {
  const distance = Math.abs(point.x - x);
  const best = Math.abs(current.x - x);
  return distance < best || (distance === best && point.x < current.x);
}

/** Pure per-pane slices and surface identity for unit-separated Live Chart views. */
export function liveChartPaneModels({
  descriptorId,
  selectedSeriesIds,
  series,
  title,
  xAxisLabel,
}: {
  descriptorId?: LiveChartsViewProps["descriptorId"];
  selectedSeriesIds: LiveChartsViewProps["selectedSeriesIds"];
  series: LiveChartsViewProps["series"];
  title: string;
  xAxisLabel?: string;
}): LiveChartPaneModel[] {
  const selected = new Set(selectedSeriesIds);
  const panes = visibleLiveChartPanes(series, selectedSeriesIds);
  return panes.map((pane) => {
    const paneSeries = series.filter((item) => pane.seriesIds.includes(item.id));
    const visible = paneSeries.filter((item) => selected.has(item.id));
    const panelTitle = panes.length > 1 ? `${title} — ${pane.label}` : title;
    const firstClassified = paneSeries[0]
      ? classifyLiveChartSeriesPane(paneSeries[0])
      : "mag";
    const paneKey: LiveChartPaneKey =
      firstClassified === "other" ? "mag" : firstClassified;
    return {
      pane,
      paneKey,
      paneSeries,
      panelTitle,
      surface: {
        ariaLabel: `${panelTitle} live chart`,
        chartId: `live-charts:${descriptorId ?? title}:${pane.unit}:${xAxisLabel ?? "x"}`,
        presentationCopy: LIVE_CHART_PRESENTATION_COPY,
        provenance: {
          dataRevision: paneSeries[0]?.dataRevision ?? null,
          decimation: "minmax_lttb",
          descriptorId: `live:${title.toLowerCase()}`,
          query: title,
          resourceKey: paneSeries[0]?.source.resourceKey ?? "data.table:default",
        },
      },
      visible,
    };
  });
}

interface BuiltinPaneMeta {
  paneKey: LiveChartPaneKey;
  defaultTitle: string;
  defaultHero: boolean;
  allowTwinY: boolean;
  defaultRightKeys: readonly string[];
  allowMagnitudeLock: boolean;
  allowLogToggle: boolean;
  unitCycleOptions?: readonly string[];
  staticUnitTag?: string | null;
}

const BUILTIN_OVERVIEW_META: Readonly<Record<"mag" | "energy" | "conv" | "dt", BuiltinPaneMeta>> = {
  mag: {
    paneKey: "mag",
    defaultTitle: "Magnetization",
    defaultHero: true,
    allowTwinY: true,
    defaultRightKeys: ["mx", "my"],
    allowMagnitudeLock: true,
    allowLogToggle: false,
  },
  energy: {
    paneKey: "energy",
    defaultTitle: "Energies",
    defaultHero: false,
    allowTwinY: true,
    defaultRightKeys: ["e_total", "total"],
    allowMagnitudeLock: false,
    allowLogToggle: false,
    unitCycleOptions: ["aJ", "fJ", "pJ"],
  },
  conv: {
    paneKey: "conv",
    defaultTitle: "Convergence",
    defaultHero: false,
    allowTwinY: true,
    defaultRightKeys: ["max_dm_dt", "max_rhs_norm_per_s"],
    allowMagnitudeLock: false,
    allowLogToggle: true,
    unitCycleOptions: ["A/m", "mT"],
  },
  dt: {
    paneKey: "dt",
    defaultTitle: "Adaptive Step",
    defaultHero: false,
    allowTwinY: false,
    defaultRightKeys: [],
    allowMagnitudeLock: false,
    allowLogToggle: true,
    staticUnitTag: "fs",
  },
};

function resolveSeriesByIds(
  allSeries: readonly ChartSeries[],
  ids: readonly string[],
): ChartSeries[] {
  const result: ChartSeries[] = [];
  const seen = new Set<string>();
  for (const targetId of ids) {
    const normalized = targetId.trim().toLowerCase();
    const match = allSeries.find(
      (item) =>
        item.id === targetId ||
        item.columnId === targetId ||
        item.quantity === targetId ||
        canonicalLiveChartColumnKey(item) === normalized,
    );
    if (match && !seen.has(match.id)) {
      seen.add(match.id);
      result.push(match);
    }
  }
  return result;
}

/**
 * Partition unified scalar table series into Overview panes respecting `paneOrder`,
 * `visiblePaneIds`, `paneSpans`, `customPanes`, and `layoutMode` (`hero`, `stack`,
 * `grid`, `split-left`, `split-right`).
 * Fully backward-compatible when called with only the legacy minimal arguments.
 */
export function buildOverviewPaneSlices({
  allSeries,
  focusedPaneId,
  focusedWindowId,
  hiddenSeriesIds,
  layoutMode,
  xAxisLabel,
  paneOrder,
  visiblePaneIds,
  paneSpans,
  panes,
  customPanes,
}: {
  allSeries: readonly ChartSeries[];
  focusedPaneId: LiveChartPaneKey | null;
  focusedWindowId?: LiveChartWindowId | null;
  hiddenSeriesIds: readonly string[];
  layoutMode: LiveChartsLayoutMode;
  xAxisLabel: string;
  paneOrder?: readonly LiveChartWindowId[];
  visiblePaneIds?: readonly LiveChartWindowId[];
  paneSpans?: Readonly<Record<string, 1 | 2>>;
  panes?: Readonly<Record<LiveChartPaneKey, LiveChartPaneUiState>>;
  customPanes?: Readonly<Record<string, LiveChartPaneUiState>>;
}): OverviewPaneSlice[] {
  const buckets: Record<LiveChartPaneKey, ChartSeries[]> = {
    mag: [],
    energy: [],
    conv: [],
    dt: [],
    hysteresis: [],
    fmr: [],
  };

  for (const item of allSeries) {
    const classified = classifyLiveChartSeriesPane(item);
    if (classified !== "other") {
      buckets[classified].push(item);
    }
  }

  const hiddenSet = new Set(hiddenSeriesIds);
  const pickVisible = (list: readonly ChartSeries[]): readonly ChartSeries[] =>
    list.filter((item) => !hiddenSet.has(item.id));

  const effectiveFocused: LiveChartWindowId | null = focusedWindowId ?? focusedPaneId;
  const effectiveOrder: readonly LiveChartWindowId[] = paneOrder ?? [
    "mag",
    "energy",
    "conv",
    "dt",
  ];
  const explicitVisibleSet: ReadonlySet<LiveChartWindowId> | null = visiblePaneIds
    ? new Set(visiblePaneIds)
    : null;

  const slices: OverviewPaneSlice[] = [];

  for (const windowId of effectiveOrder) {
    const isFocusedTarget = effectiveFocused === windowId;

    if (isBuiltinLiveChartPaneKey(windowId)) {
      if (
        windowId !== "mag" &&
        windowId !== "energy" &&
        windowId !== "conv" &&
        windowId !== "dt"
      ) {
        continue;
      }
      const meta = BUILTIN_OVERVIEW_META[windowId];
      const paneUi = panes?.[windowId];

      const isVisibleByConfig = explicitVisibleSet
        ? explicitVisibleSet.has(windowId)
        : windowId === "dt"
          ? layoutMode === "grid"
          : true;

      if (!isVisibleByConfig && !isFocusedTarget) continue;

      const rawBucket = buckets[windowId];
      const baseBucket =
        windowId === "conv"
          ? rawBucket.filter(
              (item) => !isRedundantDefaultConvergenceSeries(item, rawBucket),
            )
          : rawBucket;
      const extraSeries = paneUi?.customSeriesIds?.length
        ? resolveSeriesByIds(allSeries, paneUi.customSeriesIds)
        : [];
      const mergedList =
        extraSeries.length > 0
          ? [
              ...baseBucket,
              ...extraSeries.filter(
                (extra) => !baseBucket.some((existing) => existing.id === extra.id),
              ),
            ]
          : baseBucket;

      if (mergedList.length === 0) continue;

      const title = paneUi?.title?.trim() || meta.defaultTitle;
      const span: 1 | 2 =
        paneSpans?.[windowId] ??
        (layoutMode === "hero" && meta.defaultHero ? 2 : 1);
      const hero =
        layoutMode === "split-left" || layoutMode === "split-right"
          ? false
          : paneSpans !== undefined
            ? span === 2
            : meta.defaultHero;

      slices.push({
        allSeries: mergedList,
        allowLogToggle: meta.allowLogToggle,
        allowMagnitudeLock: meta.allowMagnitudeLock,
        allowTwinY: meta.allowTwinY || Boolean(paneUi?.twinY),
        defaultRightKeys: meta.defaultRightKeys,
        hero,
        isCustom: false,
        paneKey: windowId,
        span,
        staticUnitTag: meta.staticUnitTag ?? null,
        surface: {
          ariaLabel: `${title} live chart`,
          chartId: `live-charts:overview:${windowId}:${xAxisLabel || "x"}`,
          presentationCopy: LIVE_CHART_PRESENTATION_COPY,
          provenance: {
            dataRevision: mergedList[0]?.dataRevision ?? null,
            decimation: "minmax_lttb",
            descriptorId: `live:overview:${windowId}`,
            query: title,
            resourceKey: mergedList[0]?.source.resourceKey ?? "data.table:default",
          },
        },
        title,
        unitCycleOptions: meta.unitCycleOptions,
        visibleSeries: pickVisible(mergedList),
        windowId,
      });
      continue;
    }

    // Custom pane (`custom:*`)
    const customUi = customPanes?.[windowId];
    if (!customUi) continue;

    const isVisibleByConfig = explicitVisibleSet
      ? explicitVisibleSet.has(windowId)
      : true;
    if (!isVisibleByConfig && !isFocusedTarget) continue;

    const list =
      customUi.customSeriesIds !== undefined
        ? resolveSeriesByIds(allSeries, customUi.customSeriesIds)
        : customUi.sourcePaneKey
          ? buckets[customUi.sourcePaneKey]
          : [];

    const title = customUi.title?.trim() || "Custom Chart";
    const span: 1 | 2 = paneSpans?.[windowId] ?? 1;
    const hero =
      layoutMode === "split-left" || layoutMode === "split-right"
        ? false
        : span === 2;
    const fallbackPaneKey: LiveChartPaneKey = customUi.sourcePaneKey ?? "mag";

    slices.push({
      allSeries: list,
      allowLogToggle: true,
      allowMagnitudeLock: true,
      allowTwinY: true,
      defaultRightKeys: customUi.rightSeriesIds,
      hero,
      isCustom: true,
      paneKey: fallbackPaneKey,
      span,
      staticUnitTag: null,
      surface: {
        ariaLabel: `${title} live chart`,
        chartId: `live-charts:overview:${windowId}:${xAxisLabel || "x"}`,
        presentationCopy: LIVE_CHART_PRESENTATION_COPY,
        provenance: {
          dataRevision: list[0]?.dataRevision ?? null,
          decimation: "minmax_lttb",
          descriptorId: `live:overview:${windowId}`,
          query: title,
          resourceKey: list[0]?.source.resourceKey ?? "data.table:default",
        },
      },
      title,
      visibleSeries: pickVisible(list),
      windowId,
    });
  }

  if (effectiveFocused) {
    const focused = slices.find((slice) => slice.windowId === effectiveFocused);
    if (focused) return [focused];
  }
  return slices;
}

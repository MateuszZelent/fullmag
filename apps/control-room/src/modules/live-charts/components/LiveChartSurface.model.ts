import type { InteractiveChartSurfaceIdentity } from "@/shared/analysis-charts/interactiveChartModel";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

type ChartSeriesPoint = ChartSeries["points"][number];

import {
  canonicalLiveChartColumnKey,
  classifyLiveChartSeriesPane,
  visibleLiveChartPanes,
} from "../liveChartsPresentation";
import {
  isBuiltinLiveChartPaneKey,
  type LiveChartPaneKey,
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
      const derived = new Array<number>(n);
      if (n === 1) {
        derived[0] = Number.isFinite(ys[0]!) ? 0 : ys[0]!;
      } else {
        for (let i = 0; i < n; i += 1) {
          const i0 = Math.max(0, i - 1);
          const i1 = Math.min(n - 1, i + 1);
          const y0 = ys[i0]!;
          const y1 = ys[i1]!;
          const x0 = points[i0]!.x;
          const x1 = points[i1]!.x;
          const dx = x1 - x0;
          if (!Number.isFinite(y0) || !Number.isFinite(y1) || !Number.isFinite(dx)) {
            derived[i] = Number.NaN;
          } else if (dx === 0) {
            derived[i] = 0;
          } else {
            derived[i] = (y1 - y0) / dx;
          }
        }
      }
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

/**
 * Align target series points against a parametric X channel (`xParamSeries`) by rowIndex,
 * X coordinate, or equal-length sample index so any recorded scalar channel can serve as X axis.
 */
export function buildParametricXYSeries(
  series: readonly ChartSeries[],
  xParamSeries: ChartSeries | undefined,
): ChartSeries[] {
  if (!xParamSeries || xParamSeries.points.length === 0) {
    return [...series];
  }

  const xByRowIndex = new Map<number, number>();
  const xByX = new Map<number, number>();
  for (const pt of xParamSeries.points) {
    if (!Number.isFinite(pt.y)) continue;
    xByRowIndex.set(pt.rowIndex, pt.y);
    if (Number.isFinite(pt.x) && !xByX.has(pt.x)) {
      xByX.set(pt.x, pt.y);
    }
  }

  const paramLen = xParamSeries.points.length;

  return series.map((item) => {
    const alignedPoints: ChartSeriesPoint[] = [];
    const sameLength = item.points.length === paramLen;
    for (let idx = 0; idx < item.points.length; idx += 1) {
      const pt = item.points[idx]!;
      let newX = xByRowIndex.get(pt.rowIndex);
      if (newX === undefined) {
        newX = xByX.get(pt.x);
      }
      if (newX === undefined && sameLength) {
        const candidate = xParamSeries.points[idx]?.y;
        if (typeof candidate === "number" && Number.isFinite(candidate)) {
          newX = candidate;
        }
      }
      if (newX === undefined || !Number.isFinite(newX)) continue;
      alignedPoints.push({ ...pt, x: newX });
    }

    return {
      ...item,
      points: alignedPoints,
      xUnit: xParamSeries.unit,
    };
  });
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
    allowTwinY: false,
    defaultRightKeys: [],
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

      const baseBucket = buckets[windowId];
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
    const focused = slices.find(
      (slice) =>
        slice.windowId === effectiveFocused || slice.paneKey === effectiveFocused,
    );
    if (focused) return [focused];
  }
  return slices;
}

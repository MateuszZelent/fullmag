import type { InteractiveChartSurfaceIdentity } from "@/shared/analysis-charts/interactiveChartModel";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

import {
  classifyLiveChartSeriesPane,
  visibleLiveChartPanes,
} from "../liveChartsPresentation";
import type {
  LiveChartPaneKey,
  LiveChartsLayoutMode,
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

/**
 * Partition unified scalar table series into the Hero (1+2) / Stack / 2×2 Overview panes:
 * 1. Magnetization (`⟨m_x⟩, ⟨m_y⟩, ⟨m_z⟩`) — full-width Hero top pane
 * 2. Energies (`E_ex, E_demag, E_Z, E_ani, E_DMI, E_tot`) — bottom-left pane
 * 3. Convergence (`τ_max`, `|∂m/∂t|_max`) — bottom-right pane (Log Y default)
 * 4. Adaptive Step (`Δt`) — 4th pane shown in `2×2` grid layout
 */
export function buildOverviewPaneSlices({
  allSeries,
  focusedPaneId,
  hiddenSeriesIds,
  layoutMode,
  xAxisLabel,
}: {
  allSeries: readonly ChartSeries[];
  focusedPaneId: LiveChartPaneKey | null;
  hiddenSeriesIds: readonly string[];
  layoutMode: LiveChartsLayoutMode;
  xAxisLabel: string;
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

  const definitions: Array<{
    paneKey: LiveChartPaneKey;
    title: string;
    hero: boolean;
    include: boolean;
    allowTwinY: boolean;
    defaultRightKeys: readonly string[];
    allowMagnitudeLock: boolean;
    allowLogToggle: boolean;
    unitCycleOptions?: readonly string[];
    staticUnitTag?: string | null;
  }> = [
    {
      paneKey: "mag",
      title: "Magnetization",
      hero: true,
      include: buckets.mag.length > 0,
      allowTwinY: true,
      defaultRightKeys: ["mx", "my"],
      allowMagnitudeLock: true,
      allowLogToggle: false,
    },
    {
      paneKey: "energy",
      title: "Energies",
      hero: false,
      include: buckets.energy.length > 0,
      allowTwinY: true,
      defaultRightKeys: ["e_total", "total"],
      allowMagnitudeLock: false,
      allowLogToggle: false,
      unitCycleOptions: ["aJ", "fJ", "pJ"],
    },
    {
      paneKey: "conv",
      title: "Convergence",
      hero: false,
      include: buckets.conv.length > 0,
      allowTwinY: false,
      defaultRightKeys: [],
      allowMagnitudeLock: false,
      allowLogToggle: true,
      unitCycleOptions: ["A/m", "mT"],
    },
    {
      paneKey: "dt",
      title: "Adaptive Step",
      hero: false,
      include: layoutMode === "grid" && buckets.dt.length > 0,
      allowTwinY: false,
      defaultRightKeys: [],
      allowMagnitudeLock: false,
      allowLogToggle: true,
      staticUnitTag: "fs",
    },
  ];

  const slices = definitions
    .filter((def) => def.include)
    .map<OverviewPaneSlice>((def) => {
      const list = buckets[def.paneKey];
      const visible = pickVisible(list);
      return {
        allSeries: list,
        allowLogToggle: def.allowLogToggle,
        allowMagnitudeLock: def.allowMagnitudeLock,
        allowTwinY: def.allowTwinY,
        defaultRightKeys: def.defaultRightKeys,
        hero: def.hero,
        paneKey: def.paneKey,
        staticUnitTag: def.staticUnitTag ?? null,
        surface: {
          ariaLabel: `${def.title} live chart`,
          chartId: `live-charts:overview:${def.paneKey}:${xAxisLabel || "x"}`,
          presentationCopy: LIVE_CHART_PRESENTATION_COPY,
          provenance: {
            dataRevision: list[0]?.dataRevision ?? null,
            decimation: "minmax_lttb",
            descriptorId: `live:overview:${def.paneKey}`,
            query: def.title,
            resourceKey: list[0]?.source.resourceKey ?? "data.table:default",
          },
        },
        title: def.title,
        unitCycleOptions: def.unitCycleOptions,
        visibleSeries: visible,
      };
    });

  if (focusedPaneId) {
    const focused = slices.find((slice) => slice.paneKey === focusedPaneId);
    if (focused) return [focused];
  }
  return slices;
}

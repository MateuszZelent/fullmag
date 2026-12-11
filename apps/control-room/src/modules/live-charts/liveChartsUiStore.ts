"use client";

import { useSyncExternalStore } from "react";

import type { ChartRangePreference } from "@/kernel/workspace/liveChartPreferences";
import type { ChartLegendItem } from "@/shared/analysis-charts/ChartLegend";
import type { ChartColorName } from "@/shared/analysis-charts/fullmagChartTokens";

import {
  applyLiveChartSnapToState,
  type LiveChartSnapPlacement,
} from "./components/liveChartsSnapLayout";

export type LiveChartsViewTab =
  | "overview"
  | "magnetization"
  | "energy"
  | "convergence"
  | "custom"
  | "hysteresis"
  | "fmr";

export type LiveChartsLayoutMode =
  | "hero"
  | "stack"
  | "grid"
  | "split-left"
  | "split-right";

export type LiveChartPaneKey =
  | "mag"
  | "energy"
  | "conv"
  | "dt"
  | "hysteresis"
  | "fmr";

export type LiveChartWindowId = LiveChartPaneKey | `custom:${string}`;

export type LiveChartsGridCols = 1 | 2 | 3;

export type LiveChartsToolMode = "select" | "zoom" | "delta";

export type LiveChartsLeftTab = "explorer" | "windows" | "entries";

export type LiveChartsRightTool = "inspector" | "measure" | "export";

export type LiveChartChannelDropZone = "y1" | "y2" | "x1" | "x2";

export type LiveChartsStudioPreset = "hero" | "phase" | "all4";

export interface LiveChartSeriesStyleOverride {
  colorName?: ChartColorName;
  mode?: "line" | "area" | "markers";
  dash?: "solid" | "dash" | "dot";
  width?: number;
}

export interface LiveChartPaneTransforms {
  baselineDelta: boolean;
  derivative: boolean;
  normalize: boolean;
  emaWindow: 0 | 5 | 15 | 31;
}

export interface LiveChartReferenceLine {
  enabled: boolean;
  value: number;
  label: string;
}

export interface LiveChartPaneUiState {
  twinY: boolean;
  rightSeriesIds: readonly string[];
  yScale: "linear" | "log";
  y1Auto: boolean;
  y1Domain: readonly [number, number] | null;
  y2Auto: boolean;
  y2Domain: readonly [number, number] | null;
  displayUnitOverride: string | null;
  title?: string;
  customSeriesIds?: readonly string[];
  /** Preserves built-in bucket identity when duplicating a built-in pane into a custom window. */
  sourcePaneKey?: LiveChartPaneKey;
  xAxisMode?: "t" | "step" | "param";
  xParamSeriesId?: string | null;
  twinX?: boolean;
  x2Mode?: "step" | string;
  seriesStyles?: Readonly<Record<string, LiveChartSeriesStyleOverride>>;
  transforms?: LiveChartPaneTransforms;
  referenceLine?: LiveChartReferenceLine;
  gridStyle?: "subtle" | "full" | "none";
  legendPosition?: "header" | "hidden";
}

export interface LiveChartStageTimelineItem {
  id: string;
  index: number;
  label: string;
  shortLabel: string;
  kind: string | null;
  status: string;
  accentHue: "geometry" | "physics" | "visualization" | "material" | "study";
  xStart: number | null;
  xEnd: number | null;
}

export interface LiveChartSignalBrowserItem extends ChartLegendItem {
  columnKey: string;
  group: "Magnetization" | "Energies" | "Convergence & Solver" | "Other";
  paneKey: LiveChartPaneKey | "other";
}

export interface LiveChartRecentRow {
  step: number | null;
  tSI: number | null;
  values: Readonly<Record<string, number>>;
}

export interface LiveChartXAxisOption {
  id: string;
  label: string;
}

export interface LiveChartsPublishedSnapshot {
  mounted: boolean;
  descriptorId: string;
  xAxisId: string;
  isFollowing: boolean;
  pausedNewCount: number;
  items: readonly LiveChartSignalBrowserItem[];
  selectedSeriesIds: readonly string[];
  stages: readonly LiveChartStageTimelineItem[];
  onSeriesChange: ((ids: string[]) => void) | null;
  onResetSeries: (() => void) | null;
  onSelectStageRange?: ((fromSI: number, toSI: number) => void) | null;
  onResetStageRange?: (() => void) | null;
  totalRows: number | null;
  tableId: string;
  tableRevision: string | number | null;
  decimation: string | null;
  tMaxSI: number | null;
  sparklinesBySeriesId: Readonly<Record<string, readonly number[]>>;
  recentRows: readonly LiveChartRecentRow[];
  xAxisOptions: readonly LiveChartXAxisOption[];
  rangeMode: string;
  onXAxisChange: ((id: string) => void) | null;
  onRangeChange: ((range: ChartRangePreference) => void) | null;
  onExport: ((format: "csv" | "tsv" | "png") => void) | null;
  onFit: (() => void) | null;
  onToggleFollow: (() => void) | null;
  onSendWindowToFft: ((fromSI: number, toSI: number) => void) | null;
}

export interface LiveChartPaneMeasurement {
  paneId: LiveChartWindowId;
  xAxisId: string;
  xUnit: string;
  a: number;
  b: number;
  bySeriesId: Readonly<Record<string, {
    unit: string;
    dy: number | null;
    min: number | null;
    max: number | null;
  }>>;
}

export interface LiveChartsUiState {
  viewTab: LiveChartsViewTab;
  layoutMode: LiveChartsLayoutMode;
  focusedPaneId: LiveChartPaneKey | null;
  focusedWindowId: LiveChartWindowId | null;
  deltaEnabled: boolean;
  cursorAFrac: number;
  cursorBFrac: number;
  stageMarkersEnabled: boolean;
  stageFilterId: string;
  brushEnabled: boolean;
  hoveredSeriesId: string | null;
  xDomain: readonly [number, number] | null;
  overviewHiddenSeriesIds: readonly string[];
  panes: Readonly<Record<LiveChartPaneKey, LiveChartPaneUiState>>;
  selectedPaneId: LiveChartWindowId;
  paneOrder: readonly LiveChartWindowId[];
  visiblePaneIds: readonly LiveChartWindowId[];
  paneSpans: Readonly<Record<string, 1 | 2>>;
  gridCols: LiveChartsGridCols;
  splitPrimaryPaneId: LiveChartWindowId | null;
  toolMode: LiveChartsToolMode;
  leftTab: LiveChartsLeftTab;
  rightTool: LiveChartsRightTool;
  rightToolActive: boolean;
  leftDrawerMode: "live-charts" | "explorer";
  customPanes: Readonly<Record<string, LiveChartPaneUiState>>;
  draggingChannelId: string | null;
  draggingPaneId: LiveChartWindowId | null;
}

export const LIVE_CHARTS_QUICK_CHART_PREFIX = "live-charts:";

export const DEFAULT_LIVE_CHART_PANE_TRANSFORMS: Readonly<LiveChartPaneTransforms> =
  Object.freeze({
    baselineDelta: false,
    derivative: false,
    normalize: false,
    emaWindow: 0,
  });

export const DEFAULT_LIVE_CHART_REFERENCE_LINE: Readonly<LiveChartReferenceLine> =
  Object.freeze({
    enabled: false,
    value: 0,
    label: "Threshold",
  });

const BUILTIN_PANE_KEYS: readonly LiveChartPaneKey[] = [
  "mag",
  "energy",
  "conv",
  "dt",
  "hysteresis",
  "fmr",
];

const BUILTIN_PANE_KEY_SET: ReadonlySet<string> = new Set<string>(BUILTIN_PANE_KEYS);

const DEFAULT_OVERVIEW_PANE_ORDER: readonly LiveChartWindowId[] = [
  "mag",
  "energy",
  "conv",
  "dt",
];

const DEFAULT_VISIBLE_PANE_IDS: readonly LiveChartWindowId[] = [
  "mag",
  "energy",
  "conv",
];

export function isBuiltinLiveChartPaneKey(
  id: LiveChartWindowId | string,
): id is LiveChartPaneKey {
  return BUILTIN_PANE_KEY_SET.has(id);
}

function createBasePaneState(
  overrides: Partial<LiveChartPaneUiState> = {},
): LiveChartPaneUiState {
  return {
    twinY: false,
    rightSeriesIds: [],
    yScale: "linear",
    y1Auto: true,
    y1Domain: null,
    y2Auto: true,
    y2Domain: null,
    displayUnitOverride: null,
    xAxisMode: "t",
    xParamSeriesId: null,
    twinX: false,
    x2Mode: "step",
    seriesStyles: {},
    transforms: { ...DEFAULT_LIVE_CHART_PANE_TRANSFORMS },
    referenceLine: { ...DEFAULT_LIVE_CHART_REFERENCE_LINE },
    gridStyle: "subtle",
    legendPosition: "header",
    ...overrides,
  };
}

function createInitialPanes(): Record<LiveChartPaneKey, LiveChartPaneUiState> {
  return {
    mag: createBasePaneState({
      title: "Magnetization",
      rightSeriesIds: ["mx", "my"],
    }),
    energy: createBasePaneState({
      title: "Energies",
      rightSeriesIds: ["e_total", "total"],
    }),
    conv: createBasePaneState({
      title: "Convergence",
      twinY: true,
      rightSeriesIds: ["max_dm_dt", "max_rhs_norm_per_s"],
      yScale: "log",
    }),
    dt: createBasePaneState({
      title: "Adaptive Step",
    }),
    hysteresis: createBasePaneState({
      title: "Hysteresis Sweep",
    }),
    fmr: createBasePaneState({
      title: "FMR Absorption Spectrum",
    }),
  };
}

const EMPTY_PUBLISHED: LiveChartsPublishedSnapshot = {
  mounted: false,
  descriptorId: "magnetization",
  xAxisId: "t",
  isFollowing: true,
  pausedNewCount: 0,
  items: [],
  selectedSeriesIds: [],
  stages: [],
  onSeriesChange: null,
  onResetSeries: null,
  onSelectStageRange: null,
  onResetStageRange: null,
  totalRows: null,
  tableId: "default",
  tableRevision: null,
  decimation: null,
  tMaxSI: null,
  sparklinesBySeriesId: {},
  recentRows: [],
  xAxisOptions: [],
  rangeMode: "follow",
  onXAxisChange: null,
  onRangeChange: null,
  onExport: null,
  onFit: null,
  onToggleFollow: null,
  onSendWindowToFft: null,
};

function createInitialState(): LiveChartsUiState {
  return {
    viewTab: "overview",
    layoutMode: "hero",
    focusedPaneId: null,
    focusedWindowId: null,
    deltaEnabled: false,
    cursorAFrac: 0.25,
    cursorBFrac: 0.65,
    stageMarkersEnabled: true,
    stageFilterId: "all",
    brushEnabled: true,
    hoveredSeriesId: null,
    xDomain: null,
    overviewHiddenSeriesIds: [],
    panes: createInitialPanes(),
    selectedPaneId: "mag",
    paneOrder: [...DEFAULT_OVERVIEW_PANE_ORDER],
    visiblePaneIds: [...DEFAULT_VISIBLE_PANE_IDS],
    paneSpans: { mag: 2 },
    gridCols: 2,
    splitPrimaryPaneId: null,
    toolMode: "select",
    leftTab: "explorer",
    rightTool: "inspector",
    rightToolActive: true,
    leftDrawerMode: "live-charts",
    customPanes: {},
    draggingChannelId: null,
    draggingPaneId: null,
  };
}

const SERVER_SNAPSHOT: LiveChartsUiState = createInitialState();

const FALLBACK_CUSTOM_PANE_STATE: LiveChartPaneUiState = createBasePaneState({
  title: "Custom Chart",
  customSeriesIds: [],
});

/**
 * Retrieve the LiveChartPaneUiState for either a built-in LiveChartPaneKey or a custom window ID.
 */
export function getPaneUiState(
  state: LiveChartsUiState,
  id: LiveChartWindowId,
): LiveChartPaneUiState {
  if (isBuiltinLiveChartPaneKey(id)) {
    return state.panes[id];
  }
  return state.customPanes[id] ?? FALLBACK_CUSTOM_PANE_STATE;
}

type StoreListener = () => void;

/**
 * Dedicated store for LiveChartsModule -> Left Explorer / Right Inspector metadata publishing.
 * Kept isolated from LiveChartsUiStore listeners so publishing snapshots never triggers
 * re-renders in chart panes or toolbar controls.
 */
class LiveChartsPublishedStore {
  private readonly listeners = new Set<StoreListener>();
  private snapshot: LiveChartsPublishedSnapshot = EMPTY_PUBLISHED;

  getSnapshot = (): LiveChartsPublishedSnapshot => this.snapshot;
  getServerSnapshot = (): LiveChartsPublishedSnapshot => EMPTY_PUBLISHED;

  subscribe = (listener: StoreListener): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  publish(next: LiveChartsPublishedSnapshot): void {
    if (publishedSnapshotsEqual(this.snapshot, next)) return;
    this.snapshot = next;
    for (const listener of this.listeners) listener();
  }

  clear(): void {
    if (!this.snapshot.mounted) return;
    this.snapshot = EMPTY_PUBLISHED;
    for (const listener of this.listeners) listener();
  }
}

export const liveChartsPublishedStore = new LiveChartsPublishedStore();

class LiveChartsUiStore {
  private readonly listeners = new Set<StoreListener>();
  private state: LiveChartsUiState = createInitialState();
  private paneMeasurement: LiveChartPaneMeasurement | null = null;
  private nextCustomPaneSeq = 5;
  private dtVisibilityToggled = false;

  getSnapshot = (): LiveChartsUiState => this.state;
  getPaneMeasurement = (): LiveChartPaneMeasurement | null => this.paneMeasurement;
  getServerSnapshot = (): LiveChartsUiState => SERVER_SNAPSHOT;
  getPublishedSnapshot = (): LiveChartsPublishedSnapshot =>
    liveChartsPublishedStore.getSnapshot();

  subscribe = (listener: StoreListener): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  setViewTab(viewTab: LiveChartsViewTab): void {
    if (
      this.state.viewTab === viewTab &&
      this.state.focusedPaneId === null &&
      this.state.focusedWindowId === null
    ) {
      return;
    }
    this.commit({
      ...this.state,
      viewTab,
      focusedPaneId: null,
      focusedWindowId: null,
    });
  }

  setLayoutMode(layoutMode: LiveChartsLayoutMode): void {
    let nextVisible = this.state.visiblePaneIds;
    if (!this.dtVisibilityToggled && this.state.paneOrder.includes("dt")) {
      if (layoutMode === "grid" && !nextVisible.includes("dt")) {
        nextVisible = orderedVisibleIds(this.state.paneOrder, [...nextVisible, "dt"]);
      } else if (
        (layoutMode === "hero" || layoutMode === "stack") &&
        nextVisible.includes("dt")
      ) {
        nextVisible = nextVisible.filter((id) => id !== "dt");
      }
    }

    const isSplit = layoutMode === "split-left" || layoutMode === "split-right";
    const nextSplitPrimary = isSplit
      ? (this.state.splitPrimaryPaneId ?? this.state.selectedPaneId)
      : null;
    const nextGridCols: LiveChartsGridCols =
      layoutMode === "stack"
        ? 1
        : layoutMode === "grid" && this.state.gridCols === 1
          ? 2
          : this.state.gridCols;

    this.commit({
      ...this.state,
      layoutMode,
      gridCols: nextGridCols,
      splitPrimaryPaneId: nextSplitPrimary,
      visiblePaneIds: nextVisible,
      focusedPaneId: null,
      focusedWindowId: null,
      viewTab: this.state.viewTab === "overview" ? this.state.viewTab : "overview",
    });
  }

  toggleFocusedPane(paneId: LiveChartWindowId): void {
    const currentlyFocused = this.state.focusedWindowId ?? this.state.focusedPaneId;
    const nextWindow = currentlyFocused === paneId ? null : paneId;
    const nextBuiltin =
      nextWindow !== null && isBuiltinLiveChartPaneKey(nextWindow) ? nextWindow : null;
    this.commit({
      ...this.state,
      focusedPaneId: nextBuiltin,
      focusedWindowId: nextWindow,
      selectedPaneId: nextWindow ?? this.state.selectedPaneId,
    });
  }

  selectPane(id: LiveChartWindowId): void {
    if (this.state.selectedPaneId === id) return;
    this.commit({ ...this.state, selectedPaneId: id });
  }

  togglePaneVisible(id: LiveChartWindowId): void {
    if (id === "dt") {
      this.dtVisibilityToggled = true;
    }
    const exists = this.state.visiblePaneIds.includes(id);
    const nextVisible = exists
      ? this.state.visiblePaneIds.filter((entry) => entry !== id)
      : orderedVisibleIds(this.state.paneOrder, [...this.state.visiblePaneIds, id]);

    const clearedFocus =
      exists && (this.state.focusedWindowId === id || this.state.focusedPaneId === id);
    const nextSelected =
      exists && this.state.selectedPaneId === id
        ? (nextVisible[0] ?? this.state.paneOrder[0] ?? "mag")
        : this.state.selectedPaneId;
    const nextSplitPrimary =
      exists && this.state.splitPrimaryPaneId === id
        ? (nextVisible[0] ?? null)
        : this.state.splitPrimaryPaneId;

    this.commit({
      ...this.state,
      visiblePaneIds: nextVisible,
      selectedPaneId: nextSelected,
      splitPrimaryPaneId: nextSplitPrimary,
      ...(clearedFocus ? { focusedPaneId: null, focusedWindowId: null } : {}),
    });
  }

  setPaneSpan(id: LiveChartWindowId, span: 1 | 2): void {
    const nextSpans: Record<string, 1 | 2> = { ...this.state.paneSpans, [id]: span };
    const nextLayout: LiveChartsLayoutMode =
      this.state.layoutMode === "split-left" || this.state.layoutMode === "split-right"
        ? "grid"
        : this.state.layoutMode;
    this.commit({
      ...this.state,
      layoutMode: nextLayout,
      splitPrimaryPaneId: nextLayout === "grid" ? null : this.state.splitPrimaryPaneId,
      paneSpans: nextSpans,
    });
  }

  addCustomPane(seriesIds: readonly string[], title?: string): LiveChartWindowId {
    const seq = this.nextCustomPaneSeq++;
    const id: LiveChartWindowId = `custom:p${seq}`;
    const uniqueSeriesIds = [...new Set(seriesIds)];
    const trimmedTitle = title?.trim();
    const paneState = createBasePaneState({
      title: trimmedTitle && trimmedTitle.length > 0 ? trimmedTitle : `Custom Chart P${seq}`,
      customSeriesIds: uniqueSeriesIds,
    });
    const nextOrder = [...this.state.paneOrder, id];
    const nextVisible = orderedVisibleIds(nextOrder, [...this.state.visiblePaneIds, id]);
    this.commit({
      ...this.state,
      viewTab: "overview",
      customPanes: { ...this.state.customPanes, [id]: paneState },
      paneOrder: nextOrder,
      visiblePaneIds: nextVisible,
      paneSpans: { ...this.state.paneSpans, [id]: 1 },
      selectedPaneId: id,
      focusedPaneId: null,
      focusedWindowId: null,
    });
    return id;
  }

  private editableSeriesIds(
    id: LiveChartWindowId,
    pane: LiveChartPaneUiState,
    renderedSeriesIds?: readonly string[],
  ): readonly string[] {
    const builtin = isBuiltinLiveChartPaneKey(id);
    if (!builtin && pane.customSeriesIds !== undefined) return pane.customSeriesIds;
    const sourceKey = builtin ? id : pane.sourcePaneKey;
    const inherited = renderedSeriesIds ?? this.getPublishedSnapshot().items
      .filter((item) => item.paneKey === sourceKey)
      .map((item) => item.id);
    return [...new Set([...inherited, ...(pane.customSeriesIds ?? [])])];
  }

  removeCustomPaneSeries(id: LiveChartWindowId, seriesId: string, columnKey: string): void {
    if (isBuiltinLiveChartPaneKey(id) || !this.state.customPanes[id]) return;
    const keep = (entry: string) => entry !== seriesId && entry !== columnKey;
    this.updatePaneById(id, (pane) => ({
      customSeriesIds: this.editableSeriesIds(id, pane).filter(keep),
      rightSeriesIds: pane.rightSeriesIds.filter(keep),
    }));
  }

  duplicatePane(id: LiveChartWindowId): LiveChartWindowId | null {
    const hasPane = isBuiltinLiveChartPaneKey(id)
      ? Boolean(this.state.panes[id])
      : Boolean(this.state.customPanes[id]);
    if (!hasPane) return null;

    const source = getPaneUiState(this.state, id);
    const seq = this.nextCustomPaneSeq++;
    const nextId: LiveChartWindowId = `custom:p${seq}`;
    const baseTitle = source.title?.trim() || id;
    const clonedStyles: Record<string, LiveChartSeriesStyleOverride> = {};
    if (source.seriesStyles) {
      for (const [key, value] of Object.entries(source.seriesStyles)) {
        clonedStyles[key] = { ...value };
      }
    }
    let customSeriesIds = source.customSeriesIds;
    if (isBuiltinLiveChartPaneKey(id)) {
      customSeriesIds = source.customSeriesIds?.length
        ? this.editableSeriesIds(id, source)
        : undefined;
    }
    const copy: LiveChartPaneUiState = {
      ...source,
      title: `${baseTitle} (Copy)`,
      rightSeriesIds: [...source.rightSeriesIds],
      customSeriesIds: customSeriesIds && [...customSeriesIds],
      ...(isBuiltinLiveChartPaneKey(id)
        ? { sourcePaneKey: id }
        : source.sourcePaneKey
          ? { sourcePaneKey: source.sourcePaneKey }
          : {}),
      y1Domain: source.y1Domain ? [source.y1Domain[0], source.y1Domain[1]] : null,
      y2Domain: source.y2Domain ? [source.y2Domain[0], source.y2Domain[1]] : null,
      seriesStyles: clonedStyles,
      transforms: source.transforms
        ? { ...source.transforms }
        : { ...DEFAULT_LIVE_CHART_PANE_TRANSFORMS },
      referenceLine: source.referenceLine
        ? { ...source.referenceLine }
        : { ...DEFAULT_LIVE_CHART_REFERENCE_LINE },
    };

    const nextOrder = [...this.state.paneOrder, nextId];
    const nextVisible = orderedVisibleIds(nextOrder, [...this.state.visiblePaneIds, nextId]);
    const sourceSpan = this.state.paneSpans[id] ?? 1;

    this.commit({
      ...this.state,
      viewTab: "overview",
      customPanes: { ...this.state.customPanes, [nextId]: copy },
      paneOrder: nextOrder,
      visiblePaneIds: nextVisible,
      paneSpans: { ...this.state.paneSpans, [nextId]: sourceSpan },
      selectedPaneId: nextId,
      focusedPaneId: null,
      focusedWindowId: null,
    });
    return nextId;
  }

  removeCustomPane(id: LiveChartWindowId): void {
    if (isBuiltinLiveChartPaneKey(id)) return;
    if (!(id in this.state.customPanes)) return;

    const nextCustomPanes: Record<string, LiveChartPaneUiState> = {
      ...this.state.customPanes,
    };
    delete nextCustomPanes[id];

    const nextOrder = this.state.paneOrder.filter((entry) => entry !== id);
    const nextVisible = this.state.visiblePaneIds.filter((entry) => entry !== id);
    const nextSpans: Record<string, 1 | 2> = { ...this.state.paneSpans };
    delete nextSpans[id];

    const nextSelected =
      this.state.selectedPaneId === id
        ? (nextVisible[0] ?? nextOrder[0] ?? "mag")
        : this.state.selectedPaneId;
    const nextSplitPrimary =
      this.state.splitPrimaryPaneId === id ? (nextVisible[0] ?? null) : this.state.splitPrimaryPaneId;
    const nextFocusedWindow =
      this.state.focusedWindowId === id ? null : this.state.focusedWindowId;

    this.commit({
      ...this.state,
      customPanes: nextCustomPanes,
      paneOrder: nextOrder,
      visiblePaneIds: nextVisible,
      paneSpans: nextSpans,
      selectedPaneId: nextSelected,
      splitPrimaryPaneId: nextSplitPrimary,
      focusedWindowId: nextFocusedWindow,
    });
  }

  setGridCols(cols: LiveChartsGridCols): void {
    let nextVisible = this.state.visiblePaneIds;
    if (
      !this.dtVisibilityToggled &&
      cols >= 2 &&
      this.state.paneOrder.includes("dt") &&
      !nextVisible.includes("dt")
    ) {
      nextVisible = orderedVisibleIds(this.state.paneOrder, [...nextVisible, "dt"]);
    }
    this.commit({
      ...this.state,
      viewTab: "overview",
      layoutMode: "grid",
      gridCols: cols,
      splitPrimaryPaneId: null,
      focusedPaneId: null,
      focusedWindowId: null,
      visiblePaneIds: nextVisible,
    });
  }

  setSplitLayout(side: "left" | "right", primaryPaneId?: LiveChartWindowId): void {
    const primary = primaryPaneId ?? this.state.selectedPaneId;
    const layoutMode: LiveChartsLayoutMode =
      side === "left" ? "split-left" : "split-right";
    const visibleSet = new Set(this.state.visiblePaneIds);
    visibleSet.add(primary);
    if (visibleSet.size < 2) {
      for (const candidate of this.state.paneOrder) {
        visibleSet.add(candidate);
        if (visibleSet.size >= 2) break;
      }
    }
    const nextVisible = orderedVisibleIds(this.state.paneOrder, [...visibleSet]);
    this.commit({
      ...this.state,
      viewTab: "overview",
      layoutMode,
      splitPrimaryPaneId: primary,
      selectedPaneId: primary,
      focusedPaneId: null,
      focusedWindowId: null,
      visiblePaneIds: nextVisible,
    });
  }

  setToolMode(toolMode: LiveChartsToolMode): void {
    const nextDeltaEnabled = toolMode === "delta" ? true : this.state.deltaEnabled;
    if (
      this.state.toolMode === toolMode &&
      this.state.deltaEnabled === nextDeltaEnabled
    ) {
      return;
    }
    this.commit({
      ...this.state,
      toolMode,
      deltaEnabled: nextDeltaEnabled,
    });
  }

  setLeftTab(leftTab: LiveChartsLeftTab): void {
    if (this.state.leftTab === leftTab) return;
    this.commit({ ...this.state, leftTab });
  }

  setRightTool(rightTool: LiveChartsRightTool): void {
    if (this.state.rightTool === rightTool && this.state.rightToolActive) return;
    this.commit({ ...this.state, rightTool, rightToolActive: true });
  }

  setRightToolActive(rightToolActive: boolean): void {
    if (this.state.rightToolActive === rightToolActive) return;
    this.commit({ ...this.state, rightToolActive });
  }

  setLeftDrawerMode(leftDrawerMode: "live-charts" | "explorer"): void {
    if (this.state.leftDrawerMode === leftDrawerMode) return;
    this.commit({ ...this.state, leftDrawerMode });
  }

  setDraggingChannelId(draggingChannelId: string | null): void {
    if (this.state.draggingChannelId === draggingChannelId) return;
    this.commit({ ...this.state, draggingChannelId });
  }

  setDraggingPaneId(draggingPaneId: LiveChartWindowId | null): void {
    if (this.state.draggingPaneId === draggingPaneId) return;
    this.commit({ ...this.state, draggingPaneId });
  }

  toggleDeltaEnabled(): void {
    const nextDelta = !this.state.deltaEnabled;
    const nextToolMode: LiveChartsToolMode =
      !nextDelta && this.state.toolMode === "delta" ? "select" : this.state.toolMode;
    this.commit({
      ...this.state,
      deltaEnabled: nextDelta,
      toolMode: nextToolMode,
    });
  }

  publishPaneMeasurement(measurement: LiveChartPaneMeasurement): () => void {
    this.paneMeasurement = measurement;
    this.notify();
    return () => {
      if (this.paneMeasurement === measurement) {
        this.paneMeasurement = null;
        this.notify();
      }
    };
  }

  setDeltaCursors(cursorAFrac: number, cursorBFrac: number): void {
    const clampedA = clampFrac(cursorAFrac);
    const clampedB = clampFrac(cursorBFrac);
    if (this.state.cursorAFrac === clampedA && this.state.cursorBFrac === clampedB) return;
    this.commit({ ...this.state, cursorAFrac: clampedA, cursorBFrac: clampedB });
  }

  toggleStageMarkers(): void {
    this.commit({ ...this.state, stageMarkersEnabled: !this.state.stageMarkersEnabled });
  }

  setStageFilterId(stageFilterId: string): void {
    const next =
      this.state.stageFilterId === stageFilterId && stageFilterId !== "all"
        ? "all"
        : stageFilterId;
    if (this.state.stageFilterId === next && this.state.xDomain === null) return;
    this.commit({ ...this.state, stageFilterId: next, xDomain: null });
  }

  toggleBrushEnabled(): void {
    this.commit({ ...this.state, brushEnabled: !this.state.brushEnabled });
  }

  setHoveredSeriesId(hoveredSeriesId: string | null): void {
    if (this.state.hoveredSeriesId === hoveredSeriesId) return;
    this.commit({ ...this.state, hoveredSeriesId });
  }

  setXDomain(xDomain: readonly [number, number] | null): void {
    const normalized = normalizeDomain(xDomain);
    if (domainsEqual(this.state.xDomain, normalized)) return;
    this.commit({ ...this.state, xDomain: normalized });
  }

  setOverviewHiddenSeriesIds(ids: readonly string[]): void {
    const unique = [...new Set(ids)];
    if (stringArraysEqual(this.state.overviewHiddenSeriesIds, unique)) return;
    this.commit({ ...this.state, overviewHiddenSeriesIds: unique });
  }

  toggleOverviewSeries(seriesId: string): void {
    const exists = this.state.overviewHiddenSeriesIds.includes(seriesId);
    const next = exists
      ? this.state.overviewHiddenSeriesIds.filter((id) => id !== seriesId)
      : [...this.state.overviewHiddenSeriesIds, seriesId];
    this.commit({ ...this.state, overviewHiddenSeriesIds: next });
  }

  soloOverviewPaneSeries(paneSeriesIds: readonly string[], seriesId: string): void {
    const hiddenSet = new Set(this.state.overviewHiddenSeriesIds);
    const visibleInPane = paneSeriesIds.filter((id) => !hiddenSet.has(id));
    if (visibleInPane.length === 1 && visibleInPane[0] === seriesId) {
      for (const id of paneSeriesIds) hiddenSet.delete(id);
    } else {
      for (const id of paneSeriesIds) {
        if (id === seriesId) hiddenSet.delete(id);
        else hiddenSet.add(id);
      }
    }
    this.setOverviewHiddenSeriesIds([...hiddenSet]);
  }

  clearOverviewHiddenSeries(): void {
    if (this.state.overviewHiddenSeriesIds.length === 0) return;
    this.commit({ ...this.state, overviewHiddenSeriesIds: [] });
  }

  updatePane(
    paneKey: LiveChartPaneKey,
    updater: (current: LiveChartPaneUiState) => Partial<LiveChartPaneUiState>,
  ): void {
    this.updatePaneById(paneKey, updater);
  }

  updatePaneById(
    id: LiveChartWindowId,
    updater: (current: LiveChartPaneUiState) => Partial<LiveChartPaneUiState>,
  ): void {
    if (isBuiltinLiveChartPaneKey(id)) {
      const current = this.state.panes[id];
      const patch = updater(current);
      const nextPane = mergePanePatch(current, patch);
      this.commit({
        ...this.state,
        panes: { ...this.state.panes, [id]: nextPane },
      });
      return;
    }

    const current = this.state.customPanes[id];
    if (!current) return;
    const patch = updater(current);
    const nextPane = mergePanePatch(current, patch);
    this.commit({
      ...this.state,
      customPanes: { ...this.state.customPanes, [id]: nextPane },
    });
  }

  setPaneSeriesStyle(
    paneId: LiveChartWindowId,
    seriesKey: string,
    patch: Partial<LiveChartSeriesStyleOverride>,
  ): void {
    this.updatePaneById(paneId, (current) => {
      const prevStyle = current.seriesStyles?.[seriesKey] ?? {};
      return {
        seriesStyles: {
          ...(current.seriesStyles ?? {}),
          [seriesKey]: { ...prevStyle, ...patch },
        },
      };
    });
  }

  dropChannelOnPane(
    paneId: LiveChartWindowId,
    seriesId: string,
    seriesUnit: string,
    existingUnits: readonly string[],
    zone: LiveChartChannelDropZone,
    renderedSeriesIds?: readonly string[],
  ): void {
    const paneExists = isBuiltinLiveChartPaneKey(paneId)
      ? Boolean(this.state.panes[paneId])
      : Boolean(this.state.customPanes[paneId]);
    if (!paneExists) return;

    const current = getPaneUiState(this.state, paneId);
    let patch: Partial<LiveChartPaneUiState> = {};
    const appendYSeries = () => {
      const ids = isBuiltinLiveChartPaneKey(paneId)
        ? current.customSeriesIds ?? []
        : this.editableSeriesIds(paneId, current, renderedSeriesIds);
      return appendUnique(ids, seriesId);
    };

    if (zone === "y1") {
      const nextCustomSeriesIds = appendYSeries();
      const unitMismatch =
        existingUnits.length > 0 &&
        seriesUnit.length > 0 &&
        !existingUnits.includes(seriesUnit);
      if (unitMismatch) {
        patch = {
          customSeriesIds: nextCustomSeriesIds,
          twinY: true,
          rightSeriesIds: appendUnique(current.twinY ? current.rightSeriesIds : [], seriesId),
        };
      } else {
        patch = {
          customSeriesIds: nextCustomSeriesIds,
          rightSeriesIds: current.rightSeriesIds.filter((entry) => entry !== seriesId),
        };
      }
    } else if (zone === "y2") {
      patch = {
        customSeriesIds: appendYSeries(),
        twinY: true,
        rightSeriesIds: appendUnique(current.twinY ? current.rightSeriesIds : [], seriesId),
      };
    } else if (zone === "x1") {
      patch = {
        xAxisMode: "param",
        xParamSeriesId: seriesId,
      };
    } else if (zone === "x2") {
      patch = {
        twinX: true,
        x2Mode: seriesId,
      };
    }

    const nextPane = mergePanePatch(current, patch);
    const nextHidden =
      zone === "y1" || zone === "y2"
        ? this.state.overviewHiddenSeriesIds.filter((entry) => entry !== seriesId)
        : this.state.overviewHiddenSeriesIds;
    const nextVisible = this.state.visiblePaneIds.includes(paneId)
      ? this.state.visiblePaneIds
      : orderedVisibleIds(this.state.paneOrder, [...this.state.visiblePaneIds, paneId]);

    if (isBuiltinLiveChartPaneKey(paneId)) {
      this.commit({
        ...this.state,
        selectedPaneId: paneId,
        visiblePaneIds: nextVisible,
        overviewHiddenSeriesIds: nextHidden,
        panes: { ...this.state.panes, [paneId]: nextPane },
      });
    } else {
      this.commit({
        ...this.state,
        selectedPaneId: paneId,
        visiblePaneIds: nextVisible,
        overviewHiddenSeriesIds: nextHidden,
        customPanes: { ...this.state.customPanes, [paneId]: nextPane },
      });
    }
  }

  applySnapCommit(draggedId: LiveChartWindowId, snap: LiveChartSnapPlacement): void {
    const next = applyLiveChartSnapToState(this.state, draggedId, snap);
    if (next === this.state) return;
    this.commit(next);
  }

  resetPaneDefaults(id: LiveChartWindowId): void {
    if (isBuiltinLiveChartPaneKey(id)) {
      const defaults = createInitialPanes()[id];
      const current = this.state.panes[id];
      this.commit({
        ...this.state,
        panes: {
          ...this.state.panes,
          [id]: {
            ...defaults,
            title: current.title ?? defaults.title,
          },
        },
      });
      return;
    }

    const current = this.state.customPanes[id];
    if (!current) return;
    this.commit({
      ...this.state,
      customPanes: {
        ...this.state.customPanes,
        [id]: createBasePaneState({
          title: current.title,
          customSeriesIds: current.customSeriesIds
            ? [...current.customSeriesIds]
            : undefined,
          sourcePaneKey: current.sourcePaneKey,
        }),
      },
    });
  }

  applyStudioPreset(preset: LiveChartsStudioPreset): void {
    if (preset === "hero") {
      this.dtVisibilityToggled = false;
      const resetPanes: Record<LiveChartPaneKey, LiveChartPaneUiState> = {
        ...this.state.panes,
        mag: { ...this.state.panes.mag, xAxisMode: "t" },
        energy: { ...this.state.panes.energy, xAxisMode: "t" },
        conv: { ...this.state.panes.conv, xAxisMode: "t" },
        dt: { ...this.state.panes.dt, xAxisMode: "t" },
      };
      this.commit({
        ...this.state,
        viewTab: "overview",
        layoutMode: "hero",
        gridCols: 2,
        focusedPaneId: null,
        focusedWindowId: null,
        splitPrimaryPaneId: null,
        paneOrder: [...DEFAULT_OVERVIEW_PANE_ORDER, ...Object.keys(this.state.customPanes) as LiveChartWindowId[]],
        visiblePaneIds: [...DEFAULT_VISIBLE_PANE_IDS],
        paneSpans: { mag: 2 },
        selectedPaneId: "mag",
        panes: resetPanes,
      });
      return;
    }

    if (preset === "phase") {
      this.dtVisibilityToggled = true;
      const magCurrent = this.state.panes.mag;
      const energyCurrent = this.state.panes.energy;
      this.commit({
        ...this.state,
        viewTab: "overview",
        layoutMode: "grid",
        gridCols: 2,
        focusedPaneId: null,
        focusedWindowId: null,
        splitPrimaryPaneId: null,
        visiblePaneIds: ["mag", "energy"],
        paneSpans: { mag: 1, energy: 1 },
        selectedPaneId: "mag",
        panes: {
          ...this.state.panes,
          mag: {
            ...magCurrent,
            xAxisMode: "param",
          },
          energy: {
            ...energyCurrent,
            transforms: {
              ...(energyCurrent.transforms ?? DEFAULT_LIVE_CHART_PANE_TRANSFORMS),
              baselineDelta: true,
            },
          },
        },
      });
      return;
    }

    // preset === "all4"
    this.dtVisibilityToggled = false;
    const allOrder = this.state.paneOrder;
    const resetPanes: Record<LiveChartPaneKey, LiveChartPaneUiState> = {
      ...this.state.panes,
      mag: { ...this.state.panes.mag, xAxisMode: "t" },
      energy: { ...this.state.panes.energy, xAxisMode: "t" },
      conv: { ...this.state.panes.conv, xAxisMode: "t" },
      dt: { ...this.state.panes.dt, xAxisMode: "t" },
    };
    this.commit({
      ...this.state,
      viewTab: "overview",
      layoutMode: "grid",
      gridCols: 2,
      focusedPaneId: null,
      focusedWindowId: null,
      splitPrimaryPaneId: null,
      visiblePaneIds: [...allOrder],
      paneSpans: {},
      selectedPaneId: allOrder.includes("conv") ? "conv" : (allOrder[0] ?? "mag"),
      panes: resetPanes,
    });
  }

  togglePaneTwinY(paneKey: LiveChartPaneKey, defaultRightKeys: readonly string[]): void {
    this.updatePane(paneKey, (current) => {
      const nextTwin = !current.twinY;
      const rightSeriesIds =
        nextTwin && current.rightSeriesIds.length === 0
          ? [...defaultRightKeys]
          : current.rightSeriesIds;
      return { twinY: nextTwin, rightSeriesIds };
    });
  }

  toggleSeriesAxisAssignment(paneKey: LiveChartPaneKey, seriesKey: string): void {
    this.updatePane(paneKey, (current) => {
      const exists = current.rightSeriesIds.includes(seriesKey);
      const rightSeriesIds = exists
        ? current.rightSeriesIds.filter((entry) => entry !== seriesKey)
        : [...current.rightSeriesIds, seriesKey];
      return { rightSeriesIds };
    });
  }

  resetAllAxes(): void {
    const resetPanes: Record<LiveChartPaneKey, LiveChartPaneUiState> = {
      mag: { ...this.state.panes.mag, y1Auto: true, y1Domain: null, y2Auto: true, y2Domain: null },
      energy: { ...this.state.panes.energy, y1Auto: true, y1Domain: null, y2Auto: true, y2Domain: null },
      conv: { ...this.state.panes.conv, y1Auto: true, y1Domain: null, y2Auto: true, y2Domain: null },
      dt: { ...this.state.panes.dt, y1Auto: true, y1Domain: null, y2Auto: true, y2Domain: null },
      hysteresis: { ...this.state.panes.hysteresis, y1Auto: true, y1Domain: null, y2Auto: true, y2Domain: null },
      fmr: { ...this.state.panes.fmr, y1Auto: true, y1Domain: null, y2Auto: true, y2Domain: null },
    };
    const resetCustomPanes: Record<string, LiveChartPaneUiState> = {};
    for (const [id, pane] of Object.entries(this.state.customPanes)) {
      resetCustomPanes[id] = {
        ...pane,
        y1Auto: true,
        y1Domain: null,
        y2Auto: true,
        y2Domain: null,
      };
    }
    this.commit({
      ...this.state,
      stageFilterId: "all",
      xDomain: null,
      panes: resetPanes,
      customPanes: resetCustomPanes,
    });
  }

  publishSnapshot(snapshot: LiveChartsPublishedSnapshot): void {
    liveChartsPublishedStore.publish(snapshot);
  }

  clearPublished(): void {
    liveChartsPublishedStore.clear();
  }

  reset(): void {
    this.nextCustomPaneSeq = 5;
    this.paneMeasurement = null;
    this.dtVisibilityToggled = false;
    this.commit(createInitialState());
    liveChartsPublishedStore.clear();
  }

  private commit(next: LiveChartsUiState): void {
    this.state = next;
    this.notify();
  }

  private notify(): void {
    for (const listener of this.listeners) listener();
  }
}

function mergePanePatch(
  current: LiveChartPaneUiState,
  patch: Partial<LiveChartPaneUiState>,
): LiveChartPaneUiState {
  return {
    ...current,
    ...patch,
    y1Domain:
      patch.y1Domain !== undefined ? normalizeDomain(patch.y1Domain) : current.y1Domain,
    y2Domain:
      patch.y2Domain !== undefined ? normalizeDomain(patch.y2Domain) : current.y2Domain,
  };
}

function appendUnique(list: readonly string[], item: string): readonly string[] {
  return list.includes(item) ? list : [...list, item];
}

function orderedVisibleIds(
  paneOrder: readonly LiveChartWindowId[],
  visibleIds: readonly LiveChartWindowId[],
): readonly LiveChartWindowId[] {
  const visibleSet = new Set(visibleIds);
  const ordered = paneOrder.filter((id) => visibleSet.has(id));
  const orderedSet = new Set(ordered);
  for (const id of visibleIds) {
    if (!orderedSet.has(id)) {
      orderedSet.add(id);
      ordered.push(id);
    }
  }
  return ordered;
}

function clampFrac(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(1, value));
}

function normalizeDomain(
  domain: readonly [number, number] | null,
): readonly [number, number] | null {
  if (!domain) return null;
  const [min, max] = domain;
  if (!Number.isFinite(min) || !Number.isFinite(max) || min === max) return null;
  return min < max ? [min, max] : [max, min];
}

function domainsEqual(
  left: readonly [number, number] | null,
  right: readonly [number, number] | null,
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  return left[0] === right[0] && left[1] === right[1];
}

function stringArraysEqual(left: readonly string[], right: readonly string[]): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

function numberArraysEqual(left: readonly number[], right: readonly number[]): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

function sparklinesEqual(
  left: Readonly<Record<string, readonly number[]>>,
  right: Readonly<Record<string, readonly number[]>>,
): boolean {
  if (left === right) return true;
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  for (const key of leftKeys) {
    const a = left[key];
    const b = right[key];
    if (!a || !b || !numberArraysEqual(a, b)) return false;
  }
  return true;
}

function recentRowsEqual(
  left: readonly LiveChartRecentRow[],
  right: readonly LiveChartRecentRow[],
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const a = left[i]!;
    const b = right[i]!;
    if (a.step !== b.step || a.tSI !== b.tSI) return false;
    const aKeys = Object.keys(a.values);
    const bKeys = Object.keys(b.values);
    if (aKeys.length !== bKeys.length) return false;
    for (const k of aKeys) {
      if (a.values[k] !== b.values[k]) return false;
    }
  }
  return true;
}

function xAxisOptionsEqual(
  left: readonly LiveChartXAxisOption[],
  right: readonly LiveChartXAxisOption[],
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i]!.id !== right[i]!.id || left[i]!.label !== right[i]!.label) return false;
  }
  return true;
}

function publishedSnapshotsEqual(
  left: LiveChartsPublishedSnapshot,
  right: LiveChartsPublishedSnapshot,
): boolean {
  if (left === right) return true;
  if (
    left.mounted !== right.mounted ||
    left.descriptorId !== right.descriptorId ||
    left.xAxisId !== right.xAxisId ||
    left.isFollowing !== right.isFollowing ||
    left.pausedNewCount !== right.pausedNewCount ||
    left.totalRows !== right.totalRows ||
    left.tableId !== right.tableId ||
    left.tableRevision !== right.tableRevision ||
    left.decimation !== right.decimation ||
    left.tMaxSI !== right.tMaxSI ||
    left.rangeMode !== right.rangeMode ||
    (left.onXAxisChange === null) !== (right.onXAxisChange === null) ||
    (left.onRangeChange === null) !== (right.onRangeChange === null) ||
    (left.onExport === null) !== (right.onExport === null) ||
    (left.onFit === null) !== (right.onFit === null) ||
    (left.onToggleFollow === null) !== (right.onToggleFollow === null) ||
    (left.onSendWindowToFft === null) !== (right.onSendWindowToFft === null) ||
    !stringArraysEqual(left.selectedSeriesIds, right.selectedSeriesIds) ||
    !xAxisOptionsEqual(left.xAxisOptions, right.xAxisOptions) ||
    !sparklinesEqual(left.sparklinesBySeriesId, right.sparklinesBySeriesId) ||
    !recentRowsEqual(left.recentRows, right.recentRows) ||
    left.items.length !== right.items.length ||
    left.stages.length !== right.stages.length
  ) {
    return false;
  }
  for (let i = 0; i < left.items.length; i += 1) {
    const a = left.items[i]!;
    const b = right.items[i]!;
    if (
      a.id !== b.id ||
      a.latestValue !== b.latestValue ||
      a.unit !== b.unit ||
      a.colorName !== b.colorName
    ) {
      return false;
    }
  }
  for (let i = 0; i < left.stages.length; i += 1) {
    const a = left.stages[i]!;
    const b = right.stages[i]!;
    if (
      a.id !== b.id ||
      a.label !== b.label ||
      a.status !== b.status ||
      a.xStart !== b.xStart ||
      a.xEnd !== b.xEnd
    ) {
      return false;
    }
  }
  return true;
}

export const liveChartsUiStore = new LiveChartsUiStore();

export function useLiveChartsUiSelector<T>(
  selector: (state: LiveChartsUiState) => T,
): T {
  return useSyncExternalStore(
    liveChartsUiStore.subscribe,
    () => selector(liveChartsUiStore.getSnapshot()),
    () => selector(liveChartsUiStore.getServerSnapshot()),
  );
}

export function useLiveChartPaneMeasurement(): LiveChartPaneMeasurement | null {
  return useSyncExternalStore(liveChartsUiStore.subscribe, liveChartsUiStore.getPaneMeasurement, () => null);
}

export function useLiveChartsPublishedSnapshot(): LiveChartsPublishedSnapshot {
  return useSyncExternalStore(
    liveChartsPublishedStore.subscribe,
    liveChartsPublishedStore.getSnapshot,
    liveChartsPublishedStore.getServerSnapshot,
  );
}

export function resetLiveChartsUiStoreForTests(): void {
  liveChartsUiStore.reset();
}

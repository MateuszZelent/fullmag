"use client";

import { useSyncExternalStore } from "react";

import type { ChartLegendItem } from "@/shared/analysis-charts/ChartLegend";

export type LiveChartsViewTab =
  | "overview"
  | "magnetization"
  | "energy"
  | "convergence"
  | "custom"
  | "hysteresis"
  | "fmr";

export type LiveChartsLayoutMode = "hero" | "stack" | "grid";

export type LiveChartPaneKey =
  | "mag"
  | "energy"
  | "conv"
  | "dt"
  | "hysteresis"
  | "fmr";

export interface LiveChartPaneUiState {
  twinY: boolean;
  rightSeriesIds: readonly string[];
  yScale: "linear" | "log";
  y1Auto: boolean;
  y1Domain: readonly [number, number] | null;
  y2Auto: boolean;
  y2Domain: readonly [number, number] | null;
  displayUnitOverride: string | null;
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
}

export interface LiveChartsUiState {
  viewTab: LiveChartsViewTab;
  layoutMode: LiveChartsLayoutMode;
  focusedPaneId: LiveChartPaneKey | null;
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
}

export const LIVE_CHARTS_QUICK_CHART_PREFIX = "live-charts:";

function createInitialPanes(): Record<LiveChartPaneKey, LiveChartPaneUiState> {
  return {
    mag: {
      twinY: false,
      rightSeriesIds: ["mx", "my"],
      yScale: "linear",
      y1Auto: true,
      y1Domain: null,
      y2Auto: true,
      y2Domain: null,
      displayUnitOverride: null,
    },
    energy: {
      twinY: false,
      rightSeriesIds: ["e_total", "total"],
      yScale: "linear",
      y1Auto: true,
      y1Domain: null,
      y2Auto: true,
      y2Domain: null,
      displayUnitOverride: null,
    },
    conv: {
      twinY: false,
      rightSeriesIds: [],
      yScale: "log",
      y1Auto: true,
      y1Domain: null,
      y2Auto: true,
      y2Domain: null,
      displayUnitOverride: null,
    },
    dt: {
      twinY: false,
      rightSeriesIds: [],
      yScale: "linear",
      y1Auto: true,
      y1Domain: null,
      y2Auto: true,
      y2Domain: null,
      displayUnitOverride: null,
    },
    hysteresis: {
      twinY: false,
      rightSeriesIds: [],
      yScale: "linear",
      y1Auto: true,
      y1Domain: null,
      y2Auto: true,
      y2Domain: null,
      displayUnitOverride: null,
    },
    fmr: {
      twinY: false,
      rightSeriesIds: [],
      yScale: "linear",
      y1Auto: true,
      y1Domain: null,
      y2Auto: true,
      y2Domain: null,
      displayUnitOverride: null,
    },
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
};

function createInitialState(): LiveChartsUiState {
  return {
    viewTab: "overview",
    layoutMode: "hero",
    focusedPaneId: null,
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
  };
}

const SERVER_SNAPSHOT: LiveChartsUiState = createInitialState();

type StoreListener = () => void;

/**
 * Dedicated store for LiveChartsModule -> LiveChartSignalBrowser metadata publishing.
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

  getSnapshot = (): LiveChartsUiState => this.state;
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
    if (this.state.viewTab === viewTab && this.state.focusedPaneId === null) return;
    this.commit({ ...this.state, viewTab, focusedPaneId: null });
  }

  setLayoutMode(layoutMode: LiveChartsLayoutMode): void {
    this.commit({
      ...this.state,
      layoutMode,
      focusedPaneId: null,
      viewTab: this.state.viewTab === "overview" ? this.state.viewTab : "overview",
    });
  }

  toggleFocusedPane(paneKey: LiveChartPaneKey): void {
    const next = this.state.focusedPaneId === paneKey ? null : paneKey;
    this.commit({ ...this.state, focusedPaneId: next });
  }

  toggleDeltaEnabled(): void {
    this.commit({ ...this.state, deltaEnabled: !this.state.deltaEnabled });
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
    const current = this.state.panes[paneKey];
    const patch = updater(current);
    const nextPane: LiveChartPaneUiState = {
      ...current,
      ...patch,
      y1Domain:
        patch.y1Domain !== undefined ? normalizeDomain(patch.y1Domain) : current.y1Domain,
      y2Domain:
        patch.y2Domain !== undefined ? normalizeDomain(patch.y2Domain) : current.y2Domain,
    };
    this.commit({
      ...this.state,
      panes: { ...this.state.panes, [paneKey]: nextPane },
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
    this.commit({
      ...this.state,
      stageFilterId: "all",
      xDomain: null,
      panes: resetPanes,
    });
  }

  publishSnapshot(snapshot: LiveChartsPublishedSnapshot): void {
    liveChartsPublishedStore.publish(snapshot);
  }

  clearPublished(): void {
    liveChartsPublishedStore.clear();
  }

  reset(): void {
    this.commit(createInitialState());
    liveChartsPublishedStore.clear();
  }

  private commit(next: LiveChartsUiState): void {
    this.state = next;
    for (const listener of this.listeners) listener();
  }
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
    !stringArraysEqual(left.selectedSeriesIds, right.selectedSeriesIds) ||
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

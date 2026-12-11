"use client";

import { useEffect, useMemo, useRef, useState, type CSSProperties, type DragEvent } from "react";
import {
  ChevronRight,
  Columns2,
  Copy,
  Database,
  Eye,
  EyeOff,
  Flag,
  GripVertical,
  LayoutGrid,
  Plus,
  Search,
  Table2,
  Trash2,
} from "lucide-react";

import type { ChartColorName } from "@/shared/analysis-charts/fullmagChartTokens";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator,
  DropdownMenuSub, DropdownMenuSubContent, DropdownMenuSubTrigger, DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import { cn } from "@/shared/utils/className";

import {
  formatLiveScientificNumber,
  isRedundantDefaultConvergenceSeries,
  liveChartPhysicsSymbol,
} from "../liveChartsPresentation";
import {
  getPaneUiState,
  isBuiltinLiveChartPaneKey,
  liveChartsUiStore,
  useLiveChartsPublishedSnapshot,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
  type LiveChartPaneUiState,
  type LiveChartRecentRow,
  type LiveChartSignalBrowserItem,
  type LiveChartStageTimelineItem,
  type LiveChartsStudioPreset,
  type LiveChartWindowId,
} from "../liveChartsUiStore";

import {
  canApplyLiveChartSnapPlacement,
  type LiveChartSnapGeometry,
  type LiveChartSnapPlacement,
} from "./liveChartsSnapLayout";
import { findLiveChartSnapStage, readLiveChartSnapGeometry } from "./liveChartsSnapStage";

export interface LiveChartsDataExplorerProps {
  className?: string;
}

type CategoryFilterId = "all" | "active" | "Magnetization" | "Energies" | "Solver";

const SIGNAL_GROUPS: readonly LiveChartSignalBrowserItem["group"][] = [
  "Magnetization",
  "Energies",
  "Convergence & Solver",
  "Other",
];

const BUILTIN_PANE_CODES: Readonly<Record<LiveChartPaneKey, string>> = {
  mag: "P1",
  energy: "P2",
  conv: "P3",
  dt: "P4",
  hysteresis: "HY",
  fmr: "FM",
};

const CHART_COLOR_CSS_VAR: Readonly<Record<ChartColorName, string>> = {
  blue: "var(--fm-chart-blue)",
  green: "var(--fm-chart-green)",
  yellow: "var(--fm-chart-yellow)",
  red: "var(--fm-chart-red)",
  mauve: "var(--fm-chart-mauve)",
  peach: "var(--fm-chart-peach)",
  teal: "var(--fm-chart-teal)",
  sky: "var(--fm-chart-sky)",
  pink: "var(--fm-chart-pink)",
  lavender: "var(--fm-chart-lavender)",
  flamingo: "var(--fm-chart-flamingo)",
  rosewater: "var(--fm-chart-rosewater)",
};

function resolveChartColorVar(colorName: string): string {
  return (
    CHART_COLOR_CSS_VAR[colorName as ChartColorName] ?? "var(--fm-chart-blue)"
  );
}

const PRIORITY_ENTRY_COLUMNS: readonly string[] = [
  "mz",
  "e_total",
  "total",
  "max_torque_apm",
  "max_torque",
  "mx",
  "my",
  "dt",
];

// The two half-screen placements already have buttons in this panel.
const WINDOW_PLACEMENTS = [
  ["fullscreen", "Full screen"],
  ["hero-top", "Full width at top"], ["hero-bottom", "Full width at bottom"],
  ["corner-tl", "Top left"], ["corner-tr", "Top right"],
  ["corner-bl", "Bottom left"], ["corner-br", "Bottom right"],
] as const;

const RELATIVE_WINDOW_PLACEMENTS = [
  ["card-left", "Place to the left"], ["card-right", "Place to the right"],
  ["card-top", "Place above"], ["card-bottom", "Place below"],
  ["card-swap", "Swap positions"],
] as const;

const WORKSPACE_PRESETS: readonly {
  readonly id: LiveChartsStudioPreset;
  readonly label: string;
  readonly description: string;
}[] = [
  {
    id: "hero",
    label: "Hero 1+2",
    description: "Wide Magnetization hero above Energies & Convergence",
  },
  {
    id: "phase",
    label: "X-Y Phase",
    description: "Parametric X-Y trajectory alongside baseline Δ Energy",
  },
  {
    id: "all4",
    label: "All 2×2",
    description: "All 4 diagnostic windows including Adaptive Step Δt",
  },
];

const INTEGER_FORMATTER = new Intl.NumberFormat("en-US", {
  maximumFractionDigits: 0,
});

function formatIntegerCount(value: number): string {
  return INTEGER_FORMATTER.format(Math.round(value));
}

function formatRowsLabel(totalRows: number | null): string {
  if (totalRows === null || !Number.isFinite(totalRows)) return "— rows";
  return `${formatIntegerCount(totalRows)} rows`;
}

function formatDecimationPill(decimation: string | null): string {
  if (!decimation) return "—";
  if (decimation === "none") return "Raw";
  if (decimation === "minmax_lttb") return "MinMax LTTB";
  return decimation;
}

function formatCompactCellNumber(value: number | undefined): string {
  if (value === undefined || !Number.isFinite(value)) return "—";
  if (value === 0) return "0";
  const abs = Math.abs(value);
  const sign = value < 0 ? "−" : "";
  if (abs >= 1e4 || abs < 1e-2) {
    return `${sign}${abs.toExponential(2)}`;
  }
  return `${sign}${Number(abs.toPrecision(3)).toString()}`;
}

function paneCodeForWindowId(id: LiveChartWindowId): string {
  if (isBuiltinLiveChartPaneKey(id)) {
    return BUILTIN_PANE_CODES[id];
  }
  const suffix = id.replace(/^custom:/, "");
  return suffix ? suffix.toUpperCase() : "PX";
}

function paneTitleForWindowId(
  id: LiveChartWindowId,
  paneUi: LiveChartPaneUiState,
): string {
  const trimmed = paneUi.title?.trim();
  if (trimmed) return trimmed;
  return isBuiltinLiveChartPaneKey(id) ? id : "Custom Chart";
}

function paneMatchesSeriesId(
  list: readonly string[] | undefined,
  item: LiveChartSignalBrowserItem,
): boolean {
  if (!list || list.length === 0) return false;
  return list.includes(item.id) || list.includes(item.columnKey);
}

function paneContainsItem(
  item: LiveChartSignalBrowserItem,
  paneId: LiveChartWindowId,
  paneUi: LiveChartPaneUiState,
  allItems: readonly LiveChartSignalBrowserItem[],
): boolean {
  if (isBuiltinLiveChartPaneKey(paneId)) {
    if (paneMatchesSeriesId(paneUi.customSeriesIds, item)) return true;
    if (item.paneKey !== paneId) return false;
    if (paneId === "conv" && isRedundantDefaultConvergenceSeries(item, allItems)) {
      return false;
    }
    return true;
  }
  if (paneUi.customSeriesIds !== undefined) {
    return paneMatchesSeriesId(paneUi.customSeriesIds, item);
  }
  return paneUi.sourcePaneKey !== undefined && item.paneKey === paneUi.sourcePaneKey;
}

function isItemActiveOnPane(
  item: LiveChartSignalBrowserItem,
  paneId: LiveChartWindowId,
  paneUi: LiveChartPaneUiState,
  hiddenSet: ReadonlySet<string>,
  allItems: readonly LiveChartSignalBrowserItem[],
): boolean {
  if (hiddenSet.has(item.id)) return false;
  return paneContainsItem(item, paneId, paneUi, allItems);
}

function SignalSymbol({
  columnKey,
  fallback,
}: {
  columnKey: string;
  fallback: string;
}) {
  const sym = liveChartPhysicsSymbol(columnKey);
  if (sym.plain === fallback && !sym.sub && !sym.prefix && !sym.suffix) {
    return <span>{fallback}</span>;
  }
  return (
    <span className="fm-live-charts__sym" title={fallback}>
      {sym.prefix ?? ""}
      {sym.base}
      {sym.sub ? <sub>{sym.sub}</sub> : null}
      {sym.suffix ?? ""}
    </span>
  );
}

function SparklineSvg({
  seriesId,
  values,
  colorName,
}: {
  seriesId: string;
  values: readonly number[] | undefined;
  colorName: string;
}) {
  const width = 44;
  const height = 16;
  const stroke = resolveChartColorVar(colorName);

  const polylinePoints = useMemo(() => {
    if (!values || values.length < 2) return null;
    let min = Number.POSITIVE_INFINITY;
    let max = Number.NEGATIVE_INFINITY;
    let finiteCount = 0;
    for (let i = 0; i < values.length; i += 1) {
      const v = values[i]!;
      if (!Number.isFinite(v)) continue;
      finiteCount += 1;
      if (v < min) min = v;
      if (v > max) max = v;
    }
    if (finiteCount < 2 || !Number.isFinite(min) || !Number.isFinite(max)) {
      return null;
    }
    const span = max - min;
    const padY = 2;
    const usableH = height - padY * 2;
    const denom = values.length - 1;
    const coords: string[] = [];
    for (let i = 0; i < values.length; i += 1) {
      const v = values[i]!;
      if (!Number.isFinite(v)) continue;
      const x = ((i / denom) * width).toFixed(1);
      const norm = span > 0 ? (v - min) / span : 0.5;
      const y = (height - padY - norm * usableH).toFixed(1);
      coords.push(`${x},${y}`);
    }
    return coords.join(" ");
  }, [values]);

  if (!polylinePoints) {
    return (
      <svg
        aria-hidden="true"
        className="fm-lc-explorer__spark shrink-0 opacity-40"
        height={height}
        viewBox={`0 0 ${width} ${height}`}
        width={width}
      >
        <line
          stroke="var(--fm-border-strong)"
          strokeDasharray="2 2"
          strokeWidth={1}
          x1={1}
          x2={width - 1}
          y1={height / 2}
          y2={height / 2}
        />
      </svg>
    );
  }

  return (
    <svg
      aria-hidden="true"
      className="fm-lc-explorer__spark shrink-0"
      data-sparkline-series={seriesId}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      width={width}
    >
      <polyline
        fill="none"
        points={polylinePoints}
        stroke={stroke}
        strokeLinecap="round"
        strokeLinejoin="round"
        strokeWidth={1.5}
      />
    </svg>
  );
}

function buildEntryColumns(
  recentRows: readonly LiveChartRecentRow[],
  maxColumns: number,
): readonly string[] {
  const discovered: string[] = [];
  const seen = new Set<string>();
  for (let i = 0; i < recentRows.length; i += 1) {
    const keys = Object.keys(recentRows[i]!.values);
    for (let k = 0; k < keys.length; k += 1) {
      const key = keys[k]!;
      if (!seen.has(key)) {
        seen.add(key);
        discovered.push(key);
      }
    }
  }
  const ordered: string[] = [];
  const used = new Set<string>();
  for (const preferred of PRIORITY_ENTRY_COLUMNS) {
    const match = discovered.find((key) => key.toLowerCase() === preferred);
    if (match && !used.has(match)) {
      used.add(match);
      ordered.push(match);
    }
  }
  for (const key of discovered) {
    if (!used.has(key)) {
      used.add(key);
      ordered.push(key);
    }
  }
  return maxColumns > 0 ? ordered.slice(0, maxColumns) : ordered;
}

function buildRecentRowsTsv(
  rows: readonly LiveChartRecentRow[],
  columns: readonly string[],
): string {
  const header = ["step", "t_s", ...columns].join("\t");
  const lines = rows.map((row) => {
    const stepCell = row.step !== null && Number.isFinite(row.step) ? String(row.step) : "";
    const tCell = row.tSI !== null && Number.isFinite(row.tSI) ? String(row.tSI) : "";
    const valueCells = columns.map((col) => {
      const v = row.values[col];
      return typeof v === "number" && Number.isFinite(v) ? String(v) : "";
    });
    return [stepCell, tCell, ...valueCells].join("\t");
  });
  return [header, ...lines].join("\n");
}

function WindowArrangementMenu({ paneId, title }: { paneId: LiveChartWindowId; title: string }) {
  const arrangeTrigger = useRef<HTMLButtonElement>(null);
  const [arrangeStage, setArrangeStage] = useState<HTMLElement | null>(null);
  const [snapGeometry, setSnapGeometry] = useState<LiveChartSnapGeometry | null>(null);
  const arrangeState = useLiveChartsUiSelector((state) => arrangeStage ? state : null);
  const changeArrangeOpen = (open: boolean) => {
    const stage = open ? findLiveChartSnapStage(arrangeTrigger.current) : null;
    setArrangeStage(stage);
    setSnapGeometry(readLiveChartSnapGeometry(stage));
  };
  useEffect(() => {
    if (!arrangeStage) return;
    const update = () => setSnapGeometry(readLiveChartSnapGeometry(arrangeStage));
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(update);
    resize?.observe(arrangeStage);
    const windows = new MutationObserver(update);
    windows.observe(arrangeStage, { attributes: true, attributeFilter: ["data-snap-windows"] });
    return () => { resize?.disconnect(); windows.disconnect(); };
  }, [arrangeStage]);

  const allowed = (placement: LiveChartSnapPlacement) =>
    !!arrangeState && canApplyLiveChartSnapPlacement(arrangeState, paneId, placement, snapGeometry);
  const placementItem = (placement: LiveChartSnapPlacement, label: string) => (
    <DropdownMenuItem
      key={placement.kind}
      disabled={!allowed(placement)}
      onSelect={() => {
        const geometry = readLiveChartSnapGeometry(findLiveChartSnapStage(arrangeTrigger.current));
        if (canApplyLiveChartSnapPlacement(liveChartsUiStore.getSnapshot(), paneId, placement, geometry)) {
          liveChartsUiStore.applySnapCommit(paneId, placement);
        }
      }}
    >
      {label}
    </DropdownMenuItem>
  );

  const targets = arrangeState
    ? arrangeState.visiblePaneIds.filter((id) => id !== paneId).map((id) => ({
        id, title: paneTitleForWindowId(id, getPaneUiState(arrangeState, id)),
      }))
    : [];
  return (
    <DropdownMenu onOpenChange={changeArrangeOpen}>
      <DropdownMenuTrigger asChild>
        <button
          ref={arrangeTrigger}
          className="fm-lc-explorer__tile-btn rounded-[var(--fm-radius-section)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-2.5 py-2 text-xs font-medium text-[var(--fm-text-secondary)]"
          type="button"
        >
          Arrange {title}
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start">
        {WINDOW_PLACEMENTS.map(([kind, label]) => placementItem({ kind }, label))}
        {targets.length > 0 ? <DropdownMenuSeparator /> : null}
        {targets.map(({ id: targetId, title: targetTitle }) => (
          <DropdownMenuSub key={targetId}>
            <DropdownMenuSubTrigger disabled={!allowed({ kind: "card-swap", targetId })}>
              Relative to {targetTitle}
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent>
              {RELATIVE_WINDOW_PLACEMENTS.map(([kind, label]) => placementItem({ kind, targetId }, label))}
            </DropdownMenuSubContent>
          </DropdownMenuSub>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * LiveChartsDataExplorer — Dedicated left-drawer panel for Live Charts Studio.
 * Switches cleanly between:
 * - `explorer`: Telemetry card, searchable/filterable draggable channels with 44×16 SVG sparklines, and clickable Study Stages
 * - `windows`: Window visibility, 1×1 / 2×1 span, custom window management, macOS-style split tiling, and workspace presets
 * - `entries`: Compact tabular-nums log of up to 24 samples from the displayed window with TSV clipboard export
 */
export function LiveChartsDataExplorer({ className }: LiveChartsDataExplorerProps) {
  const published = useLiveChartsPublishedSnapshot();
  const leftTab = useLiveChartsUiSelector((state) => state.leftTab);
  const selectedPaneId = useLiveChartsUiSelector((state) => state.selectedPaneId);
  const paneOrder = useLiveChartsUiSelector((state) => state.paneOrder);
  const visiblePaneIds = useLiveChartsUiSelector((state) => state.visiblePaneIds);
  const paneSpans = useLiveChartsUiSelector((state) => state.paneSpans);
  const layoutMode = useLiveChartsUiSelector((state) => state.layoutMode);
  const stageFilterId = useLiveChartsUiSelector((state) => state.stageFilterId);
  const hoveredSeriesId = useLiveChartsUiSelector((state) => state.hoveredSeriesId);
  const overviewHiddenSeriesIds = useLiveChartsUiSelector(
    (state) => state.overviewHiddenSeriesIds,
  );
  const panes = useLiveChartsUiSelector((state) => state.panes);
  const customPanes = useLiveChartsUiSelector((state) => state.customPanes);
  const draggingChannelId = useLiveChartsUiSelector(
    (state) => state.draggingChannelId,
  );

  const [search, setSearch] = useState("");
  const [category, setCategory] = useState<CategoryFilterId>("all");
  const [copyStatus, setCopyStatus] = useState<string>("");

  const hiddenSet = useMemo(
    () => new Set(overviewHiddenSeriesIds),
    [overviewHiddenSeriesIds],
  );
  const visiblePaneSet = useMemo(() => new Set(visiblePaneIds), [visiblePaneIds]);

  const activePaneUi = useMemo(
    () =>
      isBuiltinLiveChartPaneKey(selectedPaneId)
        ? panes[selectedPaneId]
        : (customPanes[selectedPaneId] ??
            getPaneUiState(liveChartsUiStore.getServerSnapshot(), selectedPaneId)),
    [customPanes, panes, selectedPaneId],
  );
  const activePaneRightSeriesSet = useMemo(
    () => new Set(activePaneUi.rightSeriesIds),
    [activePaneUi.rightSeriesIds],
  );
  const activePaneCode = paneCodeForWindowId(selectedPaneId);
  const activePaneTitle = paneTitleForWindowId(selectedPaneId, activePaneUi);

  const activePaneItems = useMemo(
    () =>
      published.items.filter((item) =>
        isItemActiveOnPane(item, selectedPaneId, activePaneUi, hiddenSet, published.items),
      ),
    [activePaneUi, hiddenSet, published.items, selectedPaneId],
  );
  const activePaneItemIdSet = useMemo(
    () => new Set(activePaneItems.map((item) => item.id)),
    [activePaneItems],
  );
  const plottedPaneCodeByItemId = useMemo(() => {
    const map = new Map<string, string>();
    for (const paneId of paneOrder) {
      if (!visiblePaneSet.has(paneId)) continue;
      const paneState = isBuiltinLiveChartPaneKey(paneId)
        ? panes[paneId]
        : customPanes[paneId];
      if (!paneState) continue;
      const code = paneCodeForWindowId(paneId);
      for (const item of published.items) {
        if (map.has(item.id)) continue;
        if (isItemActiveOnPane(item, paneId, paneState, hiddenSet, published.items)) {
          map.set(item.id, code);
        }
      }
    }
    return map;
  }, [customPanes, hiddenSet, paneOrder, panes, published.items, visiblePaneSet]);

  const query = search.trim().toLocaleLowerCase();
  const filteredItems = useMemo(() => {
    return published.items.filter((item) => {
      if (category === "active" && !activePaneItemIdSet.has(item.id)) return false;
      if (category === "Magnetization" && item.group !== "Magnetization") return false;
      if (category === "Energies" && item.group !== "Energies") return false;
      if (category === "Solver" && item.group !== "Convergence & Solver") return false;
      if (query) {
        const sym = liveChartPhysicsSymbol(item.columnKey);
        const haystack = `${item.label} ${item.columnKey} ${sym.plain} ${item.unit} ${item.group} ${item.id}`.toLocaleLowerCase();
        if (!haystack.includes(query)) return false;
      }
      return true;
    });
  }, [activePaneItemIdSet, category, published.items, query]);

  const groupedItems = useMemo(() => {
    return SIGNAL_GROUPS.map((group) => ({
      group,
      entries: filteredItems.filter((item) => item.group === group),
    })).filter((section) => section.entries.length > 0);
  }, [filteredItems]);

  const handleToggleChannelOnActivePane = (item: LiveChartSignalBrowserItem) => {
    const isCurrentlyOn = activePaneItemIdSet.has(item.id);
    if (isCurrentlyOn) {
      if (!isBuiltinLiveChartPaneKey(selectedPaneId)) {
        liveChartsUiStore.removeCustomPaneSeries(selectedPaneId, item.id, item.columnKey);
        return;
      }

      if (item.paneKey !== selectedPaneId) {
        liveChartsUiStore.updatePaneById(selectedPaneId, (current) => ({
          customSeriesIds: (current.customSeriesIds ?? []).filter(
            (id) => id !== item.id && id !== item.columnKey,
          ),
          rightSeriesIds: current.rightSeriesIds.filter(
            (id) => id !== item.id && id !== item.columnKey,
          ),
        }));
        return;
      }

      liveChartsUiStore.toggleOverviewSeries(item.id);
      if (published.onSeriesChange) {
        published.onSeriesChange(
          published.selectedSeriesIds.filter((id) => id !== item.id),
        );
      }
      return;
    }

    const existingUnits = [
      ...new Set(
        activePaneItems
          .filter((entry) => entry.id !== item.id && entry.unit.length > 0)
          .map((entry) => entry.unit),
      ),
    ];
    liveChartsUiStore.dropChannelOnPane(
      selectedPaneId,
      item.id,
      item.unit,
      existingUnits,
      "y1",
    );
    if (
      published.onSeriesChange &&
      !published.selectedSeriesIds.includes(item.id)
    ) {
      published.onSeriesChange([...published.selectedSeriesIds, item.id]);
    }
  };

  const handleChannelDragStart = (
    event: DragEvent<HTMLDivElement>,
    item: LiveChartSignalBrowserItem,
  ) => {
    if (event.dataTransfer) {
      event.dataTransfer.setData("text/plain", item.id);
      event.dataTransfer.effectAllowed = "copy";
    }
    liveChartsUiStore.setDraggingChannelId(item.id);
  };

  const handleChannelDragEnd = () => {
    liveChartsUiStore.setDraggingChannelId(null);
  };

  const handleStageClick = (stage: LiveChartStageTimelineItem | null) => {
    if (!stage || stageFilterId === stage.id) {
      liveChartsUiStore.setStageFilterId("all");
      published.onResetStageRange?.();
      return;
    }
    liveChartsUiStore.setStageFilterId(stage.id);
    if (
      stage.xStart !== null &&
      stage.xEnd !== null &&
      Number.isFinite(stage.xStart) &&
      Number.isFinite(stage.xEnd) &&
      stage.xEnd > stage.xStart
    ) {
      liveChartsUiStore.setXDomain([stage.xStart, stage.xEnd]);
      published.onSelectStageRange?.(stage.xStart, stage.xEnd);
    }
  };

  const handleAddNewWindow = () => {
    const initialSeries = published.items[0] ? [published.items[0].id] : [];
    liveChartsUiStore.addCustomPane(initialSeries);
  };

  const tableDisplayColumns = useMemo(
    () => buildEntryColumns(published.recentRows, 2),
    [published.recentRows],
  );
  const allEntryColumns = useMemo(
    () => buildEntryColumns(published.recentRows, 0),
    [published.recentRows],
  );
  const recentRowEntries = useMemo(() => {
    const counts = new Map<string, number>();
    return published.recentRows.map((row) => {
      const baseKey =
        row.step !== null && Number.isFinite(row.step)
          ? `step:${row.step}`
          : row.tSI !== null && Number.isFinite(row.tSI)
            ? `t:${row.tSI}`
            : `vals:${Object.entries(row.values)
                .map(([k, v]) => `${k}=${v}`)
                .join(",")}`;
      const seenCount = counts.get(baseKey) ?? 0;
      counts.set(baseKey, seenCount + 1);
      const rowKey = seenCount === 0 ? baseKey : `${baseKey}:${seenCount}`;
      return { row, rowKey };
    });
  }, [published.recentRows]);
  const newestRowKey = recentRowEntries[0]?.rowKey ?? null;

  const handleCopyTsv = async () => {
    if (published.recentRows.length === 0) {
      setCopyStatus("No rows to copy");
      return;
    }
    const tsv = buildRecentRowsTsv(published.recentRows, allEntryColumns);
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(tsv);
        setCopyStatus(`Copied ${published.recentRows.length} rows (TSV)`);
      } else {
        setCopyStatus("Clipboard unavailable");
      }
    } catch {
      setCopyStatus("Copy failed");
    }
  };

  const tMaxFormatted =
    published.tMaxSI !== null && Number.isFinite(published.tMaxSI)
      ? formatLiveScientificNumber(published.tMaxSI, "s")
      : "—";

  const telemetrySurfaceStyle: CSSProperties = {
    background:
      "linear-gradient(145deg, color-mix(in srgb, var(--fm-accent) 9%, transparent), color-mix(in srgb, var(--fm-bg-surface) 76%, transparent))",
    borderColor: "color-mix(in srgb, var(--fm-accent) 26%, var(--fm-border-subtle))",
  };

  if (leftTab === "windows") {
    return (
      <aside
        aria-label="Live Charts windows and layout"
        className={cn(
          "fm-lc-explorer flex h-full min-h-0 min-w-0 flex-col overflow-hidden text-[var(--fm-text-primary)]",
          className,
        )}
        data-left-tab="windows"
        data-slot="live-charts-data-explorer"
      >
        <header className="fm-lc-explorer__header flex flex-none items-center gap-2 border-b border-[var(--fm-border-subtle)] px-3 py-2.5">
          <LayoutGrid
            aria-hidden="true"
            className="shrink-0 text-[var(--fm-accent-text)]"
            size={15}
          />
          <h2 className="m-0 min-w-0 flex-1 truncate text-xs font-semibold">
            Windows &amp; Layout
          </h2>
          <button
            className="fm-lc-explorer__action-btn inline-flex items-center gap-1 rounded-[var(--fm-radius-pill)] border border-[color-mix(in_srgb,var(--fm-accent)_42%,var(--fm-border-default))] bg-[var(--fm-raised-bg)] px-2.5 py-1 text-xs font-medium text-[var(--fm-text-primary)] shadow-[var(--fm-elevation-sm)] cursor-pointer"
            data-action="add-window"
            type="button"
            onClick={handleAddNewWindow}
          >
            <Plus aria-hidden="true" data-icon="inline-start" size={12} />
            <span>New Window</span>
          </button>
        </header>

        <div className="fm-lc-explorer__scroll flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto overscroll-contain px-2.5 py-2.5">
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between px-1 text-[11px] font-medium text-[var(--fm-text-muted)]">
              <span>Chart windows</span>
              <span className="tabular-nums">
                {visiblePaneIds.length}/{paneOrder.length} visible
              </span>
            </div>
            {paneOrder.map((paneId) => {
              const paneUi = isBuiltinLiveChartPaneKey(paneId)
                ? panes[paneId]
                : customPanes[paneId];
              if (!paneUi) return null;
              const isVisible = visiblePaneSet.has(paneId);
              const isSelected = selectedPaneId === paneId;
              const isCustom = !isBuiltinLiveChartPaneKey(paneId);
              const span: 1 | 2 = paneSpans[paneId] ?? 1;
              const code = paneCodeForWindowId(paneId);
              const title = paneTitleForWindowId(paneId, paneUi);
              const seriesCount = published.items.filter((item) =>
                isItemActiveOnPane(item, paneId, paneUi, hiddenSet, published.items),
              ).length;

              return (
                <div
                  className={cn(
                    "fm-lc-explorer__win-row flex items-center gap-2 rounded-[var(--fm-radius-section)] border px-2 py-2",
                    isSelected
                      ? "border-[color-mix(in_srgb,var(--fm-accent)_48%,var(--fm-border-default))] bg-[var(--fm-raised-bg)] shadow-[var(--fm-elevation-sm)]"
                      : "border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)]",
                  )}
                  data-pane-id={paneId}
                  data-selected={isSelected ? "true" : "false"}
                  data-visible={isVisible ? "true" : "false"}
                  key={paneId}
                >
                  <button
                    aria-label={isVisible ? `Hide ${title} window` : `Show ${title} window`}
                    aria-pressed={isVisible}
                    className={cn(
                      "grid h-7 w-7 shrink-0 place-items-center rounded-[var(--fm-radius-field)] border cursor-pointer",
                      isVisible
                        ? "border-[color-mix(in_srgb,var(--fm-accent)_38%,transparent)] bg-[color-mix(in_srgb,var(--fm-accent)_14%,transparent)] text-[var(--fm-accent-text)]"
                        : "border-transparent bg-transparent text-[var(--fm-text-muted)] opacity-60",
                    )}
                    data-action="toggle-visibility"
                    title={isVisible ? `Hide ${title}` : `Show ${title}`}
                    type="button"
                    onClick={() => liveChartsUiStore.togglePaneVisible(paneId)}
                  >
                    {isVisible ? (
                      <Eye aria-hidden="true" data-icon="inline-start" size={14} />
                    ) : (
                      <EyeOff aria-hidden="true" data-icon="inline-start" size={14} />
                    )}
                  </button>

                  <button
                    aria-pressed={isSelected}
                    className="min-w-0 flex-1 border-0 bg-transparent p-0 text-left cursor-pointer"
                    data-action="select-pane"
                    type="button"
                    onClick={() => liveChartsUiStore.selectPane(paneId)}
                  >
                    <div className="flex items-center gap-1.5 min-w-0">
                      <span className="font-mono text-[11px] font-semibold text-[var(--fm-accent-text)]">
                        {code}
                      </span>
                      <span
                        className={cn(
                          "truncate text-xs font-medium text-[var(--fm-text-primary)]",
                          !isVisible && "line-through opacity-60",
                        )}
                      >
                        {title}
                      </span>
                    </div>
                    <div className="truncate text-[11px] text-[var(--fm-text-muted)] tabular-nums">
                      {seriesCount} series · {span === 2 ? "2×1 Hero" : "1×1"}
                      {paneUi.twinY ? " · Twin Y" : ""}
                      {paneUi.twinX ? " · Twin X" : ""}
                      {paneUi.xAxisMode === "param" ? " · X-Y" : ""}
                    </div>
                  </button>

                  <button
                    aria-label={`Toggle width span for ${title}`}
                    aria-pressed={span === 2}
                    className="shrink-0 rounded-[var(--fm-radius-segment)] border border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)] px-1.5 py-1 text-[11px] font-medium text-[var(--fm-text-secondary)] tabular-nums cursor-pointer"
                    data-action="toggle-span"
                    title={span === 2 ? "Switch to 1×1 column span" : "Switch to 2×1 Hero span"}
                    type="button"
                    onClick={() => liveChartsUiStore.setPaneSpan(paneId, span === 2 ? 1 : 2)}
                  >
                    {span === 2 ? "2×1" : "1×1"}
                  </button>

                  {isCustom ? (
                    <button
                      aria-label={`Delete ${title} window`}
                      className="grid h-7 w-7 shrink-0 place-items-center rounded-[var(--fm-radius-segment)] border border-transparent bg-transparent text-[var(--fm-text-muted)] hover:text-[var(--fm-danger-text)] cursor-pointer"
                      data-action="delete-pane"
                      title={`Delete ${title}`}
                      type="button"
                      onClick={() => liveChartsUiStore.removeCustomPane(paneId)}
                    >
                      <Trash2 aria-hidden="true" data-icon="inline-start" size={13} />
                    </button>
                  ) : null}
                </div>
              );
            })}
          </div>

          <div className="flex flex-col gap-1.5">
            <div className="px-1 text-[11px] font-medium text-[var(--fm-text-muted)]">
              Quick split tiling
            </div>
            <div className="grid grid-cols-2 gap-1.5" role="group" aria-label="Quick split tiling">
              <button
                aria-pressed={layoutMode === "split-left"}
                className={cn(
                  "fm-lc-explorer__tile-btn inline-flex items-center justify-center gap-1.5 rounded-[var(--fm-radius-section)] border px-2.5 py-2 text-xs font-medium cursor-pointer",
                  layoutMode === "split-left"
                    ? "border-[color-mix(in_srgb,var(--fm-accent)_48%,var(--fm-border-default))] bg-[var(--fm-raised-bg)] text-[var(--fm-text-primary)] shadow-[var(--fm-elevation-sm)]"
                    : "border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] text-[var(--fm-text-secondary)]",
                )}
                data-split-action="left"
                type="button"
                onClick={() => liveChartsUiStore.setSplitLayout("left")}
              >
                <Columns2 aria-hidden="true" data-icon="inline-start" size={13} />
                <span>Split Left 50%</span>
              </button>
              <button
                aria-pressed={layoutMode === "split-right"}
                className={cn(
                  "fm-lc-explorer__tile-btn inline-flex items-center justify-center gap-1.5 rounded-[var(--fm-radius-section)] border px-2.5 py-2 text-xs font-medium cursor-pointer",
                  layoutMode === "split-right"
                    ? "border-[color-mix(in_srgb,var(--fm-accent)_48%,var(--fm-border-default))] bg-[var(--fm-raised-bg)] text-[var(--fm-text-primary)] shadow-[var(--fm-elevation-sm)]"
                    : "border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] text-[var(--fm-text-secondary)]",
                )}
                data-split-action="right"
                type="button"
                onClick={() => liveChartsUiStore.setSplitLayout("right")}
              >
                <Columns2 aria-hidden="true" data-icon="inline-start" size={13} />
                <span>Split Right 50%</span>
              </button>
            </div>
            <WindowArrangementMenu paneId={selectedPaneId} title={activePaneTitle} />
          </div>

          <div className="flex flex-col gap-1.5">
            <div className="px-1 text-[11px] font-medium text-[var(--fm-text-muted)]">
              Workspace presets
            </div>
            <div className="flex flex-col gap-1.5" role="group" aria-label="Workspace presets">
              {WORKSPACE_PRESETS.map((preset) => (
                <button
                  className="fm-lc-explorer__preset-btn flex flex-col gap-0.5 rounded-[var(--fm-radius-section)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-3 py-2 text-left cursor-pointer hover:border-[var(--fm-border-default)] hover:bg-[var(--fm-raised-bg)]"
                  data-preset-id={preset.id}
                  key={preset.id}
                  type="button"
                  onClick={() => liveChartsUiStore.applyStudioPreset(preset.id)}
                >
                  <span className="text-xs font-semibold text-[var(--fm-text-primary)]">
                    {preset.label}
                  </span>
                  <span className="text-[11px] text-[var(--fm-text-muted)]">
                    {preset.description}
                  </span>
                </button>
              ))}
            </div>
          </div>
        </div>
      </aside>
    );
  }

  if (leftTab === "entries") {
    return (
      <aside
        aria-label="Live Charts entry log"
        className={cn(
          "fm-lc-explorer flex h-full min-h-0 min-w-0 flex-col overflow-hidden text-[var(--fm-text-primary)]",
          className,
        )}
        data-left-tab="entries"
        data-slot="live-charts-data-explorer"
      >
        <header className="fm-lc-explorer__header flex flex-none items-center gap-2 border-b border-[var(--fm-border-subtle)] px-3 py-2.5">
          <Table2
            aria-hidden="true"
            className="shrink-0 text-[var(--fm-accent-text)]"
            size={15}
          />
          <h2 className="m-0 min-w-0 flex-1 truncate text-xs font-semibold">
            Entry Log
          </h2>
          <span
            className="text-xs font-medium text-[var(--fm-text-muted)] tabular-nums"
            data-entry-total
          >
            {published.totalRows !== null
              ? formatRowsLabel(published.totalRows)
              : `${published.recentRows.length} rows`}
          </span>
        </header>

        <div className="flex flex-none items-center justify-between gap-2 px-3 py-2 text-[11px] text-[var(--fm-text-muted)]">
          <span className="tabular-nums">
            {published.recentRows.length} window samples (newest first)
          </span>
          <button
            className="fm-lc-explorer__action-btn inline-flex items-center gap-1 rounded-[var(--fm-radius-pill)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-2.5 py-1 text-[11px] font-medium text-[var(--fm-text-primary)] cursor-pointer hover:bg-[var(--fm-raised-bg)] disabled:cursor-not-allowed disabled:opacity-50"
            data-action="copy-tsv"
            disabled={published.recentRows.length === 0}
            type="button"
            onClick={() => void handleCopyTsv()}
          >
            <Copy aria-hidden="true" data-icon="inline-start" size={11} />
            <span>Copy TSV</span>
          </button>
        </div>

        <p
          aria-live="polite"
          className={cn(
            "m-0 px-3 pb-1 text-[11px] text-[var(--fm-accent-text)]",
            !copyStatus && "sr-only",
          )}
          role="status"
        >
          {copyStatus}
        </p>

        {published.recentRows.length === 0 ? (
          <div className="flex flex-1 items-center justify-center px-4 text-center text-xs text-[var(--fm-text-muted)]">
            No samples in the displayed window.
          </div>
        ) : (
          <div
            aria-label="Samples in the displayed window"
            className="fm-lc-explorer__table-wrap min-h-0 flex-1 overflow-auto overscroll-contain px-2 pb-2"
            role="region"
            tabIndex={0}
          >
            <table className="fm-lc-explorer__table w-full border-separate border-spacing-0 text-[11px] tabular-nums">
              <thead className="sticky top-0 z-10 bg-[var(--fm-bg-panel)] text-[var(--fm-text-muted)]">
                <tr>
                  <th
                    className="border-b border-[var(--fm-border-default)] px-1.5 py-1.5 text-left font-medium"
                    scope="col"
                  >
                    step
                  </th>
                  <th
                    className="border-b border-[var(--fm-border-default)] px-1.5 py-1.5 text-right font-medium"
                    scope="col"
                  >
                    t
                  </th>
                  {tableDisplayColumns.map((colKey) => (
                    <th
                      className="border-b border-[var(--fm-border-default)] px-1.5 py-1.5 text-right font-medium"
                      key={colKey}
                      scope="col"
                    >
                      <SignalSymbol columnKey={colKey} fallback={colKey} />
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {recentRowEntries.map(({ row, rowKey }) => {
                  const isNewest = rowKey === newestRowKey;
                  return (
                    <tr
                      className={cn(
                        "fm-lc-explorer__entry-row",
                        isNewest &&
                          "bg-[color-mix(in_srgb,var(--fm-accent)_10%,transparent)] font-semibold",
                      )}
                      data-newest={isNewest ? "true" : undefined}
                      key={rowKey}
                    >
                      <td className="border-b border-[var(--fm-border-subtle)] px-1.5 py-1 text-left text-[var(--fm-text-muted)]">
                        {row.step !== null && Number.isFinite(row.step)
                          ? formatIntegerCount(row.step)
                          : "—"}
                      </td>
                      <td className="border-b border-[var(--fm-border-subtle)] px-1.5 py-1 text-right text-[var(--fm-text-secondary)] whitespace-nowrap">
                        {row.tSI !== null && Number.isFinite(row.tSI)
                          ? formatLiveScientificNumber(row.tSI, "s")
                          : "—"}
                      </td>
                      {tableDisplayColumns.map((colKey) => (
                        <td
                          className="border-b border-[var(--fm-border-subtle)] px-1.5 py-1 text-right text-[var(--fm-text-primary)] whitespace-nowrap"
                          key={colKey}
                        >
                          {formatCompactCellNumber(row.values[colKey])}
                        </td>
                      ))}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </aside>
    );
  }

  // Default: leftTab === "explorer" (Data Explorer)
  const filterChips: readonly { readonly id: CategoryFilterId; readonly label: string }[] = [
    { id: "all", label: "All" },
    { id: "active", label: "On active pane" },
    { id: "Magnetization", label: "Magnetization" },
    { id: "Energies", label: "Energies" },
    { id: "Solver", label: "Solver" },
  ];

  return (
    <aside
      aria-label="Live Charts data explorer"
      className={cn(
        "fm-lc-explorer flex h-full min-h-0 min-w-0 flex-col overflow-hidden text-[var(--fm-text-primary)]",
        className,
      )}
      data-dragging-channel={draggingChannelId ?? undefined}
      data-left-tab="explorer"
      data-slot="live-charts-data-explorer"
    >
      <header className="fm-lc-explorer__header flex flex-none items-center gap-2 border-b border-[var(--fm-border-subtle)] px-3 py-2.5">
        <Database
          aria-hidden="true"
          className="shrink-0 text-[var(--fm-accent-text)]"
          size={15}
        />
        <h2 className="m-0 min-w-0 flex-1 truncate text-xs font-semibold">
          Data Explorer
        </h2>
        <span className="text-[11px] text-[var(--fm-text-muted)] tabular-nums">
          {published.items.length} ch
        </span>
      </header>

      <div className="fm-lc-explorer__scroll flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto overscroll-contain px-2.5 py-2.5">
        {/* Recording Telemetry Card */}
        <section
          aria-label="Recording telemetry"
          className="fm-lc-explorer__telemetry flex flex-col gap-2 rounded-[var(--fm-radius-section)] border p-2.5"
          style={telemetrySurfaceStyle}
        >
          <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1 text-xs">
            <span className="inline-flex min-w-0 items-center gap-1.5 font-semibold">
              <span
                aria-hidden="true"
                className={cn(
                  "fm-lc-dot",
                  !published.isFollowing && "fm-lc-dot--paused",
                )}
              />
              <span className="whitespace-nowrap">
                {published.isFollowing
                  ? "Live stream"
                  : published.pausedNewCount > 0
                    ? `Paused (+${formatIntegerCount(published.pausedNewCount)})`
                    : "Paused"}
              </span>
            </span>
            <span
              className="shrink-0 rounded-[var(--fm-radius-pill)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-2 py-0.5 font-mono text-[10px] text-[var(--fm-text-secondary)] tabular-nums"
              data-telemetry-revision
            >
              {published.tableRevision !== null
                ? `rev #${String(published.tableRevision)}`
                : "rev —"}
            </span>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1 text-[11px]">
            <span
              className="min-w-0 truncate font-mono text-[var(--fm-text-secondary)]"
              data-telemetry-table-id
              title={`table:${published.tableId}`}
            >
              {published.tableId}
            </span>
            <span
              className="shrink-0 rounded-[var(--fm-radius-pill)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-2 py-0.5 text-[10px] font-medium text-[var(--fm-text-muted)]"
              data-telemetry-decimation
            >
              {formatDecimationPill(published.decimation)}
            </span>
          </div>

          <div className="grid grid-cols-2 gap-1.5 tabular-nums">
            <div className="rounded-[var(--fm-radius-field)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-2 py-1.5">
              <div className="text-[10px] text-[var(--fm-text-muted)]">Recorded</div>
              <div
                className="text-xs font-semibold text-[var(--fm-text-primary)]"
                data-telemetry-rows
              >
                {formatRowsLabel(published.totalRows)}
              </div>
            </div>
            <div className="rounded-[var(--fm-radius-field)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-2 py-1.5">
              <div className="text-[10px] text-[var(--fm-text-muted)]">
                Window end
              </div>
              <div
                className="text-xs font-semibold text-[var(--fm-text-primary)]"
                data-telemetry-tmax
              >
                {tMaxFormatted}
              </div>
            </div>
          </div>
        </section>

        {/* Active Target Pane Hint */}
        <div
          className="flex items-center justify-between gap-2 rounded-[var(--fm-radius-field)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-2.5 py-1.5 text-[11px]"
          title="Drag any channel onto a chart pane, or click to toggle on the active target pane"
        >
          <span className="shrink-0 text-[var(--fm-text-muted)]">Target</span>
          <span
            className="inline-flex min-w-0 items-center gap-1 rounded-[var(--fm-radius-sm)] border border-[color-mix(in_srgb,var(--fm-accent)_40%,transparent)] bg-[color-mix(in_srgb,var(--fm-accent)_14%,transparent)] px-1.5 py-0.5 text-[10px] font-semibold text-[var(--fm-accent-text)]"
            data-active-target-pane={selectedPaneId}
          >
            <span className="shrink-0 font-mono">{activePaneCode}</span>
            <span className="truncate">{activePaneTitle}</span>
          </span>
        </div>

        {/* Search Input Pill */}
        <div className="fm-lc-explorer__search relative">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-[var(--fm-text-muted)]"
            size={13}
          />
          <input
            aria-label="Search data channels"
            className="h-8 w-full rounded-[var(--fm-radius-pill)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] pr-3 pl-8 text-xs text-[var(--fm-text-primary)] placeholder:text-[var(--fm-text-muted)]"
            placeholder="Filter channels, symbols…"
            type="search"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
          />
        </div>

        {/* Category Filter Chips */}
        <div
          aria-label="Channel category filter"
          className="fm-lc-explorer__filters flex flex-wrap gap-1"
          role="group"
        >
          {filterChips.map((chip) => {
            const pressed = category === chip.id;
            return (
              <button
                aria-pressed={pressed}
                className={cn(
                  "fm-lc-explorer__chip rounded-[var(--fm-radius-pill)] border px-2 py-0.5 text-[11px] cursor-pointer",
                  pressed
                    ? "border-[color-mix(in_srgb,var(--fm-accent)_46%,var(--fm-border-default))] bg-[var(--fm-raised-bg)] font-semibold text-[var(--fm-text-primary)] shadow-[var(--fm-elevation-sm)]"
                    : "border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] text-[var(--fm-text-muted)]",
                )}
                data-filter-chip={chip.id}
                key={chip.id}
                type="button"
                onClick={() => setCategory(chip.id)}
              >
                {chip.label}
              </button>
            );
          })}
        </div>

        {/* Collapsible Signal Groups (native <details>, no heading inside <summary>, no backdrop-filter on rows) */}
        <div aria-label="Signal channel groups" className="flex flex-col gap-2">
          {groupedItems.length === 0 ? (
            <p
              className="m-0 py-4 text-center text-xs text-[var(--fm-text-muted)]"
              role="status"
            >
              {published.items.length > 0
                ? "No matching channels"
                : "Channels appear when scalar samples arrive."}
            </p>
          ) : (
            groupedItems.map(({ group, entries }) => {
              const plottedCount = entries.filter((item) =>
                plottedPaneCodeByItemId.has(item.id),
              ).length;
              return (
                <details
                  className="fm-lc-explorer__group overflow-clip rounded-[var(--fm-radius-section)] border border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)]"
                  data-signal-group={group}
                  key={group}
                  open
                >
                  <summary className="fm-lc-explorer__group-summary flex cursor-pointer list-none items-center gap-1.5 px-2.5 py-2 text-xs font-semibold text-[var(--fm-text-primary)] select-none">
                    <ChevronRight
                      aria-hidden="true"
                      className="fm-lc-explorer__chev shrink-0 text-[var(--fm-text-muted)]"
                      size={13}
                    />
                    <span className="min-w-0 flex-1 truncate">{group}</span>
                    <span
                      className="text-[11px] font-medium text-[var(--fm-text-muted)] tabular-nums"
                      title={`${plottedCount} of ${entries.length} channels plotted in visible charts`}
                    >
                      {plottedCount}/{entries.length}
                    </span>
                  </summary>

                  <div className="fm-lc-explorer__group-body flex flex-col gap-1 px-1.5 pb-1.5">
                    {entries.map((item) => {
                      const onActivePane = activePaneItemIdSet.has(item.id);
                      const plottedCode = plottedPaneCodeByItemId.get(item.id);
                      const onY2 =
                        onActivePane &&
                        activePaneUi.twinY &&
                        (activePaneRightSeriesSet.has(item.id) ||
                          activePaneRightSeriesSet.has(item.columnKey));
                      const swatchColor = resolveChartColorVar(item.colorName);

                      return (
                        <div
                          className={cn(
                            "fm-lc-explorer__row grid grid-cols-[14px_10px_minmax(0,1fr)_auto] items-center gap-1.5 rounded-[var(--fm-radius-field)] border px-1.5 py-1.5",
                            onActivePane
                              ? "border-[color-mix(in_srgb,var(--fm-accent)_40%,var(--fm-border-subtle))] bg-[var(--fm-raised-bg)] shadow-[var(--fm-elevation-sm)]"
                              : "border-transparent bg-transparent hover:border-[var(--fm-border-subtle)] hover:bg-[var(--fm-field-bg)]",
                          )}
                          data-active={onActivePane ? "true" : "false"}
                          data-channel-id={item.id}
                          data-hovered={hoveredSeriesId === item.id ? "true" : undefined}
                          draggable
                          key={item.id}
                          onDragEnd={handleChannelDragEnd}
                          onDragStart={(event) => handleChannelDragStart(event, item)}
                          onMouseEnter={() =>
                            liveChartsUiStore.setHoveredSeriesId(item.id)
                          }
                          onMouseLeave={() =>
                            liveChartsUiStore.setHoveredSeriesId(null)
                          }
                        >
                          <span
                            aria-hidden="true"
                            className="flex items-center justify-center text-[var(--fm-text-muted)] opacity-65 cursor-grab"
                            title="Drag onto any chart pane (Y1, Twin Y2, X, Twin X2)"
                          >
                            <GripVertical size={13} />
                          </span>

                          <span
                            aria-hidden="true"
                            className="fm-lc-explorer__swatch h-2.5 w-2.5 shrink-0 rounded-[3px]"
                            style={{ backgroundColor: swatchColor }}
                          />

                          <button
                            aria-pressed={onActivePane}
                            className="fm-lc-explorer__row-btn flex min-w-0 flex-col border-0 bg-transparent p-0 text-left cursor-pointer"
                            title={`${item.label}${item.unit && item.unit !== "1" ? ` [${item.unit}]` : ""} — Click to toggle on ${activePaneCode}, or drag to drop on a pane axis`}
                            type="button"
                            onClick={() => handleToggleChannelOnActivePane(item)}
                          >
                            <span className="flex min-w-0 items-center gap-1">
                              <span className="truncate text-xs font-medium text-[var(--fm-text-primary)]">
                                <SignalSymbol
                                  columnKey={item.columnKey}
                                  fallback={item.label}
                                />
                              </span>
                              {item.unit && item.unit !== "1" ? (
                                <span className="shrink-0 rounded-[var(--fm-radius-sm)] border border-[var(--fm-border-subtle)] bg-[var(--fm-field-bg)] px-1 text-[10px] text-[var(--fm-text-muted)]">
                                  {item.unit}
                                </span>
                              ) : null}
                              {onActivePane && activePaneUi.twinY ? (
                                <span
                                  className="fm-lc-axis-badge shrink-0"
                                  data-axis={onY2 ? "R" : "L"}
                                >
                                  {onY2 ? "Y2" : "Y1"}
                                </span>
                              ) : !onActivePane && plottedCode ? (
                                <span
                                  className="shrink-0 rounded-[var(--fm-radius-sm)] border border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)] px-1 font-mono text-[9px] text-[var(--fm-text-muted)]"
                                  title={`Shown in ${plottedCode}`}
                                >
                                  {plottedCode}
                                </span>
                              ) : null}
                            </span>
                            <span className="truncate text-[10px] text-[var(--fm-text-muted)] tabular-nums">
                              {published.totalRows !== null
                                ? formatRowsLabel(published.totalRows)
                                : item.columnKey}
                            </span>
                          </button>

                          <div className="flex shrink-0 flex-col items-end gap-0.5">
                            <span className="text-[11px] font-medium text-[var(--fm-text-secondary)] tabular-nums whitespace-nowrap">
                              {item.latestValue}
                            </span>
                            <SparklineSvg
                              colorName={item.colorName}
                              seriesId={item.id}
                              values={published.sparklinesBySeriesId[item.id]}
                            />
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </details>
              );
            })
          )}
        </div>

        {/* Clickable Study Stages Section */}
        {published.stages.length > 0 ? (
          <details
            className="fm-lc-explorer__group overflow-clip rounded-[var(--fm-radius-section)] border border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)]"
            data-stages-section="true"
            open
          >
            <summary className="fm-lc-explorer__group-summary flex cursor-pointer list-none items-center gap-1.5 px-2.5 py-2 text-xs font-semibold text-[var(--fm-text-primary)] select-none">
              <ChevronRight
                aria-hidden="true"
                className="fm-lc-explorer__chev shrink-0 text-[var(--fm-text-muted)]"
                size={13}
              />
              <Flag
                aria-hidden="true"
                className="shrink-0 text-[var(--fm-accent-text)]"
                size={12}
              />
              <span className="min-w-0 flex-1 truncate">Study stages</span>
              <span className="text-[11px] font-medium text-[var(--fm-text-muted)] tabular-nums">
                {published.stages.length}
              </span>
            </summary>

            <div
              aria-label="Study stage filter"
              className="fm-lc-explorer__group-body flex flex-col gap-1 px-1.5 pb-1.5"
              role="group"
            >
              <button
                aria-pressed={stageFilterId === "all"}
                className={cn(
                  "flex w-full items-center justify-between gap-2 rounded-[var(--fm-radius-field)] border px-2 py-1.5 text-left text-xs cursor-pointer",
                  stageFilterId === "all"
                    ? "border-[color-mix(in_srgb,var(--fm-accent)_42%,var(--fm-border-default))] bg-[var(--fm-raised-bg)] font-semibold text-[var(--fm-text-primary)]"
                    : "border-transparent bg-transparent text-[var(--fm-text-muted)] hover:bg-[var(--fm-field-bg)]",
                )}
                data-stage-id="all"
                type="button"
                onClick={() => handleStageClick(null)}
              >
                <span className="truncate">All stages</span>
                <span className="shrink-0 text-[11px] text-[var(--fm-text-muted)] tabular-nums">
                  {published.stages.length}
                </span>
              </button>

              {published.stages.map((stage) => {
                const active = stageFilterId === stage.id;
                return (
                  <button
                    aria-pressed={active}
                    className={cn(
                      "flex w-full items-center justify-between gap-2 rounded-[var(--fm-radius-field)] border px-2 py-1.5 text-left text-xs cursor-pointer",
                      active
                        ? "border-[color-mix(in_srgb,var(--fm-accent)_42%,var(--fm-border-default))] bg-[var(--fm-raised-bg)] font-semibold text-[var(--fm-text-primary)]"
                        : "border-transparent bg-transparent text-[var(--fm-text-secondary)] hover:bg-[var(--fm-field-bg)]",
                    )}
                    data-stage-id={stage.id}
                    key={stage.id}
                    type="button"
                    onClick={() => handleStageClick(stage)}
                  >
                    <span className="inline-flex min-w-0 items-center gap-1.5">
                      <span
                        aria-hidden="true"
                        className={`fm-lc-stage-pip fm-lc-stage-pip--${stage.accentHue}`}
                      />
                      <span className="truncate">{stage.label}</span>
                    </span>
                    <span className="shrink-0 text-[10px] text-[var(--fm-text-muted)]">
                      {stage.status}
                    </span>
                  </button>
                );
              })}
            </div>
          </details>
        ) : null}
      </div>
    </aside>
  );
}

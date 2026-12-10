"use client";

import {
  Activity, ArrowRight, Check, Clock, Columns2, Copy, Crosshair, Download,
  FileCode2, FileSpreadsheet, Flame, Gauge, Grid2x2, Image, Palette,
  RotateCcw, SlidersHorizontal, Sparkles, X, type LucideIcon,
} from "lucide-react";
import { useCallback, useMemo, useState, type ReactNode } from "react";

import type { Selection } from "@/kernel/selection/selectionTypes";
import { liveChartsWorkspaceStore } from "@/kernel/workspace/liveChartsWorkspace";
import { useLiveChartsWorkspaceSelector } from "@/kernel/workspace/useLiveChartsWorkspace";
import {
  DEFAULT_LIVE_CHART_PANE_TRANSFORMS, DEFAULT_LIVE_CHART_REFERENCE_LINE, getPaneUiState,
  isBuiltinLiveChartPaneKey, liveChartsUiStore, useLiveChartsPublishedSnapshot, useLiveChartsUiSelector,
  type LiveChartPaneKey, type LiveChartPaneUiState, type LiveChartSignalBrowserItem,
  type LiveChartWindowId, type LiveChartsPublishedSnapshot, type LiveChartsUiState,
} from "@/modules/live-charts/public";
import { CHART_COLOR_NAMES, SHADCN_CHART_COLOR_NAMES, type ChartColorName } from "@/shared/analysis-charts/fullmagChartTokens";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { HoverCard, HoverCardContent, HoverCardTrigger } from "@/shared/ui/HoverCard";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/shared/ui/Tooltip";

import { InspectorTemplate, StatePill, type InspectorSpec, type SymbolInfo } from "../../template";
import {
  InspectorPhysicsSymbol, formatPhysicalScalar, formatPhysicalTimeValue,
  formatScaledPhysicalY, inferAxisUnit, inferSeriesUnit, rangePreferenceFromMode,
} from "./chartInspectorShared";

const SYMBOL_INFO_DEFS: Readonly<Record<string, SymbolInfo>> = Object.freeze({
  mx: { name: "X-axis magnetization", definition: "Volume-averaged x-component of unit magnetization m = M / M_s.", siUnit: "1", typicalRange: "−1 to +1" },
  my: { name: "Y-axis magnetization", definition: "Volume-averaged y-component of unit magnetization m = M / M_s.", siUnit: "1", typicalRange: "−1 to +1" },
  mz: { name: "Z-axis magnetization", definition: "Volume-averaged z-component of unit magnetization m = M / M_s.", siUnit: "1", typicalRange: "−1 to +1" },
  e_total: { name: "Total micromagnetic energy", definition: "Sum of exchange, demagnetization, anisotropy, Zeeman, and DMI energy terms.", siUnit: "J" },
  e_ex: { name: "Exchange energy", definition: "Heisenberg exchange energy penalizing spatial magnetization gradients.", siUnit: "J" },
  e_demag: { name: "Demagnetization energy", definition: "Long-range magnetostatic dipolar self-energy of the magnetic configuration.", siUnit: "J" },
  e_ext: { name: "Zeeman energy", definition: "Interaction energy between magnetization and the external magnetic field.", siUnit: "J" },
  e_ani: { name: "Anisotropy energy", definition: "Magnetocrystalline uniaxial or cubic anisotropy energy contribution.", siUnit: "J" },
  e_dmi: { name: "DMI energy", definition: "Dzyaloshinskii–Moriya antisymmetric exchange energy stabilizing chiral textures.", siUnit: "J" },
  max_torque_apm: { name: "Maximum LLG torque", definition: "Peak |m × H_eff| across active cells — relaxation convergence metric.", siUnit: "A/m" },
  max_torque_t: { name: "Maximum LLG torque", definition: "Peak |m × B_eff| across active cells — relaxation convergence metric.", siUnit: "T" },
  max_dm_dt: { name: "Maximum precession rate", definition: "Peak magnetization time derivative |∂m/∂t| from the LLG solver.", siUnit: "1/s" },
  dt: { name: "Adaptive solver time step", definition: "Current step size selected by the adaptive Runge–Kutta time integrator.", siUnit: "s" },
});
const SYMBOL_INFO_ALIASES: Readonly<Record<string, string>> = Object.freeze({
  m_x: "mx", m_y: "my", m_z: "mz", total: "e_total", exchange: "e_ex", demag: "e_demag",
  zeeman: "e_ext", anisotropy: "e_ani", dmi: "e_dmi", max_torque: "max_torque_apm", solver_dt: "dt",
});
const EMPTY_STRING_SET: ReadonlySet<string> = new Set<string>();
const EMPTY_STRING_MAP: ReadonlyMap<string, string> = new Map<string, string>();
const DEFAULT_DOMAIN: readonly [number, number] = [-1, 1];
const LOCK_ONE_DOMAIN: readonly [number, number] = [-1.08, 1.08];
const PANE_DEFAULT_TITLES: Readonly<Record<LiveChartPaneKey, string>> = Object.freeze({
  mag: "Magnetization", energy: "Energies", conv: "Convergence",
  dt: "Adaptive Step", hysteresis: "Hysteresis Sweep", fmr: "FMR Absorption Spectrum",
});

interface LiveChartPaneInspectorDraft {
  title: string; xAxisMode: "t" | "step" | "param"; xParamSeriesId: string;
  twinX: boolean; x2Mode: string; rangeMode: string; twinY: boolean;
  yScale: "linear" | "log"; y1RangeMode: "auto" | "lock1" | "manual";
  y1Min: number; y1Max: number; y2Auto: boolean; y2Min: number; y2Max: number;
  displayUnitOverride: string; baselineDelta: boolean; derivative: boolean;
  normalize: boolean; emaWindow: "0" | "5" | "15" | "31";
  refEnabled: boolean; refValue: number; refLabel: string;
  gridStyle: "subtle" | "full" | "none"; legendPosition: "header" | "hidden";
}

interface ResolvedPaneSeriesItem {
  id: string; columnKey: string; label: string; unit: string;
  colorName: ChartColorName; latestValue: string; isBuiltinBucket: boolean;
}

const defaultPaneTitle = (id: LiveChartWindowId): string =>
  isBuiltinLiveChartPaneKey(id) ? PANE_DEFAULT_TITLES[id] : "Custom Chart";

function paneIconForId(id: LiveChartWindowId, sourcePaneKey?: LiveChartPaneKey): LucideIcon {
  const key = isBuiltinLiveChartPaneKey(id) ? id : (sourcePaneKey ?? "mag");
  return key === "energy" ? Flame : key === "conv" ? Gauge : key === "dt" ? Clock : Activity;
}

function formatEntriesCount(totalRows: number | null): string | null {
  if (totalRows === null || !Number.isFinite(totalRows)) return null;
  return totalRows >= 10000 ? `${(totalRows / 1000).toFixed(1)}k` : Math.round(totalRows).toLocaleString("en-US");
}

function symbolInfoForSeries(item: Pick<ResolvedPaneSeriesItem, "columnKey" | "label" | "unit">): SymbolInfo {
  const raw = item.columnKey.split(":").at(-1)?.trim().toLowerCase() ?? "";
  return SYMBOL_INFO_DEFS[SYMBOL_INFO_ALIASES[raw] ?? raw] ?? {
    name: item.label, definition: "Recorded scalar telemetry channel from the active study table.",
    siUnit: item.unit && item.unit !== "1" ? item.unit : "1",
  };
}

const isLockOneDomain = (domain: readonly [number, number] | null): boolean =>
  Boolean(
    domain &&
      ((Math.abs(domain[0] + 1.08) < 0.05 && Math.abs(domain[1] - 1.08) < 0.05) ||
        (Math.abs(domain[0] + 1) < 1e-6 && Math.abs(domain[1] - 1) < 1e-6)),
  );

const CHART_COLOR_NAME_SET: ReadonlySet<string> = new Set<string>(CHART_COLOR_NAMES);
const toChartColorName = (name: string): ChartColorName =>
  CHART_COLOR_NAME_SET.has(name) ? (name as ChartColorName) : "blue";

function resolvePaneSeriesItems(
  paneId: LiveChartWindowId, paneUi: LiveChartPaneUiState,
  publishedItems: readonly LiveChartSignalBrowserItem[], hiddenSeriesIds: readonly string[],
): ResolvedPaneSeriesItem[] {
  const hiddenSet = new Set(hiddenSeriesIds);
  const toItem = (i: LiveChartSignalBrowserItem, isBuiltinBucket: boolean): ResolvedPaneSeriesItem => ({
    id: i.id, columnKey: i.columnKey, label: i.label, unit: i.unit,
    colorName: toChartColorName(i.colorName), latestValue: i.latestValue, isBuiltinBucket,
  });
  const findItem = (id: string) => {
    const norm = id.trim().toLowerCase();
    return publishedItems.find((i) => i.id === id || i.columnKey === norm || i.label.toLowerCase() === norm);
  };

  if (isBuiltinLiveChartPaneKey(paneId)) {
    const base = publishedItems.filter((i) => i.paneKey === paneId && !hiddenSet.has(i.id)).map((i) => toItem(i, true));
    const seen = new Set(base.map((e) => e.id));
    for (const extraId of paneUi.customSeriesIds ?? []) {
      const m = findItem(extraId);
      if (m && !hiddenSet.has(m.id) && !seen.has(m.id)) { seen.add(m.id); base.push(toItem(m, m.paneKey === paneId)); }
    }
    return base;
  }
  if (paneUi.customSeriesIds !== undefined) {
    const list: ResolvedPaneSeriesItem[] = [];
    const seen = new Set<string>();
    for (const targetId of paneUi.customSeriesIds) {
      if (hiddenSet.has(targetId) || seen.has(targetId)) continue;
      const m = findItem(targetId);
      if (m && !hiddenSet.has(m.id) && !seen.has(m.id)) { seen.add(m.id); list.push(toItem(m, false)); }
      else if (!m) {
        seen.add(targetId);
        list.push({
          id: targetId, columnKey: targetId.split(":").at(-1)?.toLowerCase() ?? targetId,
          label: targetId, unit: inferSeriesUnit(targetId) || "1", latestValue: "—", isBuiltinBucket: false,
          colorName: SHADCN_CHART_COLOR_NAMES[list.length % SHADCN_CHART_COLOR_NAMES.length] ?? "blue",
        });
      }
    }
    return list;
  }
  return paneUi.sourcePaneKey
    ? publishedItems.filter((i) => i.paneKey === paneUi.sourcePaneKey && !hiddenSet.has(i.id)).map((i) => toItem(i, false))
    : [];
}

function resolveDisplayUnitOptions(
  paneId: LiveChartWindowId, paneUi: LiveChartPaneUiState, activeSeries: readonly ResolvedPaneSeriesItem[],
): readonly { value: string; label: string; group?: string }[] {
  const key = isBuiltinLiveChartPaneKey(paneId) ? paneId : paneUi.sourcePaneKey;
  const units = new Set(activeSeries.map((i) => i.unit));
  const isEnergy = key === "energy" || units.has("J") || units.has("aJ") || units.has("fJ") || units.has("pJ");
  const isTorque = key === "conv" || units.has("A/m") || units.has("mT") || units.has("T");
  const isStep = key === "dt" || units.has("fs") || units.has("ps") || units.has("s");
  return [
    { value: "auto", label: "Auto SI" },
    ...(isEnergy || (!isTorque && !isStep) ? [{ value: "aJ", label: "aJ (attojoule)", group: "Energy" }, { value: "fJ", label: "fJ (femtojoule)", group: "Energy" }, { value: "pJ", label: "pJ (picojoule)", group: "Energy" }] : []),
    ...(isTorque || (!isEnergy && !isStep) ? [{ value: "A/m", label: "A/m", group: "Torque & Field" }, { value: "mT", label: "mT", group: "Torque & Field" }] : []),
    ...(isStep ? [{ value: "fs", label: "fs (femtosecond)", group: "Time step" }, { value: "ps", label: "ps (picosecond)", group: "Time step" }, { value: "ns", label: "ns (nanosecond)", group: "Time step" }] : []),
  ];
}

function hasPaneDisplayOverrides(paneId: LiveChartWindowId, paneUi: LiveChartPaneUiState): boolean {
  const tr = paneUi.transforms ?? DEFAULT_LIVE_CHART_PANE_TRANSFORMS;
  const ref = paneUi.referenceLine ?? DEFAULT_LIVE_CHART_REFERENCE_LINE;
  return (
    paneUi.twinY || Boolean(paneUi.twinX) || (paneUi.xAxisMode ?? "t") !== "t" ||
    paneUi.yScale !== (paneId === "conv" ? "log" : "linear") || !paneUi.y1Auto || !paneUi.y2Auto ||
    paneUi.displayUnitOverride !== null || tr.baselineDelta || tr.derivative || tr.normalize || tr.emaWindow !== 0 ||
    ref.enabled || (paneUi.gridStyle ?? "subtle") !== "subtle" || (paneUi.legendPosition ?? "header") !== "header" ||
    (paneUi.seriesStyles !== undefined && Object.keys(paneUi.seriesStyles).length > 0)
  );
}

function buildPanePythonSnippet(paneId: LiveChartWindowId, paneUi: LiveChartPaneUiState, activeSeries: readonly ResolvedPaneSeriesItem[], effectiveXAxisMode: "t" | "step" | "param"): string {
  const title = paneUi.title?.trim() || defaultPaneTitle(paneId);
  const tr = paneUi.transforms ?? DEFAULT_LIVE_CHART_PANE_TRANSFORMS;
  const ref = paneUi.referenceLine ?? DEFAULT_LIVE_CHART_REFERENCE_LINE;
  const xAxis = effectiveXAxisMode === "param" && paneUi.xParamSeriesId ? paneUi.xParamSeriesId : effectiveXAxisMode;
  return [
    `# Live Chart Pane: ${title}`,
    `pane = study.live_charts.pane(${JSON.stringify(paneId)})`,
    `pane.series = [${activeSeries.map((s) => JSON.stringify(s.columnKey || s.id)).join(", ")}]`,
    `pane.x_axis = ${JSON.stringify(xAxis)}`,
    `pane.twin_x = ${paneUi.twinX ? "True" : "False"}`,
    `pane.twin_y = ${paneUi.twinY ? "True" : "False"}`,
    `pane.y_scale = ${JSON.stringify(paneUi.yScale)}`,
    paneUi.twinX && paneUi.x2Mode ? `pane.x2_axis = ${JSON.stringify(paneUi.x2Mode)}` : null,
    !paneUi.y1Auto && paneUi.y1Domain ? `pane.y1_domain = (${paneUi.y1Domain[0]}, ${paneUi.y1Domain[1]})` : null,
    paneUi.twinY && !paneUi.y2Auto && paneUi.y2Domain ? `pane.y2_domain = (${paneUi.y2Domain[0]}, ${paneUi.y2Domain[1]})` : null,
    paneUi.displayUnitOverride ? `pane.display_unit = ${JSON.stringify(paneUi.displayUnitOverride)}` : null,
    tr.baselineDelta ? "pane.baseline_delta = True" : null,
    tr.derivative ? "pane.derivative = True" : null,
    tr.normalize ? "pane.normalize = True" : null,
    tr.emaWindow > 0 ? `pane.ema_window = ${tr.emaWindow}` : null,
    ref.enabled ? `pane.reference_line = (${ref.value}, ${JSON.stringify(ref.label || "Threshold")})` : null,
    (paneUi.gridStyle ?? "subtle") !== "subtle" ? `pane.grid_style = ${JSON.stringify(paneUi.gridStyle)}` : null,
    (paneUi.legendPosition ?? "header") !== "header" ? `pane.legend_position = ${JSON.stringify(paneUi.legendPosition)}` : null,
  ].filter((line): line is string => line !== null).join("\n");
}

function nextCycleColor(current: ChartColorName): ChartColorName {
  const idx = SHADCN_CHART_COLOR_NAMES.indexOf(current);
  return SHADCN_CHART_COLOR_NAMES[idx >= 0 ? (idx + 1) % SHADCN_CHART_COLOR_NAMES.length : 0] ?? "blue";
}

function computeSeriesDeltaStats(
  item: ResolvedPaneSeriesItem, published: LiveChartsPublishedSnapshot, fracLo: number, fracHi: number,
): { dy: number | null; min: number | null; max: number | null } {
  const spark = published.sparklinesBySeriesId[item.id];
  const values: number[] = [];
  if (spark && spark.length >= 2) {
    for (let i = 0; i < spark.length; i += 1) values.push(spark[i]!);
  } else if (published.recentRows.length >= 2) {
    for (let i = published.recentRows.length - 1; i >= 0; i -= 1) {
      const row = published.recentRows[i];
      const v = row?.values[item.id] ?? row?.values[item.columnKey];
      if (typeof v === "number" && Number.isFinite(v)) values.push(v);
    }
  }
  if (values.length < 2) return { dy: null, min: null, max: null };
  const last = values.length - 1;
  const iStart = Math.max(0, Math.min(last, Math.round(fracLo * last)));
  const iEnd = Math.max(iStart, Math.min(last, Math.round(fracHi * last)));
  let lo = Number.POSITIVE_INFINITY;
  let hi = Number.NEGATIVE_INFINITY;
  for (let i = iStart; i <= iEnd; i += 1) {
    const v = values[i]!;
    if (!Number.isFinite(v)) continue;
    if (v < lo) lo = v;
    if (v > hi) hi = v;
  }
  const vStart = values[iStart]!;
  const vEnd = values[iEnd]!;
  return {
    dy: Number.isFinite(vStart) && Number.isFinite(vEnd) ? vEnd - vStart : null,
    min: Number.isFinite(lo) ? lo : null,
    max: Number.isFinite(hi) ? hi : null,
  };
}

function resolveActiveXWindow(published: LiveChartsPublishedSnapshot, xDomain: readonly [number, number] | null): readonly [number, number] | null {
  if (xDomain) return xDomain;
  if (published.tMaxSI !== null && Number.isFinite(published.tMaxSI) && published.tMaxSI > 0) {
    let minT = 0;
    for (const row of published.recentRows) {
      if (row.tSI !== null && Number.isFinite(row.tSI) && row.tSI < minT) minT = row.tSI;
    }
    return [minT, published.tMaxSI];
  }
  let lo = Number.POSITIVE_INFINITY;
  let hi = Number.NEGATIVE_INFINITY;
  for (const row of published.recentRows) {
    const val = row.tSI ?? row.step;
    if (val !== null && Number.isFinite(val)) { if (val < lo) lo = val; if (val > hi) hi = val; }
  }
  return Number.isFinite(lo) && Number.isFinite(hi) && hi > lo ? [lo, hi] : null;
}

function ToolPanelFrame({
  ariaLabel, icon: Icon, isFollowing, mode, subtitle, title, children,
}: {
  ariaLabel: string; icon: LucideIcon; isFollowing: boolean;
  mode: "measure" | "export"; subtitle: string; title: string; children: ReactNode;
}) {
  return (
    <TooltipProvider delayDuration={250}>
      <aside aria-label={ariaLabel} className="fm-inspector fm-live-studio-tool" data-domain="study" data-live-studio-mode={mode} data-slot="inspector-root">
        <header className="fm-inspector__header" data-slot="inspector-header">
          <div className="fm-inspector__identity">
            <span aria-hidden="true" className="fm-inspector__identity-icon"><Icon size={18} /></span>
            <div className="fm-inspector__identity-copy">
              <h2 className="fm-inspector__title">{title}</h2>
              <div className="fm-inspector__subtitle"><span>{subtitle}</span></div>
            </div>
            <StatePill label={isFollowing ? "Live" : "Paused"} tone={isFollowing ? "live" : "warn"} />
          </div>
        </header>
        <div className="fm-inspector__scroll"><div className="fm-inspector__body-inner">{children}</div></div>
      </aside>
    </TooltipProvider>
  );
}

function SeriesStyleCard({ item, paneId, paneUi, onRemove }: {
  item: ResolvedPaneSeriesItem; paneId: LiveChartWindowId;
  paneUi: LiveChartPaneUiState; onRemove: (item: ResolvedPaneSeriesItem) => void;
}) {
  const styleKey = item.columnKey || item.id;
  const ov = paneUi.seriesStyles?.[styleKey] ?? paneUi.seriesStyles?.[item.id] ?? {};
  const colorName: ChartColorName = ov.colorName ?? item.colorName;
  const w = ov.width ?? 2.2;
  const onY2 = paneUi.twinY && (paneUi.rightSeriesIds.includes(item.id) || paneUi.rightSeriesIds.includes(styleKey));
  const symInfo = symbolInfoForSeries(item);

  const styleSelects = [
    { id: "mode", ariaLabel: `Plot mode for ${item.label}`, value: ov.mode ?? "line", options: [["line", "Line"], ["area", "Area"], ["markers", "Markers"]] as const, onChange: (v: string) => liveChartsUiStore.setPaneSeriesStyle(paneId, styleKey, { mode: v as "line" | "area" | "markers" }) },
    { id: "dash", ariaLabel: `Line style for ${item.label}`, value: ov.dash ?? "solid", options: [["solid", "Solid"], ["dash", "Dashed"], ["dot", "Dotted"]] as const, onChange: (v: string) => liveChartsUiStore.setPaneSeriesStyle(paneId, styleKey, { dash: v as "solid" | "dash" | "dot" }) },
    { id: "width", ariaLabel: `Line width for ${item.label}`, value: w <= 1.7 ? "1.5" : w <= 2.5 ? "2.2" : "3.0", options: [["1.5", "1.5 px"], ["2.2", "2.2 px"], ["3.0", "3.0 px"]] as const, onChange: (v: string) => liveChartsUiStore.setPaneSeriesStyle(paneId, styleKey, { width: Number(v) }) },
  ];

  const toggleAxis = () => liveChartsUiStore.updatePaneById(paneId, (cur) => {
    const exists = cur.rightSeriesIds.includes(item.id) || cur.rightSeriesIds.includes(styleKey);
    return { rightSeriesIds: exists ? cur.rightSeriesIds.filter((e) => e !== item.id && e !== styleKey) : [...cur.rightSeriesIds, styleKey] };
  });

  return (
    <div className="fm-live-studio-series-card" data-series-id={item.id}>
      <div className="fm-live-studio-series-card__top">
        <div className="fm-live-studio-series-card__identity">
          <Tooltip>
            <TooltipTrigger asChild>
              <Button aria-label={`Cycle color for ${item.label}`} className="fm-live-studio-swatch" size="icon" style={{ backgroundColor: `var(--fm-chart-${colorName})` }} type="button" variant="ghost" onClick={() => liveChartsUiStore.setPaneSeriesStyle(paneId, styleKey, { colorName: nextCycleColor(colorName) })} />
            </TooltipTrigger>
            <TooltipContent>Cycle palette color ({colorName})</TooltipContent>
          </Tooltip>
          <HoverCard closeDelay={80} openDelay={250}>
            <HoverCardTrigger asChild>
              <span className="fm-sym fm-inspector-row__symbol fm-live-studio-series-card__sym" tabIndex={0}>
                <InspectorPhysicsSymbol quantity={styleKey} />
              </span>
            </HoverCardTrigger>
            <HoverCardContent align="start" className="fm-inspector-symbol-card" side="left">
              <div className="fm-inspector-symbol-card__header">
                <span className="fm-inspector-symbol-card__name">{symInfo.name}</span>
                <span className="fm-sym fm-inspector-symbol-card__glyph"><InspectorPhysicsSymbol quantity={styleKey} /></span>
              </div>
              <p className="fm-inspector-symbol-card__def">{symInfo.definition}</p>
              <div className="fm-inspector-symbol-card__meta">
                <Badge variant="secondary">SI unit: {symInfo.siUnit}</Badge>
                {symInfo.typicalRange ? <Badge variant="default">{symInfo.typicalRange}</Badge> : null}
              </div>
            </HoverCardContent>
          </HoverCard>
          {item.unit && item.unit !== "1" ? <span className="fm-live-studio-series-card__unit">[{item.unit}]</span> : null}
        </div>
        <div className="fm-live-studio-series-card__actions">
          {paneUi.twinY ? (
            <Button aria-label={`Assign ${item.label} to ${onY2 ? "Y1" : "Y2"} axis`} aria-pressed={onY2} className="fm-live-studio-axis-pill" size="sm" type="button" variant={onY2 ? "secondary" : "ghost"} onClick={toggleAxis}>
              {onY2 ? "Y2 →" : "← Y1"}
            </Button>
          ) : null}
          <Tooltip>
            <TooltipTrigger asChild>
              <Button aria-label={`Remove ${item.label}`} size="icon" type="button" variant="ghost" onClick={() => onRemove(item)}>
                <X aria-hidden="true" data-icon="" size={14} />
              </Button>
            </TooltipTrigger>
            <TooltipContent>Remove series from pane</TooltipContent>
          </Tooltip>
        </div>
      </div>
      <div className="fm-live-studio-series-card__controls">
        {styleSelects.map((ctrl) => (
          <Select key={ctrl.id} value={ctrl.value} onValueChange={ctrl.onChange}>
            <SelectTrigger aria-label={ctrl.ariaLabel} density="compact"><SelectValue /></SelectTrigger>
            <SelectContent>{ctrl.options.map(([v, l]) => <SelectItem key={v} value={v}>{l}</SelectItem>)}</SelectContent>
          </Select>
        ))}
      </div>
    </div>
  );
}

function LiveChartsMeasurePanel({ activeSeries, paneTitle, published, uiState }: {
  activeSeries: readonly ResolvedPaneSeriesItem[]; paneTitle: string;
  published: LiveChartsPublishedSnapshot; uiState: LiveChartsUiState;
}) {
  const workspacePoint = useLiveChartsWorkspaceSelector((s) => s.selectedPoint);
  const [copiedProbe, setCopiedProbe] = useState(false);

  const probe = useMemo(() => {
    const xUnit = inferAxisUnit(published.xAxisId);
    if (workspacePoint) {
      const m = published.items.find((i) => i.id === workspacePoint.seriesId);
      return { explicit: true, seriesKey: m?.columnKey ?? workspacePoint.seriesId, sampleBadge: `Point #${workspacePoint.pointIndex}`, xSI: workspacePoint.x, xUnit, ySI: workspacePoint.y, yUnit: m?.unit ?? inferSeriesUnit(workspacePoint.seriesId) };
    }
    const row = published.recentRows[0];
    const primary = activeSeries[0];
    if (row && primary) {
      const yVal = row.values[primary.id] ?? row.values[primary.columnKey];
      const xVal = xUnit === "s" ? row.tSI : (row.step ?? row.tSI);
      if (typeof yVal === "number" && Number.isFinite(yVal) && typeof xVal === "number" && Number.isFinite(xVal)) {
        return { explicit: false, seriesKey: primary.columnKey, xSI: xVal, xUnit, ySI: yVal, yUnit: primary.unit, sampleBadge: row.step !== null ? `Step #${row.step}` : "Latest sample" };
      }
    }
    return null;
  }, [activeSeries, published.items, published.recentRows, published.xAxisId, workspacePoint]);

  const xWindow = useMemo(() => resolveActiveXWindow(published, uiState.xDomain), [published, uiState.xDomain]);
  const fracLo = Math.min(uiState.cursorAFrac, uiState.cursorBFrac);
  const fracHi = Math.max(uiState.cursorAFrac, uiState.cursorBFrac);
  const isTime = inferAxisUnit(published.xAxisId) === "s";
  const tA = xWindow ? xWindow[0] + fracLo * (xWindow[1] - xWindow[0]) : null;
  const tB = xWindow ? xWindow[0] + fracHi * (xWindow[1] - xWindow[0]) : null;
  const dt = tA !== null && tB !== null ? tB - tA : null;
  const fmtCoord = (v: number | null) => v === null || !Number.isFinite(v) ? "—" : isTime ? `${formatPhysicalTimeValue(v, "ns")} ns` : formatPhysicalScalar(v);
  const seriesStats = useMemo(() => activeSeries.map((item) => ({ item, stats: computeSeriesDeltaStats(item, published, fracLo, fracHi) })), [activeSeries, fracHi, fracLo, published]);
  const canSendFft = Boolean(published.onSendWindowToFft && tA !== null && tB !== null && tB > tA);

  const handleCopyProbe = () => {
    if (!probe) return;
    const xTxt = probe.xUnit === "s" ? `t=${probe.xSI} s` : `${published.xAxisId}=${probe.xSI}`;
    const yUnit = probe.yUnit && probe.yUnit !== "1" ? ` ${probe.yUnit}` : "";
    navigator.clipboard?.writeText(`${xTxt}, ${probe.seriesKey}=${probe.ySI}${yUnit}`).catch(() => undefined);
    setCopiedProbe(true);
    setTimeout(() => setCopiedProbe(false), 1200);
  };

  return (
    <ToolPanelFrame ariaLabel="Measure and probe" icon={Crosshair} isFollowing={published.isFollowing} mode="measure" subtitle={paneTitle} title="Measure Δ A/B & Probe">
      <section aria-label="Point probe" className="fm-live-studio-card">
        <div className="fm-live-studio-card__header">
          <h3 className="fm-live-studio-card__title">Point probe</h3>
          {probe ? <span className="fm-live-studio-card__meta font-mono">{probe.sampleBadge}</span> : null}
        </div>
        {probe ? (
          <>
            <div className="fm-live-studio-metric-grid fm-live-studio-metric-grid--two">
              <div className="fm-live-studio-metric">
                <span className="fm-live-studio-metric__label">{probe.xUnit === "s" ? "Time t" : `Axis (${published.xAxisId})`}</span>
                <span className="fm-live-studio-metric__value font-mono">{probe.xUnit === "s" ? `${formatPhysicalTimeValue(probe.xSI, "ns")} ns` : formatPhysicalScalar(probe.xSI)}</span>
              </div>
              <div className="fm-live-studio-metric">
                <span className="fm-live-studio-metric__label"><InspectorPhysicsSymbol quantity={probe.seriesKey} /></span>
                <span className="fm-live-studio-metric__value font-mono">{formatScaledPhysicalY(probe.ySI, probe.yUnit || "1")}</span>
              </div>
            </div>
            <div className="fm-live-studio-card__actions">
              <Button size="sm" type="button" variant="secondary" onClick={handleCopyProbe}>
                {copiedProbe ? <Check aria-hidden="true" data-icon="inline-start" size={14} /> : <Copy aria-hidden="true" data-icon="inline-start" size={14} />}
                {copiedProbe ? "Copied SI coords" : "Copy SI coords"}
              </Button>
              {probe.explicit ? (
                <Button size="sm" type="button" variant="ghost" onClick={() => liveChartsWorkspaceStore.setSelectedPoint(null)}>
                  <X aria-hidden="true" data-icon="inline-start" size={14} />
                  Clear
                </Button>
              ) : null}
            </div>
          </>
        ) : <p className="fm-live-studio-empty">Click any plotted trace to probe exact SI coordinates.</p>}
      </section>

      <section aria-label="Synchronized delta A/B cursors" className="fm-live-studio-card">
        <div className="fm-live-studio-card__header">
          <h3 className="fm-live-studio-card__title">Synchronized Δ A/B cursors</h3>
          <Switch aria-label="Enable synchronized delta A/B cursors" checked={uiState.deltaEnabled} onCheckedChange={() => liveChartsUiStore.toggleDeltaEnabled()} />
        </div>
        <div className="fm-live-studio-metric-grid fm-live-studio-metric-grid--three">
          {([["ta", <>t<sub>A</sub></>, fmtCoord(tA), false], ["tb", <>t<sub>B</sub></>, fmtCoord(tB), false], ["dt", <>Δt</>, fmtCoord(dt), true]] as const).map(([id, label, value, raised]) => (
            <div key={id} className={raised ? "fm-live-studio-metric fm-live-studio-metric--raised" : "fm-live-studio-metric"}>
              <span className="fm-live-studio-metric__label"><span className="fm-sym">{label}</span></span>
              <span className="fm-live-studio-metric__value font-mono">{value}</span>
            </div>
          ))}
        </div>
        <div className="fm-live-studio-cursor-sliders">
          {[
            { id: "a", label: "Cursor A", ariaLabel: "Cursor A position", value: Math.round(uiState.cursorAFrac * 100), onChange: (pct: number) => liveChartsUiStore.setDeltaCursors(pct / 100, uiState.cursorBFrac) },
            { id: "b", label: "Cursor B", ariaLabel: "Cursor B position", value: Math.round(uiState.cursorBFrac * 100), onChange: (pct: number) => liveChartsUiStore.setDeltaCursors(uiState.cursorAFrac, pct / 100) },
          ].map((s) => (
            <div key={s.id} className="fm-live-studio-cursor-slider">
              <span className="fm-live-studio-cursor-slider__label">{s.label}</span>
              <Slider aria-label={s.ariaLabel} max={100} min={0} step={1} value={[s.value]} onValueChange={([pct]) => pct !== undefined && s.onChange(pct)} />
            </div>
          ))}
        </div>
        {seriesStats.length > 0 ? (
          <table aria-label="Per-series delta statistics" className="fm-live-studio-table">
            <thead><tr><th scope="col">Series</th><th data-align="right" scope="col">Δy</th><th data-align="right" scope="col">Min..Max</th></tr></thead>
            <tbody>
              {seriesStats.map(({ item, stats }) => (
                <tr key={item.id}>
                  <td><InspectorPhysicsSymbol quantity={item.columnKey || item.id} /></td>
                  <td className="font-mono" data-align="right">{stats.dy !== null ? formatScaledPhysicalY(stats.dy, item.unit || "1") : "—"}</td>
                  <td className="font-mono fm-live-studio-table__muted" data-align="right">
                    {stats.min !== null && stats.max !== null ? `${formatPhysicalScalar(stats.min)}..${formatPhysicalScalar(stats.max)}` : "—"}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : <p className="fm-live-studio-empty">No active series on this pane.</p>}
        <Button className="fm-live-studio-full-btn" disabled={!canSendFft} disabledReason={!canSendFft ? "FFT handoff requires an active time-domain window with cursor A < B." : undefined} size="sm" type="button" variant="primary" onClick={() => tA !== null && tB !== null && tB > tA && published.onSendWindowToFft?.(tA, tB)}>
          <span>Send [A, B] to FFT</span>
          <ArrowRight aria-hidden="true" data-icon="inline-end" size={14} />
        </Button>
      </section>
    </ToolPanelFrame>
  );
}

function LiveChartsExportPanel({ paneTitle, published }: { paneTitle: string; published: LiveChartsPublishedSnapshot }) {
  const [lastExportLabel, setLastExportLabel] = useState<string | null>(null);
  const [copiedProvenance, setCopiedProvenance] = useState(false);
  const disabled = published.onExport === null;
  const reason = disabled ? "Export requires an active Live Charts data stream." : undefined;
  const exportActions = [
    { format: "csv" as const, label: "CSV + Provenance", icon: FileSpreadsheet, wide: false },
    { format: "tsv" as const, label: "TSV", icon: FileSpreadsheet, wide: false },
    { format: "png" as const, label: "PNG Figure (2×)", icon: Image, wide: true },
  ];
  const rows = [
    ["table_id", published.tableId || "default"],
    ["total_rows", published.totalRows !== null && Number.isFinite(published.totalRows) ? Math.round(published.totalRows).toLocaleString("en-US") : "—"],
    ["decimation", published.decimation ?? "—"],
    ["revision", published.tableRevision !== null ? `#${published.tableRevision}` : "—"],
    ["descriptor", published.descriptorId],
    ["x_axis", published.xAxisId],
  ] as const;

  const handleCopyProvenance = () => {
    const json = JSON.stringify({ table_id: published.tableId, total_rows: published.totalRows, decimation: published.decimation, revision: published.tableRevision, descriptor_id: published.descriptorId, x_axis: published.xAxisId }, null, 2);
    navigator.clipboard?.writeText(json).catch(() => undefined);
    setCopiedProvenance(true);
    setTimeout(() => setCopiedProvenance(false), 1200);
  };

  return (
    <ToolPanelFrame ariaLabel="Export and provenance" icon={Download} isFollowing={published.isFollowing} mode="export" subtitle={paneTitle} title="Export & Provenance">
      <section aria-label="Export formats" className="fm-live-studio-card">
        <h3 className="fm-live-studio-card__title">Export data &amp; figure</h3>
        <div className="fm-live-studio-export-grid">
          {exportActions.map(({ format, icon: ActionIcon, label, wide }) => (
            <Button key={format} className={wide ? "fm-live-studio-export-grid__wide" : undefined} disabled={disabled} disabledReason={reason} size="sm" type="button" variant="secondary" onClick={() => { published.onExport?.(format); setLastExportLabel(label); }}>
              <ActionIcon aria-hidden="true" data-icon="inline-start" size={14} />
              {label}
            </Button>
          ))}
        </div>
        {lastExportLabel ? <p className="fm-live-studio-status" role="status">Requested {lastExportLabel} export.</p> : null}
      </section>
      <section aria-label="API v2 Provenance" className="fm-live-studio-card">
        <div className="fm-live-studio-card__header">
          <h3 className="fm-live-studio-card__title">API v2 Provenance</h3>
          <Button aria-label="Copy provenance JSON" size="sm" type="button" variant="ghost" onClick={handleCopyProvenance}>
            {copiedProvenance ? <Check aria-hidden="true" data-icon="inline-start" size={13} /> : <Copy aria-hidden="true" data-icon="inline-start" size={13} />}
            {copiedProvenance ? "Copied" : "Copy"}
          </Button>
        </div>
        <dl className="fm-live-studio-provenance">
          {rows.map(([k, v]) => (
            <div className="fm-live-studio-provenance__row" key={k}>
              <dt className="font-mono">{k}</dt>
              <dd className="font-mono">{v}</dd>
            </div>
          ))}
        </dl>
      </section>
    </ToolPanelFrame>
  );
}

export function LiveChartsStudioInspector() {
  const uiState = useLiveChartsUiSelector((s) => s);
  const published = useLiveChartsPublishedSnapshot();
  const selectedPaneId = uiState.selectedPaneId;
  const paneUi = getPaneUiState(uiState, selectedPaneId);
  const paneTitle = paneUi.title?.trim() || defaultPaneTitle(selectedPaneId);

  const [activeModeTabId, setActiveModeTabId] = useState("axes");
  const [explicitManualY1, setExplicitManualY1] = useState<Readonly<Record<string, boolean>>>({});
  const [boundDrafts, setBoundDrafts] = useState<Readonly<Record<string, Partial<Pick<LiveChartPaneInspectorDraft, "y1Min" | "y1Max" | "y2Min" | "y2Max">>>>>({});
  const [touchedFields, setTouchedFields] = useState<ReadonlySet<string>>(EMPTY_STRING_SET);
  const [parseErrors, setParseErrors] = useState<ReadonlyMap<string, string>>(EMPTY_STRING_MAP);
  const [copiedPython, setCopiedPython] = useState(false);

  const activeSeries = useMemo(() => resolvePaneSeriesItems(selectedPaneId, paneUi, published.items, uiState.overviewHiddenSeriesIds), [paneUi, published.items, selectedPaneId, uiState.overviewHiddenSeriesIds]);

  const handleRemoveSeries = useCallback((item: ResolvedPaneSeriesItem) => {
    if (isBuiltinLiveChartPaneKey(selectedPaneId)) {
      if (paneUi.customSeriesIds?.includes(item.id) || paneUi.customSeriesIds?.includes(item.columnKey)) {
        liveChartsUiStore.updatePaneById(selectedPaneId, (cur) => ({ customSeriesIds: (cur.customSeriesIds ?? []).filter((e) => e !== item.id && e !== item.columnKey) }));
      }
      if (item.isBuiltinBucket) liveChartsUiStore.toggleOverviewSeries(item.id);
      return;
    }
    liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ customSeriesIds: activeSeries.filter((e) => e.id !== item.id).map((e) => e.id) }));
  }, [activeSeries, paneUi.customSeriesIds, selectedPaneId]);

  const channelOptions = useMemo(() => {
    const seen = new Set<string>();
    const opts: { value: string; label: string }[] = [];
    for (const item of published.items) {
      if (seen.has(item.id)) continue;
      seen.add(item.id);
      opts.push({ value: item.id, label: item.unit && item.unit !== "1" ? `${item.label} [${item.unit}]` : item.label });
    }
    if (paneUi.xParamSeriesId && !seen.has(paneUi.xParamSeriesId)) opts.unshift({ value: paneUi.xParamSeriesId, label: paneUi.xParamSeriesId });
    return opts.length > 0 ? opts : [{ value: "mz", label: "Magnetization z" }];
  }, [paneUi.xParamSeriesId, published.items]);

  const x2Options = useMemo(() => [{ value: "step", label: "Solver step" }, ...channelOptions], [channelOptions]);
  const unitOptions = useMemo(() => resolveDisplayUnitOptions(selectedPaneId, paneUi, activeSeries), [activeSeries, paneUi, selectedPaneId]);
  const effectiveXAxisMode: "t" | "step" | "param" =
    paneUi.xAxisMode === "param"
      ? "param"
      : published.xAxisId === "step"
        ? "step"
        : "t";
  const pythonSnippet = useMemo(() => buildPanePythonSnippet(selectedPaneId, paneUi, activeSeries, effectiveXAxisMode), [activeSeries, effectiveXAxisMode, paneUi, selectedPaneId]);

  const paneBounds = boundDrafts[selectedPaneId];
  const y1RangeMode: "auto" | "lock1" | "manual" = paneUi.y1Auto ? "auto" : explicitManualY1[selectedPaneId] ? "manual" : isLockOneDomain(paneUi.y1Domain) ? "lock1" : "manual";
  const tr = paneUi.transforms ?? DEFAULT_LIVE_CHART_PANE_TRANSFORMS;
  const ref = paneUi.referenceLine ?? DEFAULT_LIVE_CHART_REFERENCE_LINE;

  const draft = useMemo<LiveChartPaneInspectorDraft>(() => ({
    title: paneTitle, xAxisMode: effectiveXAxisMode, xParamSeriesId: paneUi.xParamSeriesId ?? channelOptions[0]?.value ?? "mz",
    twinX: Boolean(paneUi.twinX), x2Mode: paneUi.x2Mode ?? "step", rangeMode: published.rangeMode || "follow",
    twinY: paneUi.twinY, yScale: paneUi.yScale, y1RangeMode,
    y1Min: paneBounds?.y1Min ?? paneUi.y1Domain?.[0] ?? DEFAULT_DOMAIN[0], y1Max: paneBounds?.y1Max ?? paneUi.y1Domain?.[1] ?? DEFAULT_DOMAIN[1],
    y2Auto: paneUi.y2Auto, y2Min: paneBounds?.y2Min ?? paneUi.y2Domain?.[0] ?? DEFAULT_DOMAIN[0], y2Max: paneBounds?.y2Max ?? paneUi.y2Domain?.[1] ?? DEFAULT_DOMAIN[1],
    displayUnitOverride: paneUi.displayUnitOverride ?? "auto", baselineDelta: tr.baselineDelta, derivative: tr.derivative,
    normalize: tr.normalize, emaWindow: String(tr.emaWindow) as "0" | "5" | "15" | "31",
    refEnabled: ref.enabled, refValue: ref.value, refLabel: ref.label,
    gridStyle: paneUi.gridStyle ?? "subtle", legendPosition: paneUi.legendPosition ?? "header",
  }), [
    channelOptions, effectiveXAxisMode, paneBounds, paneTitle, paneUi.displayUnitOverride, paneUi.gridStyle, paneUi.legendPosition,
    paneUi.twinX, paneUi.twinY, paneUi.x2Mode, paneUi.xParamSeriesId, paneUi.y1Domain,
    paneUi.y2Auto, paneUi.y2Domain, paneUi.yScale, published.rangeMode, ref.enabled, ref.label, ref.value,
    tr.baselineDelta, tr.derivative, tr.emaWindow, tr.normalize, y1RangeMode,
  ]);

  const selection = useMemo<Selection>(() => ({
    kind: "live.chart", label: paneTitle, moduleSource: "live-charts",
    nodeId: `live:pane:${selectedPaneId}`, objectId: null,
    ref: { descriptorId: published.descriptorId, kind: "live.chart", nodeId: `live:pane:${selectedPaneId}`, type: "live-chart" },
  }), [paneTitle, published.descriptorId, selectedPaneId]);

  const commitManualBounds = useCallback((axis: "y1" | "y2", key: "y1Min" | "y1Max" | "y2Min" | "y2Max", val: number) => {
    const minKey = axis === "y1" ? "y1Min" : "y2Min";
    const maxKey = axis === "y1" ? "y1Max" : "y2Max";
    const nextMin = key === minKey ? val : draft[minKey];
    const nextMax = key === maxKey ? val : draft[maxKey];
    if (Number.isFinite(nextMin) && Number.isFinite(nextMax) && nextMin < nextMax) {
      setBoundDrafts((prev) => ({ ...prev, [selectedPaneId]: { ...prev[selectedPaneId], [minKey]: undefined, [maxKey]: undefined } }));
      liveChartsUiStore.updatePaneById(selectedPaneId, () => axis === "y1" ? { y1Auto: false, y1Domain: [nextMin, nextMax] } : { y2Auto: false, y2Domain: [nextMin, nextMax] });
    } else {
      setBoundDrafts((prev) => ({ ...prev, [selectedPaneId]: { ...prev[selectedPaneId], [key]: val } }));
    }
  }, [draft, selectedPaneId]);

  const handleFieldChange = useCallback(<K extends keyof LiveChartPaneInspectorDraft & string>(key: K, value: LiveChartPaneInspectorDraft[K]) => {
    switch (key) {
      case "title": case "xParamSeriesId": case "x2Mode": liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ [key]: String(value) })); return;
      case "twinX": case "twinY": liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ [key]: Boolean(value) })); return;
      case "yScale": case "gridStyle": case "legendPosition": liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ [key]: value })); return;
      case "xAxisMode": {
        const mode = value as "t" | "step" | "param";
        if (mode === "t") {
          liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ xAxisMode: "t" }));
          const timeOpt = published.xAxisOptions.find((o) => o.id === "t" || o.id === "time");
          if (timeOpt && published.xAxisId !== timeOpt.id) published.onXAxisChange?.(timeOpt.id);
          return;
        }
        if (mode === "step") {
          liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ xAxisMode: "step" }));
          const stepOpt = published.xAxisOptions.find((o) => o.id === "step");
          if (stepOpt && published.xAxisId !== stepOpt.id) published.onXAxisChange?.(stepOpt.id);
          return;
        }
        liveChartsUiStore.updatePaneById(selectedPaneId, (cur) => ({ xAxisMode: "param", ...(cur.xParamSeriesId ? {} : { xParamSeriesId: channelOptions[0]?.value ?? null }) }));
        return;
      }
      case "rangeMode": if (String(value) !== "fixed") published.onRangeChange?.(rangePreferenceFromMode(String(value))); return;
      case "y1RangeMode": {
        const mode = value as "auto" | "lock1" | "manual";
        setBoundDrafts((prev) => { const next = { ...prev }; delete next[selectedPaneId]; return next; });
        setExplicitManualY1((prev) => ({ ...prev, [selectedPaneId]: mode === "manual" }));
        liveChartsUiStore.updatePaneById(selectedPaneId, (cur) => mode === "auto" ? { y1Auto: true, y1Domain: null } : mode === "lock1" ? { y1Auto: false, y1Domain: LOCK_ONE_DOMAIN } : { y1Auto: false, y1Domain: cur.y1Domain ?? DEFAULT_DOMAIN });
        return;
      }
      case "y1Min": case "y1Max": commitManualBounds("y1", key, Number(value)); return;
      case "y2Auto": liveChartsUiStore.updatePaneById(selectedPaneId, (cur) => ({ y2Auto: Boolean(value), y2Domain: value ? null : (cur.y2Domain ?? DEFAULT_DOMAIN) })); return;
      case "y2Min": case "y2Max": commitManualBounds("y2", key, Number(value)); return;
      case "displayUnitOverride": liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ displayUnitOverride: String(value) === "auto" ? null : String(value) })); return;
      case "baselineDelta": case "derivative": case "normalize":
        liveChartsUiStore.updatePaneById(selectedPaneId, (cur) => ({ transforms: { ...(cur.transforms ?? DEFAULT_LIVE_CHART_PANE_TRANSFORMS), [key]: Boolean(value) } }));
        return;
      case "emaWindow": {
        const p = Number(value);
        const emaWindow: 0 | 5 | 15 | 31 = p === 5 || p === 15 || p === 31 ? p : 0;
        liveChartsUiStore.updatePaneById(selectedPaneId, (cur) => ({ transforms: { ...(cur.transforms ?? DEFAULT_LIVE_CHART_PANE_TRANSFORMS), emaWindow } }));
        return;
      }
      case "refEnabled": case "refValue": case "refLabel":
        liveChartsUiStore.updatePaneById(selectedPaneId, (cur) => ({
          referenceLine: {
            ...(cur.referenceLine ?? DEFAULT_LIVE_CHART_REFERENCE_LINE),
            ...(key === "refEnabled" ? { enabled: Boolean(value) } : key === "refValue" ? { value: Number(value) } : { label: String(value) }),
          },
        }));
        return;
    }
  }, [channelOptions, commitManualBounds, published, selectedPaneId]);

  const handleResetPaneDefaults = useCallback(() => {
    setExplicitManualY1((prev) => ({ ...prev, [selectedPaneId]: false }));
    setBoundDrafts((prev) => { const next = { ...prev }; delete next[selectedPaneId]; return next; });
    liveChartsUiStore.resetPaneDefaults(selectedPaneId);
  }, [selectedPaneId]);

  const handleCopyPython = useCallback(() => {
    navigator.clipboard?.writeText(pythonSnippet).catch(() => undefined);
    setCopiedPython(true);
    setTimeout(() => setCopiedPython(false), 1200);
  }, [pythonSnippet]);

  const isCustomPane = !isBuiltinLiveChartPaneKey(selectedPaneId);

  const spec = useMemo<InspectorSpec<LiveChartPaneInspectorDraft>>(() => ({
    id: `live-charts.studio:${selectedPaneId}`,
    header: {
      breadcrumbs: [{ id: "live-charts", label: "Live Charts" }, { id: selectedPaneId, label: paneTitle }],
      canFitView: true, searchable: true,
      extraMenuActions: [
        { id: "duplicate-window", label: "Duplicate Window", icon: Copy, onSelect: () => { liveChartsUiStore.duplicatePane(selectedPaneId); } },
        { id: "copy-python", label: "Copy as Python", icon: FileCode2, onSelect: handleCopyPython },
        { id: "reset-pane-defaults", label: "Reset Pane Defaults", icon: RotateCcw, onSelect: handleResetPaneDefaults },
      ],
      ...(isCustomPane ? {
        deleteAction: {
          label: "Delete Window", confirmTitle: (d) => `Delete "${d.title}"?`,
          confirmDescription: "Removes this custom Live Chart window from the workspace. Recorded scalar data is preserved.",
          onDelete: () => { liveChartsUiStore.removeCustomPane(selectedPaneId); },
        },
      } : {}),
    },
    identity: {
      domain: "study", icon: paneIconForId(selectedPaneId, paneUi.sourcePaneKey),
      title: (d) => d.title, renameFieldKey: "title", kindLabel: "Live Chart Pane",
      entityId: `pane:${selectedPaneId}`,
      statePill: () => ({ tone: published.isFollowing ? "live" : "warn", label: published.isFollowing ? "Live" : "Paused" }),
    },
    facts: (d) => [
      { id: "series", label: "Series", value: String(activeSeries.length) },
      { id: "entries", label: "Entries", value: formatEntriesCount(published.totalRows) },
      { id: "y-axis", label: "Y-Axis", value: d.twinY ? "Y1+Y2" : d.yScale === "log" ? "Log₁₀" : "Linear" },
      { id: "x-axis", label: "X-Axis", value: d.twinX ? "X1+X2" : d.xAxisMode === "param" ? "X-Y" : d.xAxisMode },
    ],
    modeTabs: [
      { id: "axes", label: "Axes", icon: SlidersHorizontal },
      { id: "series", label: "Series", icon: Palette, badgeCount: activeSeries.length },
      { id: "analyze", label: "Analyze", icon: Sparkles },
      { id: "python", label: "Python", icon: FileCode2 },
    ],
    sections: [
      {
        id: "x-axis-twin-x", modeTabId: "axes", title: "X-Axis & Twin X", icon: SlidersHorizontal, defaultOpen: true,
        summary: (d) => `${d.xAxisMode === "param" ? "X-Y" : d.xAxisMode}${d.twinX ? " + X2" : ""}`,
        rows: [
          { key: "xAxisMode", type: "segmented", label: "X coordinate", options: [{ value: "t", label: "t" }, { value: "step", label: "step" }, { value: "param", label: "X-Y" }] },
          { key: "xParamSeriesId", type: "select", label: "Parametric X channel", showWhen: (d) => d.xAxisMode === "param", options: channelOptions },
          { key: "twinX", type: "switch", label: "Twin X (top axis)" },
          { key: "x2Mode", type: "select", label: "Top X2 source", showWhen: (d) => d.twinX, options: x2Options },
          {
            key: "rangeMode", type: "select", label: "Sample window",
            options: [
              ...(published.rangeMode === "fixed" ? [{ value: "fixed", label: "Zoomed range", disabledReason: "Active zoom" }] : []),
              { value: "follow", label: "Follow tail" }, { value: "tailRows", label: "Last 120 rows" },
              { value: "tailTime", label: "Last 1 ns" }, { value: "fullDecimated", label: "Full, decimated" },
            ],
          },
        ],
      },
      {
        id: "y-axes-units", modeTabId: "axes", title: "Y1 / Twin Y2 & Units", icon: Columns2, defaultOpen: true,
        summary: (d) => `${d.yScale === "log" ? "Log₁₀" : "Linear"}${d.twinY ? " + Y2" : ""} · ${d.y1RangeMode === "lock1" ? "±1" : d.y1RangeMode === "manual" ? `${d.y1Min}..${d.y1Max}` : "Auto"}`,
        rows: [
          { key: "twinY", type: "switch", label: "Twin Y (right axis)" },
          { key: "yScale", type: "segmented", label: "Y1 scale", options: [{ value: "linear", label: "Linear" }, { value: "log", label: "Log₁₀" }] },
          { key: "y1RangeMode", type: "segmented", label: "Y1 range", options: [{ value: "auto", label: "Auto" }, { value: "lock1", label: "±1 Lock" }, { value: "manual", label: "Manual" }] },
          { key: "y1Min", type: "number", label: "Y1 minimum", symbol: <>y<sub>1,min</sub></>, symbolInfo: { name: "Y1 lower bound", definition: "Manual lower limit for the primary Y1 axis.", siUnit: "axis unit" }, scrub: "lin", step: 0.05, showWhen: (d) => d.y1RangeMode === "manual", validate: (v, d) => (v >= d.y1Max ? "Minimum must be less than maximum." : null) },
          { key: "y1Max", type: "number", label: "Y1 maximum", symbol: <>y<sub>1,max</sub></>, symbolInfo: { name: "Y1 upper bound", definition: "Manual upper limit for the primary Y1 axis.", siUnit: "axis unit" }, scrub: "lin", step: 0.05, showWhen: (d) => d.y1RangeMode === "manual", validate: (v, d) => (v <= d.y1Min ? "Maximum must be greater than minimum." : null) },
          { key: "y2Auto", type: "switch", label: "Auto-scale Y2", showWhen: (d) => d.twinY },
          { key: "y2Min", type: "number", label: "Y2 minimum", symbol: <>y<sub>2,min</sub></>, scrub: "lin", step: 0.05, showWhen: (d) => d.twinY && !d.y2Auto, validate: (v, d) => (v >= d.y2Max ? "Minimum must be less than maximum." : null) },
          { key: "y2Max", type: "number", label: "Y2 maximum", symbol: <>y<sub>2,max</sub></>, scrub: "lin", step: 0.05, showWhen: (d) => d.twinY && !d.y2Auto, validate: (v, d) => (v <= d.y2Min ? "Maximum must be greater than minimum." : null) },
          { key: "displayUnitOverride", type: "select", label: "Display unit", options: unitOptions },
        ],
      },
      {
        id: "series-styling", modeTabId: "series", title: "Series & Curve Style", icon: Palette, defaultOpen: true,
        summary: () => `${activeSeries.length} active`,
        rows: [{
          type: "custom", label: "Active curves", wide: true,
          render: () => activeSeries.length === 0
            ? <p className="fm-live-studio-empty">Drag any channel from Data Explorer onto this pane to plot a curve.</p>
            : <div className="fm-live-studio-series-list">{activeSeries.map((item) => <SeriesStyleCard key={item.id} item={item} paneId={selectedPaneId} paneUi={paneUi} onRemove={handleRemoveSeries} />)}</div>,
        }],
      },
      {
        id: "signal-transforms", modeTabId: "analyze", title: "Signal Transforms", icon: Sparkles, defaultOpen: true,
        summary: (d) => { const n = [d.baselineDelta, d.derivative, d.normalize, d.emaWindow !== "0"].filter(Boolean).length; return n > 0 ? `${n} active` : "Raw SI"; },
        rows: [
          { key: "baselineDelta", type: "switch", label: "Baseline Δ", symbol: <>y − y<sub>0</sub></> },
          { key: "derivative", type: "switch", label: "Derivative", symbol: <>dy/dt</> },
          { key: "normalize", type: "switch", label: "Normalize", symbol: <>y / |y|<sub>max</sub></> },
          { key: "emaWindow", type: "segmented", label: "EMA smoothing", options: [{ value: "0", label: "Off" }, { value: "5", label: "5" }, { value: "15", label: "15" }, { value: "31", label: "31" }] },
        ],
      },
      {
        id: "reference-grid-legend", modeTabId: "analyze", title: "Reference Line, Grid & Legend", icon: Grid2x2, defaultOpen: true,
        summary: (d) => (d.refEnabled ? "Ref on" : d.gridStyle),
        rows: [
          { key: "refEnabled", type: "switch", label: "Reference threshold" },
          { key: "refValue", type: "number", label: "Threshold value", symbol: <>y<sub>ref</sub></>, symbolInfo: { name: "Reference threshold", definition: "Horizontal reference guide plotted on the Y1 axis.", siUnit: "axis unit" }, scrub: "lin", step: 0.05, showWhen: (d) => d.refEnabled },
          { key: "refLabel", type: "text", label: "Threshold label", placeholder: "Threshold", showWhen: (d) => d.refEnabled },
          { key: "gridStyle", type: "segmented", label: "Grid style", options: [{ value: "subtle", label: "Subtle" }, { value: "full", label: "Full" }, { value: "none", label: "None" }] },
          { key: "legendPosition", type: "segmented", label: "Card legend", options: [{ value: "header", label: "Header" }, { value: "hidden", label: "Hidden" }] },
        ],
      },
      {
        id: "python-script", modeTabId: "python", title: "Python Snippet", icon: FileCode2, defaultOpen: true,
        rows: [{
          type: "custom", wide: true,
          render: () => (
            <div className="fm-live-studio-python">
              <div className="fm-live-studio-python__header">
                <span className="fm-live-studio-python__title">Canonical FullMag Python</span>
                <Button size="sm" type="button" variant="secondary" onClick={handleCopyPython}>
                  {copiedPython ? <Check aria-hidden="true" data-icon="inline-start" size={13} /> : <Copy aria-hidden="true" data-icon="inline-start" size={13} />}
                  {copiedPython ? "Copied" : "Copy"}
                </Button>
              </div>
              <pre className="fm-live-studio-python__code font-mono"><code>{pythonSnippet}</code></pre>
            </div>
          ),
        }],
      },
    ],
    toPythonModuleSnippet: () => pythonSnippet,
    commitBar: { mode: "liveViewport", statusMessage: "Live · Changes apply immediately", hasOverrides: () => hasPaneDisplayOverrides(selectedPaneId, paneUi), onResetDisplay: handleResetPaneDefaults },
  }), [
    activeSeries, channelOptions, copiedPython, handleCopyPython, handleRemoveSeries,
    handleResetPaneDefaults, isCustomPane, paneTitle, paneUi, published.isFollowing,
    published.rangeMode, published.totalRows, pythonSnippet, selectedPaneId, unitOptions, x2Options,
  ]);

  if (uiState.rightTool === "measure") return <LiveChartsMeasurePanel activeSeries={activeSeries} paneTitle={paneTitle} published={published} uiState={uiState} />;
  if (uiState.rightTool === "export") return <LiveChartsExportPanel paneTitle={paneTitle} published={published} />;

  return (
    <InspectorTemplate
      activeModeTabId={activeModeTabId} baseline={draft} dirtyFields={EMPTY_STRING_SET}
      draft={draft} invalidFields={parseErrors} selection={selection} spec={spec} touchedFields={touchedFields}
      onActiveModeTabChange={setActiveModeTabId} onFieldChange={handleFieldChange}
      onFieldTouch={(fieldKey) => setTouchedFields((prev) => (prev.has(fieldKey) ? prev : new Set([...prev, fieldKey])))}
      onFitView={() => { published.onFit?.(); }}
      onParseErrorChange={(fieldKey, error) => setParseErrors((prev) => { const next = new Map(prev); if (error) next.set(fieldKey, error); else next.delete(fieldKey); return next; })}
      onResetDisplay={handleResetPaneDefaults}
      onRevertField={(fieldKey) => { if (fieldKey === "title") liveChartsUiStore.updatePaneById(selectedPaneId, () => ({ title: defaultPaneTitle(selectedPaneId) })); }}
    />
  );
}

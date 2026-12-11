import type { ChartLegendItem } from "@/shared/analysis-charts/ChartLegend";
import { chartColorNameForIndex } from "@/shared/analysis-charts/ChartLegend.model";
import {
  CHART_COLOR_NAMES,
  type ChartColorName,
} from "@/shared/analysis-charts/fullmagChartTokens";
import {
  createChartDisplayTransform,
  formatChartDisplayValue,
} from "@/shared/analysis-charts/chartScalePolicy";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import { chartSeriesRenderModel } from "@/shared/analysis-charts/interactiveChartModel";
import type { ChartDataPresentationState } from "@/shared/analysis-charts/chartPresentationState";

import { compatibleLiveChartPanes, isLiveChartServerXAxisId } from "./liveChartsModel";
import type {
  LiveChartPaneKey,
  LiveChartSignalBrowserItem,
} from "./liveChartsUiStore";

/**
 * Globally consistent Catppuccin chart palette tokens (`--fm-chart-*` in theme.css).
 * Matches the pure shadcn/ui Catppuccin Mocha & Latte chart-1..5 assignment:
 * - blue  (--fm-chart-blue)  -> chart-1: <m_z>, E_tot
 * - teal  (--fm-chart-teal)  -> chart-2: <m_y>, E_Z, tau_max
 * - green (--fm-chart-green) -> chart-3: E_ani, max_dm_dt
 * - peach (--fm-chart-peach) -> chart-4: <m_x>, E_ex
 * - mauve (--fm-chart-mauve) -> chart-5: E_demag, dt
 */
const CATPPUCCIN_FALLBACK_ORDER: readonly ChartColorName[] = [
  "blue",
  "teal",
  "green",
  "peach",
  "mauve",
  "sky",
  "yellow",
  "lavender",
  "pink",
  "red",
  "flamingo",
  "rosewater",
];

const CANONICAL_SERIES_COLORS: Readonly<Record<string, ChartColorName>> = Object.freeze({
  mz: "blue",
  mx: "peach",
  my: "teal",
  e_total: "blue",
  total: "blue",
  e_ex: "peach",
  exchange: "peach",
  e_demag: "mauve",
  demag: "mauve",
  e_ext: "teal",
  zeeman: "teal",
  e_ani: "green",
  anisotropy: "green",
  e_dmi: "sky",
  dmi: "sky",
  e_rotated_dmi: "yellow",
  max_torque_apm: "teal",
  max_torque: "teal",
  max_torque_t: "sky",
  max_dm_dt: "peach",
  max_rhs_norm_per_s: "lavender",
  max_h_eff: "lavender",
  max_h_demag: "pink",
  dt: "mauve",
  solver_dt: "mauve",
  pseudo_time_s: "sky",
  active_runtime_s: "yellow",
});

export interface LiveChartPhysicsSymbol {
  /** Leading glyph/prefix (e.g. "⟨" or "|") */
  prefix?: string;
  /** Primary italic math symbol (e.g. "m", "E", "τ", "Δt") */
  base: string;
  /** Upright subscript (e.g. "z", "ex", "tot", "max") */
  sub?: string;
  /** Trailing glyph/suffix (e.g. "⟩") */
  suffix?: string;
  /** Plain-text label for aria-label / exports */
  plain: string;
  /** Emphasized primary trace (e.g. <m_z>, E_tot) */
  emphasized?: boolean;
}

const CANONICAL_PHYSICS_SYMBOLS: Readonly<Record<string, LiveChartPhysicsSymbol>> =
  Object.freeze({
    mx: { prefix: "⟨", base: "m", sub: "x", suffix: "⟩", plain: "⟨m_x⟩" },
    my: { prefix: "⟨", base: "m", sub: "y", suffix: "⟩", plain: "⟨m_y⟩" },
    mz: { prefix: "⟨", base: "m", sub: "z", suffix: "⟩", plain: "⟨m_z⟩", emphasized: true },
    e_ex: { base: "E", sub: "ex", plain: "E_ex" },
    exchange: { base: "E", sub: "ex", plain: "E_ex" },
    e_demag: { base: "E", sub: "demag", plain: "E_demag" },
    demag: { base: "E", sub: "demag", plain: "E_demag" },
    e_ext: { base: "E", sub: "Z", plain: "E_Z" },
    zeeman: { base: "E", sub: "Z", plain: "E_Z" },
    e_ani: { base: "E", sub: "ani", plain: "E_ani" },
    anisotropy: { base: "E", sub: "ani", plain: "E_ani" },
    e_dmi: { base: "E", sub: "DMI", plain: "E_DMI" },
    dmi: { base: "E", sub: "DMI", plain: "E_DMI" },
    e_rotated_dmi: { base: "E", sub: "DMI,rot", plain: "E_DMI,rot" },
    e_total: { base: "E", sub: "tot", plain: "E_tot", emphasized: true },
    total: { base: "E", sub: "tot", plain: "E_tot", emphasized: true },
    max_torque_apm: { base: "τ", sub: "max", plain: "τ_max", emphasized: true },
    max_torque: { base: "τ", sub: "max", plain: "τ_max", emphasized: true },
    max_torque_t: { prefix: "μ₀", base: "τ", sub: "max", plain: "μ₀τ_max" },
    max_dm_dt: { prefix: "|", base: "∂m/∂t", sub: "max", suffix: "|", plain: "|∂m/∂t|_max" },
    max_rhs_norm_per_s: { base: "‖RHS‖", sub: "max", plain: "‖RHS‖_max" },
    max_h_eff: { base: "H", sub: "eff,max", plain: "H_eff,max" },
    max_h_demag: { base: "H", sub: "demag,max", plain: "H_demag,max" },
    dt: { base: "Δt", plain: "Δt" },
    solver_dt: { base: "Δt", plain: "Δt" },
  });

const MAGNETIZATION_KEYS = new Set(["mx", "my", "mz"]);
const ENERGY_KEYS = new Set([
  "e_ex",
  "e_demag",
  "e_ext",
  "e_ani",
  "e_dmi",
  "e_rotated_dmi",
  "e_total",
  "exchange",
  "demag",
  "zeeman",
  "anisotropy",
  "dmi",
  "total",
]);
const CONVERGENCE_KEYS = new Set([
  "max_torque_apm",
  "max_torque",
  "max_torque_t",
  "max_dm_dt",
  "max_rhs_norm_per_s",
]);
const STEP_KEYS = new Set(["dt", "solver_dt"]);

/** Extract the normalized column/quantity key from any live series identity. */
export function canonicalLiveChartColumnKey(series: {
  columnId?: string;
  id: string;
  quantity?: string;
}): string {
  const raw =
    series.columnId ||
    series.quantity ||
    series.id.split(":").at(-1) ||
    series.id;
  return raw.trim().toLowerCase();
}

export function liveChartPhysicsSymbol(
  columnOrSeries: string | { columnId?: string; id: string; label?: string; quantity?: string },
): LiveChartPhysicsSymbol {
  const key =
    typeof columnOrSeries === "string"
      ? columnOrSeries.split(":").at(-1)?.trim().toLowerCase() ?? ""
      : canonicalLiveChartColumnKey(columnOrSeries);
  const canonical = CANONICAL_PHYSICS_SYMBOLS[key];
  if (canonical) return canonical;
  const fallbackLabel =
    typeof columnOrSeries === "string"
      ? columnOrSeries
      : columnOrSeries.label || columnOrSeries.quantity || columnOrSeries.id;
  return { base: fallbackLabel, plain: fallbackLabel };
}

export function classifyLiveChartSeriesPane(series: {
  columnId?: string;
  id: string;
  quantity?: string;
  unit?: string;
}): LiveChartPaneKey | "other" {
  const key = canonicalLiveChartColumnKey(series);
  if (MAGNETIZATION_KEYS.has(key) || /[:._]m[xyz]$/.test(key)) return "mag";
  if (ENERGY_KEYS.has(key) || series.unit === "J") return "energy";
  if (CONVERGENCE_KEYS.has(key)) return "conv";
  if (STEP_KEYS.has(key)) return "dt";
  return "other";
}

/**
 * Omit duplicate `max_torque_t` (B = μ₀H duplicate of `max_torque_apm`) from the
 * default Convergence pane when `max_torque_apm` or `max_torque` is already present.
 * Users can still toggle `[A/m ↔ mT]` on the pane or explicitly drag `max_torque_t`.
 */
export function isRedundantDefaultConvergenceSeries<
  T extends { columnId?: string; columnKey?: string; id: string; quantity?: string },
>(
  item: T,
  allCandidates: readonly T[],
): boolean {
  const itemKey = (item.columnKey ?? canonicalLiveChartColumnKey(item)).trim().toLowerCase();
  if (itemKey !== "max_torque_t") return false;
  return allCandidates.some((candidate) => {
    const key = (candidate.columnKey ?? canonicalLiveChartColumnKey(candidate))
      .trim()
      .toLowerCase();
    return key === "max_torque_apm" || key === "max_torque";
  });
}

export function liveChartSeriesGroup(
  paneKey: LiveChartPaneKey | "other",
): LiveChartSignalBrowserItem["group"] {
  switch (paneKey) {
    case "mag":
      return "Magnetization";
    case "energy":
      return "Energies";
    case "conv":
    case "dt":
      return "Convergence & Solver";
    default:
      return "Other";
  }
}

/**
 * Resolve a globally stable Catppuccin color name and palette index for a series.
 * Never resets palette slots per unit family (fixes LC-07).
 */
export function resolveLiveChartSeriesColor(
  series: { columnId?: string; id: string; quantity?: string },
  globalIndex: number,
): { colorIndex: number; colorName: ChartColorName } {
  const key = canonicalLiveChartColumnKey(series);
  const canonical = CANONICAL_SERIES_COLORS[key];
  const colorName: ChartColorName =
    canonical ??
    CATPPUCCIN_FALLBACK_ORDER[
      Math.max(0, globalIndex) % CATPPUCCIN_FALLBACK_ORDER.length
    ] ??
    "blue";
  const paletteIndex = CHART_COLOR_NAMES.indexOf(colorName);
  return {
    colorIndex: paletteIndex >= 0 ? paletteIndex : globalIndex % CHART_COLOR_NAMES.length,
    colorName,
  };
}

/** Build a stable map of seriesId -> { colorIndex, colorName } across all live signals. */
export function buildLiveChartColorMap(
  series: readonly { columnId?: string; id: string; quantity?: string }[],
): Map<string, { colorIndex: number; colorName: ChartColorName }> {
  const map = new Map<string, { colorIndex: number; colorName: ChartColorName }>();
  series.forEach((item, index) => {
    if (!map.has(item.id)) {
      map.set(item.id, resolveLiveChartSeriesColor(item, index));
    }
  });
  return map;
}

export function liveChartExportModel(
  series: readonly ChartSeries[],
  title: string,
  xAxisLabel: string,
  presentation: ChartDataPresentationState,
) {
  const colorMap = buildLiveChartColorMap(series);
  const model = chartSeriesRenderModel(
    series,
    series,
    {
      ariaLabel: `${title} live chart`,
      chartId: `live-charts:${title}:signals`,
      presentationCopy: {
        empty: "No live samples",
        error: "Live samples unavailable",
        loading: "Loading live samples",
      },
      provenance: {
        dataRevision: series[0]?.dataRevision ?? null,
        decimation: "minmax_lttb",
        descriptorId: `live:${title.toLowerCase()}`,
        query: title,
        resourceKey: series[0]?.source.resourceKey ?? "data.table:default",
      },
    },
    xAxisLabel,
    undefined,
    presentation,
  );
  const panes = compatibleLiveChartPanes(series);
  // The data export contains all selected unit families; each is still rendered separately.
  return {
    ...model,
    series: model.series.map((item, idx) => ({
      ...item,
      colorIndex: colorMap.get(item.id)?.colorIndex ?? idx,
      yAxis: panes.findIndex((pane) => pane.unit === item.unit),
    })),
    yAxes: panes.map((pane) => ({ label: pane.label, unit: pane.unit })),
  };
}

export function liveChartXAxisOptions(
  columns: readonly { column_id: string; label: string; unit: string }[],
) {
  return columns.reduce<{ id: string; label: string }[]>((options, column) => {
    if (!isLiveChartServerXAxisId(column.column_id)) return options;
    options.push({
      id: column.column_id,
      label:
        column.column_id === "step"
          ? "Step"
          : column.column_id === "t" || column.column_id === "time"
            ? `Time (${column.unit})`
            : `${column.label}${column.unit && column.unit !== "1" ? ` (${column.unit})` : ""}`,
    });
    return options;
  }, []);
}

export function visibleLiveChartPanes(
  series: readonly ChartSeries[],
  selectedSeriesIds: readonly string[],
) {
  const selected = new Set(selectedSeriesIds);
  return compatibleLiveChartPanes(series).filter((pane) =>
    pane.seriesIds.some((id) => selected.has(id)),
  );
}

/**
 * Format latest readings with globally consistent Catppuccin colors (LC-07)
 * and SI-scaled display units without mutating underlying SI points.
 */
export function liveChartReadings(series: readonly ChartSeries[]): ChartLegendItem[] {
  const colorMap = buildLiveChartColorMap(series);
  return series.map((item, index) => {
    const resolvedColor = colorMap.get(item.id) ?? resolveLiveChartSeriesColor(item, index);
    const value = item.points.at(-1)?.y ?? Number.NaN;
    const magnitude = Math.abs(value);
    const transform = createChartDisplayTransform(
      item.unit,
      Number.isFinite(value) && magnitude > 0 ? [magnitude, magnitude] : null,
    );
    return {
      colorIndex: resolvedColor.colorIndex,
      colorName: resolvedColor.colorName || chartColorNameForIndex(resolvedColor.colorIndex),
      id: item.id,
      label: item.label || item.quantity,
      latestValue: formatChartDisplayValue(value, transform),
      unit: transform.displayUnit || (item.unit === "1" ? "1" : item.unit),
    };
  });
}

export function liveChartSignalBrowserItems(
  series: readonly ChartSeries[],
): LiveChartSignalBrowserItem[] {
  const readings = liveChartReadings(series);
  return readings.map((reading, index) => {
    const entry = series[index]!;
    const paneKey = classifyLiveChartSeriesPane(entry);
    return {
      ...reading,
      columnKey: canonicalLiveChartColumnKey(entry),
      group: liveChartSeriesGroup(paneKey),
      paneKey,
    };
  });
}

/** Format a numeric value with Unicode minus sign for clean scientific tables/strips. */
export function formatLiveScientificNumber(
  value: number,
  unit: string,
  preferredUnit?: string | null,
): string {
  if (!Number.isFinite(value)) return "—";
  const magnitude = Math.abs(value);
  const transform = createChartDisplayTransform(
    unit,
    magnitude > 0 ? [magnitude, magnitude] : null,
    preferredUnit,
  );
  const formatted = formatChartDisplayValue(value, transform).replace(/^-/, "−");
  return transform.displayUnit ? `${formatted}\u2009${transform.displayUnit}` : formatted;
}

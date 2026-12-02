import type {
  ChartRangePreference,
  LiveChartDescriptorPreferences,
} from "@/kernel/workspace/liveChartPreferences";
import type { StageExecutionResource } from "@/kernel/api/apiTypes";
import {
  liveChartPreset,
  type LiveChartPresetId,
} from "@/shared/analysis-charts/liveChartPresets";

import type { LiveChartStageTimelineItem } from "./liveChartsUiStore";

export {
  liveChartPreset,
  type LiveChartPreset,
  type LiveChartPresetId,
} from "@/shared/analysis-charts/liveChartPresets";

export interface LiveTableRowsQuery {
  columns: readonly string[];
  cursor?: number;
  decimation: "minmax_lttb";
  fromRow?: number;
  fromT?: number;
  includeTail: boolean;
  limit: number;
  targetPoints: number;
  toRow?: number;
  toT?: number;
}

/** The table API can select ranges by row cursor or simulation time only. */
export const LIVE_CHART_TABLE_ROW_LIMIT = 5_000;
const LIVE_CHART_SERVER_X_AXIS_IDS = ["step", "t", "time"] as const;

export const TABLE_ENERGY_COLUMN_IDS = [
  "e_ex",
  "e_demag",
  "e_ext",
  "e_ani",
  "e_dmi",
  "e_rotated_dmi",
  "e_total",
] as const;

const TABLE_ENERGY_COLUMN_SET = new Set<string>(TABLE_ENERGY_COLUMN_IDS);

export const OVERVIEW_DEFAULT_SERIES_IDS = [
  "mx",
  "my",
  "mz",
  "e_ex",
  "e_demag",
  "e_ext",
  "e_ani",
  "e_dmi",
  "e_total",
  "max_torque_Apm",
  "max_dm_dt",
  "dt",
] as const;

export function isEnergyColumnId(columnId: string): boolean {
  return TABLE_ENERGY_COLUMN_SET.has(columnId.trim().toLowerCase());
}

/** Returns true when the unified scalar table exposes physical energy columns (LC-08). */
export function tableHasEnergyColumns(
  columns: readonly { column_id: string; unit?: string }[] | null | undefined,
): boolean {
  if (!columns || columns.length === 0) return false;
  return columns.some(
    (column) => isEnergyColumnId(column.column_id) || column.unit === "J",
  );
}

export function isLiveChartTimeXAxisId(xAxisId: string): boolean {
  return xAxisId === "t" || xAxisId === "time";
}

export function isLiveChartServerXAxisId(xAxisId: string): boolean {
  return (LIVE_CHART_SERVER_X_AXIS_IDS as readonly string[]).includes(xAxisId);
}

/**
 * Resolve a persisted axis against the columns published by the table.
 * Observable columns such as `mx` are valid Y series, but are not valid
 * server range coordinates because the rows API has no value-range filter.
 */
export function resolveLiveChartXAxisId(
  columnIds: readonly string[],
  requestedXAxisId: string,
): string {
  if (isLiveChartServerXAxisId(requestedXAxisId) && columnIds.includes(requestedXAxisId)) {
    return requestedXAxisId;
  }
  for (const axisId of LIVE_CHART_SERVER_X_AXIS_IDS) {
    if (columnIds.includes(axisId)) return axisId;
  }
  return columnIds[0] ?? "step";
}

/**
 * Time ranges use server filters; step ranges remain local viewport bounds.
 * `step` is an accepted-step label and may be sparse, so it must not be
 * mistaken for the one-based row cursor used by `from_row`/`to_row`.
 */
export function normalizeLiveChartRangeForXAxis(
  range: ChartRangePreference,
  xAxisId: string,
): ChartRangePreference {
  if (
    (range.mode === "tailTime" || (range.mode === "fixed" && xAxisId !== "step")) &&
    !isLiveChartTimeXAxisId(xAxisId)
  ) {
    return { mode: "follow" };
  }
  return range;
}

export function liveChartInitialRange(
  range: ChartRangePreference,
): { fromValue: number; toValue: number } | null {
  if (range.mode !== "fixed") return null;
  return {
    fromValue: Math.min(range.fromSI, range.toSI),
    toValue: Math.max(range.fromSI, range.toSI),
  };
}

export function liveChartRangesEqual(
  left: ChartRangePreference,
  right: ChartRangePreference,
): boolean {
  if (left.mode !== right.mode) return false;
  switch (left.mode) {
    case "follow":
    case "fullDecimated":
      return true;
    case "tailRows":
      return right.mode === "tailRows" && left.rows === right.rows;
    case "tailTime":
      return right.mode === "tailTime" && left.durationS === right.durationS;
    case "fixed":
      return right.mode === "fixed" && left.fromSI === right.fromSI && left.toSI === right.toSI;
  }
}

export function resolveLiveChartAxisAndRange(
  columnIds: readonly string[],
  requestedXAxisId: string,
  range: ChartRangePreference,
): { axisChanged: boolean; range: ChartRangePreference; xAxisId: string } {
  const xAxisId =
    columnIds.length > 0
      ? resolveLiveChartXAxisId(columnIds, requestedXAxisId)
      : requestedXAxisId;
  const axisChanged = xAxisId !== requestedXAxisId;
  const axisAliases =
    isLiveChartTimeXAxisId(xAxisId) && isLiveChartTimeXAxisId(requestedXAxisId);
  const rangeAfterAxisChange =
    axisChanged &&
    !axisAliases &&
    range.mode !== "follow" &&
    range.mode !== "tailRows" &&
    range.mode !== "fullDecimated"
      ? { mode: "follow" as const }
      : normalizeLiveChartRangeForXAxis(range, xAxisId);
  return {
    axisChanged,
    range: rangeAfterAxisChange,
    xAxisId,
  };
}

export function liveChartDescriptorDefaults(
  id: LiveChartPresetId,
): LiveChartDescriptorPreferences {
  const preset = liveChartPreset(id);
  return {
    displayUnits: {},
    liveMode: "following",
    range: { mode: "follow" },
    selectedSeriesIds: [...preset.defaultSeriesIds],
    targetPoints: 800,
    xAxisId: preset.xAxisId,
  };
}

/**
 * Default selected series for a preset, aware of unified table energy columns (LC-08)
 * so both `rows.bin` energy columns (`e_ex..e_total`) and legacy solver-history IDs resolve.
 */
export function liveChartDefaultSeriesForPreset(
  presetId: LiveChartPresetId,
  unifiedEnergyAvailable: boolean,
): readonly string[] {
  const base = liveChartPreset(presetId).defaultSeriesIds;
  if (presetId === "energy" && unifiedEnergyAvailable) {
    return [...TABLE_ENERGY_COLUMN_IDS, ...base];
  }
  return base;
}

export function buildLiveChartsTableQuery({
  columns,
  cursor,
  latestX,
  range,
  targetPoints,
  xAxisId,
}: {
  columns: readonly string[];
  cursor: number | undefined;
  latestX: number | null;
  range: ChartRangePreference;
  targetPoints: number;
  xAxisId: string;
}): LiveTableRowsQuery {
  const normalizedRange = normalizeLiveChartRangeForXAxis(range, xAxisId);
  const query = (patch: Partial<LiveTableRowsQuery> = {}): LiveTableRowsQuery => ({
    columns,
    cursor,
    decimation: "minmax_lttb",
    includeTail: true,
    limit: LIVE_CHART_TABLE_ROW_LIMIT,
    targetPoints,
    ...patch,
  });
  if (normalizedRange.mode === "tailRows") {
    // Tail rows is a bounded snapshot. A cursor would turn the requested
    // window into an append-only stream and let it grow past the user's N.
    return query({
      cursor: undefined,
      includeTail: true,
      limit: normalizedRange.rows,
      targetPoints: normalizedRange.rows,
    });
  }
  if (normalizedRange.mode === "tailTime" && isLiveChartTimeXAxisId(xAxisId) && latestX !== null) {
    // Keep the lower bound stable while new samples arrive. The previous
    // latestX is stale by the time an invalidation refetch runs, so carrying
    // it as toT would exclude the appended rows.
    return query({
      cursor: undefined,
      fromT: latestX - normalizedRange.durationS,
      includeTail: false,
      limit: LIVE_CHART_TABLE_ROW_LIMIT,
    });
  }
  if (normalizedRange.mode === "fixed") {
    if (xAxisId === "step") {
      // Step values are not row cursors. Fetch a bounded history snapshot and
      // apply the persisted value range locally; older history is not implied.
      return query({ cursor: undefined, includeTail: false, limit: 50_000 });
    }
    const from = Math.min(normalizedRange.fromSI, normalizedRange.toSI);
    const to = Math.max(normalizedRange.fromSI, normalizedRange.toSI);
    return isLiveChartTimeXAxisId(xAxisId)
      ? query({ cursor: undefined, fromT: from, includeTail: false, toT: to })
      : query();
  }
  if (normalizedRange.mode === "fullDecimated") {
    return query({ cursor: undefined, includeTail: false, limit: LIVE_CHART_TABLE_ROW_LIMIT });
  }
  return query();
}

export function compatibleLiveChartPanes(
  series: readonly { id: string; label: string; unit: string }[],
) {
  const grouped = new Map<string, string[]>();
  for (const item of series) {
    grouped.set(item.unit, [...(grouped.get(item.unit) ?? []), item.id]);
  }
  return [...grouped.entries()].map(([unit, seriesIds]) => ({
    label: unit === "1" ? "Dimensionless" : unit,
    seriesIds,
    unit,
  }));
}

/**
 * Derive clickable study stage timeline items & boundary markers from StageExecutionResource.
 * Maps stage boundaries onto step or time ranges when stage timing/steps are known.
 */
export function buildStageTimelineItems(
  execution: StageExecutionResource | null | undefined,
  xAxisId: string,
  xExtent: readonly [number, number] | null,
): LiveChartStageTimelineItem[] {
  if (!execution || !Array.isArray(execution.stages) || execution.stages.length === 0) {
    return [];
  }
  const isStep = xAxisId === "step";
  let runningStepStart = xExtent ? xExtent[0] : 0;
  return execution.stages.map((stage, idx) => {
    const kind = stage.kind ?? null;
    const rawLabel = stage.label?.trim() || formatStageKindTitle(kind, idx);
    const shortLabel = `S${idx + 1} ${rawLabel}`.slice(0, 22);
    const accentHue = stageHueForKind(kind);
    let xStart: number | null = null;
    let xEnd: number | null = null;

    if (isStep && typeof stage.completed_step === "number" && Number.isFinite(stage.completed_step)) {
      xStart = runningStepStart;
      xEnd = stage.completed_step;
      runningStepStart = stage.completed_step;
    } else if (
      !isStep &&
      typeof stage.time_to_tolerance_seconds === "number" &&
      Number.isFinite(stage.time_to_tolerance_seconds) &&
      stage.time_to_tolerance_seconds > 0
    ) {
      xStart = runningStepStart;
      xEnd = runningStepStart + stage.time_to_tolerance_seconds;
      runningStepStart = xEnd;
    }

    return {
      id: stage.stage_id,
      index: stage.index,
      label: `${idx + 1}. ${rawLabel}`,
      shortLabel,
      kind,
      status: stage.status,
      accentHue,
      xStart,
      xEnd,
    };
  });
}

function formatStageKindTitle(kind: string | null, idx: number): string {
  switch (kind) {
    case "relax":
      return "Relax";
    case "run":
      return "Run";
    case "hysteresis":
      return "Hysteresis";
    case "frequency_response":
      return "Frequency Response";
    case "fft_response":
      return "FFT Response";
    case "eigenmodes":
      return "Eigenmodes";
    default:
      return kind ? kind.replaceAll("_", " ") : `Stage ${idx + 1}`;
  }
}

function stageHueForKind(
  kind: string | null,
): LiveChartStageTimelineItem["accentHue"] {
  switch (kind) {
    case "relax":
      return "geometry";
    case "run":
      return "physics";
    case "hysteresis":
      return "physics";
    case "frequency_response":
    case "fft_response":
    case "eigenmodes":
      return "material";
    default:
      return "visualization";
  }
}

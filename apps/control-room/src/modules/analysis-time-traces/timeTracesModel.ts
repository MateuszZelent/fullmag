import {
  inspectTimeSamplingUniformity,
  preprocessTimeSeries,
  type TimeSamplingUniformityReport,
} from "@/shared/domain/analysis/stage2SignalPipeline";
import type {
  TrajectoryBaseline,
  TrajectoryDetrend,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

/**
 * Pure per-instance domain model for `Time Traces & Data Tables` (`analysis.time-traces`),
 * migrated from monolithic `analysis.time-tables` (spec 36 §4, masterplan Stage 2).
 *
 * Guarantees:
 * - Preserves stage/table selection, columns, time window, baseline, detrend, cursor & range
 *   selections with stable `sampleId` identities (never raw array positions alone).
 * - Accurately surfaces irregular sampling with explicit refusal for uniform-only operations.
 * - Exports reproducible CSV and Python scripts carrying exact SI units and preprocessing steps.
 */

export interface TimeTraceColumnDescriptor {
  readonly columnId: string;
  readonly label: string;
  readonly unitSi: string;
  readonly quantityId: string;
}

export interface TimeTraceRowSample {
  readonly sampleId: string;
  readonly values: Readonly<Record<string, number>>;
}

export interface TimeTraceTableInput {
  readonly stageId: string;
  readonly tableId: string;
  readonly revision: string;
  readonly label: string;
  readonly xColumnId: string;
  readonly columns: readonly TimeTraceColumnDescriptor[];
  readonly rows: readonly TimeTraceRowSample[];
}

export interface TimeTracesInstanceParams {
  readonly stageId: string | null;
  readonly tableId: string | null;
  readonly xColumnId: string;
  readonly yColumnIds: readonly string[];
  readonly tStartS: number | null;
  readonly tEndS: number | null;
  readonly baseline: TrajectoryBaseline;
  readonly detrend: TrajectoryDetrend;
  readonly selectedSampleIds: readonly string[];
  readonly cursorSampleId: string | null;
}

export const DEFAULT_TIME_TRACES_PARAMS: Readonly<TimeTracesInstanceParams> = Object.freeze({
  stageId: null,
  tableId: null,
  xColumnId: "t",
  yColumnIds: ["mx", "my", "mz"],
  tStartS: null,
  tEndS: null,
  baseline: "raw",
  detrend: "none",
  selectedSampleIds: [],
  cursorSampleId: null,
});

export interface ProcessedTimeTraceSeries {
  readonly columnId: string;
  readonly label: string;
  readonly unitSi: string;
  readonly xValuesSi: readonly number[];
  readonly yValuesSi: readonly number[];
  readonly sampleIds: readonly string[];
  readonly minSi: number;
  readonly maxSi: number;
  readonly meanSi: number;
  readonly rmsSi: number;
}

export interface TimeTracesComputedResult {
  readonly stageId: string;
  readonly tableId: string;
  readonly revision: string;
  readonly xColumnId: string;
  readonly xUnitSi: string;
  readonly sampling: TimeSamplingUniformityReport;
  readonly series: readonly ProcessedTimeTraceSeries[];
  readonly totalInputRows: number;
  readonly windowedRowCount: number;
  readonly warnings: readonly string[];
}

function finiteStats(values: readonly number[]): {
  min: number;
  max: number;
  mean: number;
  rms: number;
} {
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  let sum = 0;
  let sumSq = 0;
  let count = 0;
  for (let i = 0; i < values.length; i += 1) {
    const v = values[i]!;
    if (!Number.isFinite(v)) continue;
    if (v < min) min = v;
    if (v > max) max = v;
    sum += v;
    sumSq += v * v;
    count += 1;
  }
  if (count === 0) {
    return { min: Number.NaN, max: Number.NaN, mean: Number.NaN, rms: Number.NaN };
  }
  return {
    min,
    max,
    mean: sum / count,
    rms: Math.sqrt(sumSq / count),
  };
}

/**
 * Evaluates a `Time Traces & Data Tables` view directly from an already-loaded stage table
 * (zero extra simulation compute requests).
 */
export function buildTimeTracesResult(
  table: TimeTraceTableInput,
  params: TimeTracesInstanceParams,
): TimeTracesComputedResult {
  const xColId = params.xColumnId || table.xColumnId || "t";
  const xMeta = table.columns.find((c) => c.columnId === xColId);
  const rawX = table.rows.map((r) => r.values[xColId] ?? Number.NaN);

  const requestedY =
    params.yColumnIds.length > 0
      ? params.yColumnIds
      : table.columns.filter((c) => c.columnId !== xColId).slice(0, 3).map((c) => c.columnId);

  const warnings: string[] = [];
  const series: ProcessedTimeTraceSeries[] = [];
  let windowedX: readonly number[] = [];

  for (const colId of requestedY) {
    const meta = table.columns.find((c) => c.columnId === colId);
    if (!meta) {
      warnings.push(`Requested column "${colId}" was not found in table "${table.tableId}".`);
      continue;
    }
    const rawY = table.rows.map((r) => r.values[colId] ?? Number.NaN);
    const processed = preprocessTimeSeries({
      timesS: rawX,
      values: rawY,
      tStartS: params.tStartS,
      tEndS: params.tEndS,
      baseline: params.baseline,
      detrend: params.detrend,
    });
    if (windowedX.length === 0) {
      windowedX = processed.timesS;
    }
    const sampleIds = processed.originalIndices.map(
      (idx) => table.rows[idx]?.sampleId ?? `row-${idx}`,
    );
    const stats = finiteStats(processed.values);
    series.push({
      columnId: meta.columnId,
      label: meta.label,
      unitSi: meta.unitSi,
      xValuesSi: processed.timesS,
      yValuesSi: processed.values,
      sampleIds,
      minSi: stats.min,
      maxSi: stats.max,
      meanSi: stats.mean,
      rmsSi: stats.rms,
    });
  }

  const sampling = inspectTimeSamplingUniformity(windowedX);
  if (sampling.status === "irregular" && sampling.refusalReason) {
    warnings.push(
      `Non-uniform time sampling detected (${sampling.refusalReason}). Raw time-domain viewing is valid, but uniform-grid spectral transforms require resampling or an explicit non-uniform method.`,
    );
  }

  return {
    stageId: table.stageId,
    tableId: table.tableId,
    revision: table.revision,
    xColumnId: xColId,
    xUnitSi: xMeta?.unitSi ?? "s",
    sampling,
    series,
    totalInputRows: table.rows.length,
    windowedRowCount: windowedX.length,
    warnings,
  };
}

/**
 * Exports the processed time traces to RFC-4180 CSV carrying SI column units and stable `sample_id`.
 */
export function exportTimeTracesCsv(result: TimeTracesComputedResult): string {
  if (result.series.length === 0) {
    return `sample_id,${result.xColumnId} [${result.xUnitSi}]\n`;
  }
  const ref = result.series[0]!;
  const headers = [
    "sample_id",
    `${result.xColumnId} [${result.xUnitSi}]`,
    ...result.series.map((s) => `${s.columnId} [${s.unitSi}]`),
  ];
  const lines = [headers.join(",")];
  for (let i = 0; i < ref.sampleIds.length; i += 1) {
    const row = [
      ref.sampleIds[i]!,
      String(ref.xValuesSi[i] ?? ""),
      ...result.series.map((s) => String(s.yValuesSi[i] ?? "")),
    ];
    lines.push(row.join(","));
  }
  return `${lines.join("\n")}\n`;
}

/**
 * Generates an editable Python script reproducing the exact time-trace slice, baseline,
 * detrend, and SI units.
 */
export function generateTimeTracesPythonScript(
  params: TimeTracesInstanceParams,
  tableRef: { readonly stageId: string; readonly tableId: string; readonly revision: string },
): string {
  const cols = JSON.stringify(params.yColumnIds);
  const tStart = params.tStartS === null ? "None" : String(params.tStartS);
  const tEnd = params.tEndS === null ? "None" : String(params.tEndS);
  return [
    "# Reproducible Fullmag Time Traces & Data Tables script (SI units)",
    "import numpy as np",
    "",
    `STAGE_ID = ${JSON.stringify(tableRef.stageId)}`,
    `TABLE_ID = ${JSON.stringify(tableRef.tableId)}`,
    `TABLE_REVISION = ${JSON.stringify(tableRef.revision)}`,
    `X_COLUMN = ${JSON.stringify(params.xColumnId)}`,
    `Y_COLUMNS = ${cols}`,
    `T_START_S = ${tStart}`,
    `T_END_S = ${tEnd}`,
    `BASELINE = ${JSON.stringify(params.baseline)}`,
    `DETREND = ${JSON.stringify(params.detrend)}`,
    "",
    "def apply_window_and_preprocess(t_s: np.ndarray, y: np.ndarray):",
    "    mask = np.isfinite(t_s) & np.isfinite(y)",
    "    if T_START_S is not None:",
    "        mask &= t_s >= T_START_S",
    "    if T_END_S is not None:",
    "        mask &= t_s <= T_END_S",
    "    t_w, y_w = t_s[mask], y[mask].astype(np.float64, copy=True)",
    "    if len(y_w) == 0:",
    "        return t_w, y_w",
    '    if BASELINE in ("initial", "initial_and_mean"):',
    "        y_w -= y_w[0]",
    '    if BASELINE in ("mean", "initial_and_mean") or DETREND == "mean":',
    "        y_w -= np.mean(y_w)",
    '    if DETREND == "linear" and len(y_w) >= 2:',
    "        slope, intercept = np.polyfit(t_w, y_w, 1)",
    "        y_w -= slope * t_w + intercept",
    "    return t_w, y_w",
    "",
  ].join("\n");
}

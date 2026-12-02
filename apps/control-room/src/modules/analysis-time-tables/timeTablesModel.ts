import type { EChartsOption } from "echarts";

import {
  derivedDatasetRegistry,
  type ActiveResultFieldPlane,
  type ActiveResultFieldRef,
  type AnalysisContextStore,
  type AnalysisSource,
  type AnalyzeSpatialQuantityOption,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import type {
  TableColumnMeta,
  TableListResource,
  TableResource,
  TableRowsResource,
} from "@/kernel/api/apiTypes";
import {
  minMaxFinite,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import type {
  ComplexModeVector,
  ModeComponentSelector,
} from "@/shared/domain/analysis/modeDiagnostics";
import {
  fetchRunScopedTableRows,
  fetchTrajectoryFrame,
  inspectTrajectory,
  listRunScopedTables,
  scanTrajectoryFolder,
  type TrajectoryFrameResponse,
  type TrajectoryInspectResponse,
  type TrajectoryPostprocessingClient,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type TimeTablesPresetId = "m_t" | "m_norm" | "energies" | "dynamics" | "custom";
export type TimeTablesAxisLayout = "single" | "dual-unit" | "split-panes";
export type TimeTablesSpatialComponent = "x" | "y" | "z" | "norm";

export interface TimeTablesColumnMeta {
  readonly column_id: string;
  readonly quantity_id: string;
  readonly label: string;
  readonly unit: string;
  readonly dimension: string;
  readonly component?: string | null;
  readonly virtual?: boolean;
}

export interface TimeTablesTableData {
  readonly tableId: string;
  readonly sourceId: string;
  readonly sourceLabel: string;
  readonly origin: "disk-table" | "live-session" | "trajectory-mean" | "demo";
  readonly totalRows: number;
  readonly decimated: boolean;
  readonly columns: readonly TimeTablesColumnMeta[];
  readonly rows: readonly (readonly number[])[];
}

export interface TimeTablesOverlayTable {
  readonly sourceId: string;
  readonly sourceLabel: string;
  readonly table: TimeTablesTableData;
}

export interface TimeTablesSeriesStats {
  readonly columnId: string;
  readonly label: string;
  readonly unit: string;
  readonly sourceLabel: string;
  readonly count: number;
  readonly initial: number;
  readonly final: number;
  readonly min: number;
  readonly max: number;
  readonly mean: number;
  readonly rms: number;
  readonly delta: number;
}

export interface TimeTablesTrajectoryInfo {
  readonly path: string;
  readonly arrayName: string;
  readonly totalFrames: number;
  readonly dtS: number;
  readonly cellSizeM: readonly [number, number, number];
  readonly gridShape: readonly [number, number, number];
  readonly timeS: readonly number[];
  readonly syntheticDemo?: boolean;
}

export interface TimeTablesViewSettings {
  readonly selectedTableId: string | null;
  readonly xColumnId: string;
  readonly yColumnIds: readonly string[];
  readonly activePreset: TimeTablesPresetId;
  readonly axisLayout: TimeTablesAxisLayout;
  readonly showDerivative: boolean;
  readonly baselineSubtract: boolean;
  readonly logY: boolean;
  readonly showMarkers: boolean;
  readonly showDataPreview: boolean;
  readonly showCompareOverlays: boolean;
  readonly activeFrameIndex: number;
  readonly playing: boolean;
  readonly playbackFps: number;
  readonly spatialComponent: TimeTablesSpatialComponent;
  readonly spatialPlane: ActiveResultFieldPlane;
  readonly showSpatialArrows: boolean;
}

export interface TimeTablesLoadedSnapshot {
  readonly availableTables: readonly TableResource[];
  readonly activeTable: TimeTablesTableData | null;
  readonly overlays: readonly TimeTablesOverlayTable[];
  readonly trajectory: TimeTablesTrajectoryInfo | null;
  readonly activeFrame: TrajectoryFrameResponse | null;
  readonly spatialQuantities: readonly AnalyzeSpatialQuantityOption[];
}

export const DEFAULT_TIME_TABLES_SETTINGS: TimeTablesViewSettings = {
  selectedTableId: null,
  xColumnId: "t",
  yColumnIds: ["mx", "my", "mz"],
  activePreset: "m_t",
  axisLayout: "dual-unit",
  showDerivative: false,
  baselineSubtract: false,
  logY: false,
  showMarkers: false,
  showDataPreview: false,
  showCompareOverlays: true,
  activeFrameIndex: 0,
  playing: false,
  playbackFps: 8,
  spatialComponent: "z",
  spatialPlane: "xy",
  showSpatialArrows: true,
};

type Listener = () => void;

export class TimeTablesViewStore {
  private settings: TimeTablesViewSettings = { ...DEFAULT_TIME_TABLES_SETTINGS };
  private snapshot: TimeTablesLoadedSnapshot = {
    availableTables: [],
    activeTable: null,
    overlays: [],
    trajectory: null,
    activeFrame: null,
    spatialQuantities: [],
  };
  private readonly listeners = new Set<Listener>();

  get(): TimeTablesViewSettings {
    return this.settings;
  }

  getSnapshot(): TimeTablesLoadedSnapshot {
    return this.snapshot;
  }

  patch(partial: Partial<TimeTablesViewSettings>): void {
    this.settings = { ...this.settings, ...partial };
    this.emit();
  }

  setSnapshot(partial: Partial<TimeTablesLoadedSnapshot>): void {
    this.snapshot = { ...this.snapshot, ...partial };
    this.emit();
  }

  reset(): void {
    this.settings = { ...DEFAULT_TIME_TABLES_SETTINGS };
    this.snapshot = {
      availableTables: [],
      activeTable: null,
      overlays: [],
      trajectory: null,
      activeFrame: null,
      spatialQuantities: [],
    };
    this.emit();
  }

  subscribe(listener: Listener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private emit(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

const viewStoresByContext = new WeakMap<AnalysisContextStore, TimeTablesViewStore>();

/**
 * Returns an isolated `TimeTablesViewStore` bound 1:1 to an `AnalysisContextStore`
 * instance so independent Analyze Studio tabs never share table selections or playback state.
 */
export function getTimeTablesViewStore(
  contextStore: AnalysisContextStore,
): TimeTablesViewStore {
  let existing = viewStoresByContext.get(contextStore);
  if (!existing) {
    existing = new TimeTablesViewStore();
    viewStoresByContext.set(contextStore, existing);
  }
  return existing;
}

export const defaultTimeTablesViewStore = new TimeTablesViewStore();

// ============================================================================
// Formatting & Column Classification
// ============================================================================

export function isTimeColumn(column: Pick<TimeTablesColumnMeta, "column_id" | "unit" | "dimension">): boolean {
  const id = column.column_id.toLowerCase();
  return (
    column.dimension === "time" ||
    column.unit === "s" ||
    id === "t" ||
    id === "time" ||
    id === "time_s" ||
    id === "pseudo_time_s"
  );
}

export function resolveTimeScale(maxAbsSeconds: number): { readonly scale: number; readonly unit: string } {
  if (!Number.isFinite(maxAbsSeconds) || maxAbsSeconds <= 0) {
    return { scale: 1e9, unit: "ns" };
  }
  if (maxAbsSeconds < 1e-10) return { scale: 1e12, unit: "ps" };
  if (maxAbsSeconds < 1e-6) return { scale: 1e9, unit: "ns" };
  if (maxAbsSeconds < 1e-3) return { scale: 1e6, unit: "µs" };
  if (maxAbsSeconds < 1) return { scale: 1e3, unit: "ms" };
  return { scale: 1, unit: "s" };
}

export function formatTimeSeconds(seconds: number): string {
  if (!Number.isFinite(seconds)) return "—";
  const abs = Math.abs(seconds);
  if (abs === 0) return "0 ns";
  if (abs < 1e-10) return `${(seconds * 1e12).toFixed(3)} ps`;
  if (abs < 1e-6) return `${(seconds * 1e9).toFixed(3)} ns`;
  if (abs < 1e-3) return `${(seconds * 1e6).toFixed(3)} µs`;
  if (abs < 1) return `${(seconds * 1e3).toFixed(3)} ms`;
  return `${seconds.toFixed(4)} s`;
}

export function formatScalarValue(value: number): string {
  if (!Number.isFinite(value)) return "—";
  const abs = Math.abs(value);
  if (abs === 0) return "0";
  if (abs >= 1e4 || abs < 1e-3) return value.toExponential(3);
  if (abs >= 100) return value.toFixed(2);
  if (abs >= 1) return value.toFixed(4);
  return value.toFixed(5);
}

export function formatAxisTick(value: number): string {
  if (!Number.isFinite(value)) return "";
  const abs = Math.abs(value);
  if (abs === 0) return "0";
  if (abs >= 1e4 || abs < 1e-3) return value.toExponential(1);
  if (abs >= 100) return value.toFixed(0);
  if (abs >= 1) return Number(value.toFixed(2)).toString();
  return Number(value.toFixed(3)).toString();
}

export type ColumnGroupId = "magnetization" | "energy" | "field" | "solver" | "other";

export function classifyColumnGroup(col: TimeTablesColumnMeta): ColumnGroupId {
  const id = col.column_id.toLowerCase();
  if (
    col.dimension === "normalized_magnetization" ||
    id === "mx" ||
    id === "my" ||
    id === "mz" ||
    id === "m_norm" ||
    id.endsWith(".mx") ||
    id.endsWith(".my") ||
    id.endsWith(".mz")
  ) {
    return "magnetization";
  }
  if (col.dimension === "energy" || id.startsWith("e_")) {
    return "energy";
  }
  if (
    col.dimension === "magnetic_field" ||
    col.dimension === "effective_field" ||
    id.startsWith("b_") ||
    id.startsWith("h_") ||
    id.includes("torque")
  ) {
    return "field";
  }
  if (
    col.dimension === "time" ||
    col.dimension === "count" ||
    col.dimension === "rate" ||
    id === "step" ||
    id === "dt" ||
    id.includes("dm_dt")
  ) {
    return "solver";
  }
  return "other";
}

export const COLUMN_GROUP_LABELS: Readonly<Record<ColumnGroupId, string>> = {
  magnetization: "Magnetization",
  energy: "Energies",
  field: "Fields & Torque",
  solver: "Time & Solver",
  other: "Other Scalars",
};

// ============================================================================
// Table Augmentation (Virtual `|m|`) & Preset Selection
// ============================================================================

export function augmentTableWithMagnetizationNorm(
  raw: TableRowsResource,
  meta: {
    readonly sourceId: string;
    readonly sourceLabel: string;
    readonly origin: TimeTablesTableData["origin"];
  },
): TimeTablesTableData {
  const baseColumns: TimeTablesColumnMeta[] = (raw.columns ?? []).map((col: TableColumnMeta) => ({
    column_id: col.column_id,
    quantity_id: col.quantity_id,
    label: col.label || col.column_id,
    unit: col.unit || "1",
    dimension: col.dimension || "scalar",
    component: col.component ?? null,
  }));

  const mxIdx = baseColumns.findIndex((c) => c.column_id === "mx");
  const myIdx = baseColumns.findIndex((c) => c.column_id === "my");
  const mzIdx = baseColumns.findIndex((c) => c.column_id === "mz");
  const hasNormAlready = baseColumns.some(
    (c) => c.column_id === "m_norm" || c.column_id === "|m|",
  );
  const canComputeNorm = mxIdx >= 0 && myIdx >= 0 && mzIdx >= 0 && !hasNormAlready;

  const columns: TimeTablesColumnMeta[] = canComputeNorm
    ? [
        ...baseColumns,
        {
          column_id: "m_norm",
          quantity_id: "m_norm",
          label: "|m|",
          unit: "1",
          dimension: "normalized_magnetization",
          component: "norm",
          virtual: true,
        },
      ]
    : baseColumns;

  const rawRows = raw.rows ?? [];
  const rows: number[][] = rawRows.map((row) => {
    if (!canComputeNorm) return [...row];
    const mx = row[mxIdx] ?? 0;
    const my = row[myIdx] ?? 0;
    const mz = row[mzIdx] ?? 0;
    const norm = Math.sqrt(mx * mx + my * my + mz * mz);
    return [...row, norm];
  });

  return {
    tableId: raw.table_id || "default",
    sourceId: meta.sourceId,
    sourceLabel: meta.sourceLabel,
    origin: meta.origin,
    totalRows: Number(raw.total_rows ?? rows.length),
    decimated: raw.decimation != null,
    columns,
    rows,
  };
}

export function buildTableFromTrajectoryInspect(
  inspect: TrajectoryInspectResponse,
  sourceId: string,
  sourceLabel: string,
): TimeTablesTableData {
  const times = inspect.time_s_preview ?? [];
  const [mxArr, myArr, mzArr] = inspect.mean_m_preview ?? [[], [], []];
  const n = Math.min(times.length, mxArr.length, myArr.length, mzArr.length);
  const columns: TimeTablesColumnMeta[] = [
    { column_id: "t", quantity_id: "t", label: "t", unit: "s", dimension: "time" },
    {
      column_id: "mx",
      quantity_id: "mx",
      label: "⟨mx⟩",
      unit: "1",
      dimension: "normalized_magnetization",
      component: "x",
    },
    {
      column_id: "my",
      quantity_id: "my",
      label: "⟨my⟩",
      unit: "1",
      dimension: "normalized_magnetization",
      component: "y",
    },
    {
      column_id: "mz",
      quantity_id: "mz",
      label: "⟨mz⟩",
      unit: "1",
      dimension: "normalized_magnetization",
      component: "z",
    },
    {
      column_id: "m_norm",
      quantity_id: "m_norm",
      label: "|⟨m⟩|",
      unit: "1",
      dimension: "normalized_magnetization",
      component: "norm",
      virtual: true,
    },
  ];
  const rows: number[][] = [];
  for (let i = 0; i < n; i += 1) {
    const mx = mxArr[i] ?? 0;
    const my = myArr[i] ?? 0;
    const mz = mzArr[i] ?? 0;
    rows.push([times[i] ?? 0, mx, my, mz, Math.sqrt(mx * mx + my * my + mz * mz)]);
  }
  return {
    tableId: `${inspect.selected_array}:mean_m`,
    sourceId,
    sourceLabel,
    origin: "trajectory-mean",
    totalRows: rows.length,
    decimated: false,
    columns,
    rows,
  };
}

export function resolvePresetColumns(
  table: TimeTablesTableData,
  preset: TimeTablesPresetId,
): { readonly xColumnId: string; readonly yColumnIds: readonly string[] } {
  const ids = table.columns.map((c) => c.column_id);
  const pickFirst = (candidates: readonly string[], fallback: string) =>
    candidates.find((id) => ids.includes(id)) ?? fallback;

  const defaultX = pickFirst(["t", "time", "time_s", "step"], ids[0] ?? "t");

  if (preset === "m_t") {
    const mag = ["mx", "my", "mz"].filter((id) => ids.includes(id));
    if (mag.length > 0) return { xColumnId: defaultX, yColumnIds: mag };
  }
  if (preset === "m_norm") {
    if (ids.includes("m_norm")) return { xColumnId: defaultX, yColumnIds: ["m_norm"] };
  }
  if (preset === "energies") {
    const energies = ids.filter(
      (id) =>
        id !== defaultX &&
        (id.toLowerCase().startsWith("e_") ||
          table.columns.find((c) => c.column_id === id)?.dimension === "energy"),
    );
    if (energies.length > 0) return { xColumnId: defaultX, yColumnIds: energies };
  }
  if (preset === "dynamics") {
    const dyn = [
      "max_dm_dt",
      "max_torque_T",
      "max_torque_Apm",
      "max_h_eff",
      "dt",
    ].filter((id) => ids.includes(id));
    if (dyn.length > 0) return { xColumnId: defaultX, yColumnIds: dyn };
  }

  // Fallback: pick first 3 numeric non-X columns
  const fallbackY = ids.filter((id) => id !== defaultX && id !== "step").slice(0, 3);
  return {
    xColumnId: defaultX,
    yColumnIds: fallbackY.length > 0 ? fallbackY : ids.slice(0, 1),
  };
}

export function reconcileSelectionForTable(
  table: TimeTablesTableData,
  current: TimeTablesViewSettings,
): { readonly xColumnId: string; readonly yColumnIds: readonly string[] } {
  const ids = new Set(table.columns.map((c) => c.column_id));
  const xValid = ids.has(current.xColumnId);
  const validY = current.yColumnIds.filter((id) => ids.has(id) && id !== current.xColumnId);
  if (xValid && validY.length > 0) {
    return { xColumnId: current.xColumnId, yColumnIds: validY };
  }
  return resolvePresetColumns(table, current.activePreset === "custom" ? "m_t" : current.activePreset);
}

// ============================================================================
// Signal Transformations & Series Statistics
// ============================================================================

export function extractXYTrace(
  table: TimeTablesTableData,
  xColumnId: string,
  yColumnId: string,
  options: {
    readonly xScale?: number;
    readonly baselineSubtract?: boolean;
    readonly showDerivative?: boolean;
    readonly logY?: boolean;
  } = {},
): [number, number][] {
  const xIdx = table.columns.findIndex((c) => c.column_id === xColumnId);
  const yIdx = table.columns.findIndex((c) => c.column_id === yColumnId);
  if (xIdx < 0 || yIdx < 0) return [];

  const xScale = options.xScale ?? 1;
  const rawX: number[] = [];
  const rawY: number[] = [];
  for (let i = 0; i < table.rows.length; i += 1) {
    const row = table.rows[i];
    if (!row) continue;
    const xv = row[xIdx];
    const yv = row[yIdx];
    if (xv !== undefined && yv !== undefined && Number.isFinite(xv) && Number.isFinite(yv)) {
      rawX.push(xv * xScale);
      rawY.push(yv);
    }
  }
  if (rawX.length === 0) return [];

  let values = rawY;
  if (options.baselineSubtract) {
    const y0 = rawY[0] ?? 0;
    values = rawY.map((v) => v - y0);
  }

  if (options.showDerivative && rawX.length >= 2) {
    const deriv = new Array<number>(rawX.length);
    for (let i = 0; i < rawX.length; i += 1) {
      const i0 = Math.max(0, i - 1);
      const i1 = Math.min(rawX.length - 1, i + 1);
      const dx = (rawX[i1]! - rawX[i0]!) / xScale; // derivative in native X units
      deriv[i] = Math.abs(dx) > 1e-30 ? (values[i1]! - values[i0]!) / dx : 0;
    }
    values = deriv;
  }

  const pts: [number, number][] = [];
  for (let i = 0; i < rawX.length; i += 1) {
    const yv = values[i]!;
    if (options.logY && yv <= 0) continue;
    if (Number.isFinite(yv)) {
      pts.push([rawX[i]!, yv]);
    }
  }
  return pts;
}

export function computeTableSeriesStats(
  tables: readonly TimeTablesTableData[],
  xColumnId: string,
  yColumnIds: readonly string[],
  options: {
    readonly baselineSubtract?: boolean;
    readonly showDerivative?: boolean;
  } = {},
): readonly TimeTablesSeriesStats[] {
  const stats: TimeTablesSeriesStats[] = [];
  for (const table of tables) {
    for (const yId of yColumnIds) {
      const col = table.columns.find((c) => c.column_id === yId);
      if (!col) continue;
      const pts = extractXYTrace(table, xColumnId, yId, {
        baselineSubtract: options.baselineSubtract,
        showDerivative: options.showDerivative,
      });
      if (pts.length === 0) continue;
      let min = Number.POSITIVE_INFINITY;
      let max = Number.NEGATIVE_INFINITY;
      let sum = 0;
      let sumSq = 0;
      for (let i = 0; i < pts.length; i += 1) {
        const v = pts[i]![1];
        if (v < min) min = v;
        if (v > max) max = v;
        sum += v;
        sumSq += v * v;
      }
      const initial = pts[0]![1];
      const final = pts[pts.length - 1]![1];
      stats.push({
        columnId: col.column_id,
        label: col.label,
        unit: options.showDerivative
          ? `${col.unit}/${table.columns.find((c) => c.column_id === xColumnId)?.unit ?? "x"}`
          : col.unit,
        sourceLabel: table.sourceLabel,
        count: pts.length,
        initial,
        final,
        min,
        max,
        mean: sum / pts.length,
        rms: Math.sqrt(sumSq / pts.length),
        delta: final - initial,
      });
    }
  }
  return stats;
}

// ============================================================================
// ECharts Option Builder (Single, Twin-Y Dual-Unit, and Synchronized Split Panes)
// ============================================================================

function seriesColorForColumn(
  columnId: string,
  index: number,
  palette: ResolvedChartThemePalette,
): string {
  const id = columnId.toLowerCase();
  if (id === "mx" || id.endsWith(".mx")) return palette.axisX;
  if (id === "my" || id.endsWith(".my")) return palette.axisY;
  if (id === "mz" || id.endsWith(".mz")) return palette.axisZ;
  if (id === "m_norm" || id === "|m|") return palette.accent;
  return palette.series[index % palette.series.length] ?? palette.accent;
}

function unitGroupKey(col: TimeTablesColumnMeta): string {
  const unit = col.unit && col.unit !== "1" ? col.unit : "";
  if (col.dimension === "normalized_magnetization") return "m (norm.)";
  if (col.dimension === "energy") return unit ? `Energy (${unit})` : "Energy (J)";
  if (col.dimension === "magnetic_field" || col.dimension === "effective_field") {
    return unit ? `Field (${unit})` : "Field";
  }
  return unit ? `${col.dimension} (${unit})` : col.dimension || "Value";
}

export function buildTimeTablesChartOption(input: {
  readonly primaryTable: TimeTablesTableData;
  readonly overlays: readonly TimeTablesOverlayTable[];
  readonly settings: TimeTablesViewSettings;
  readonly palette: ResolvedChartThemePalette;
  readonly activeFrameTimeS?: number | null;
}): EChartsOption {
  const { primaryTable, overlays, settings, palette, activeFrameTimeS } = input;
  const xCol =
    primaryTable.columns.find((c) => c.column_id === settings.xColumnId) ??
    primaryTable.columns[0];
  if (!xCol) return {};

  const xIdx = primaryTable.columns.indexOf(xCol);
  const xVals: number[] = [];
  for (let i = 0; i < primaryTable.rows.length; i += 1) {
    const v = primaryTable.rows[i]?.[xIdx];
    if (v !== undefined && Number.isFinite(v)) xVals.push(Math.abs(v));
  }
  const xRange = minMaxFinite(xVals);
  const isTime = isTimeColumn(xCol);
  const timeScale = isTime ? resolveTimeScale(xRange?.max ?? 0) : { scale: 1, unit: xCol.unit };
  const xAxisName =
    timeScale.unit && timeScale.unit !== "1"
      ? `${xCol.label} (${timeScale.unit})`
      : xCol.label;

  const selectedCols = settings.yColumnIds
    .map((id) => primaryTable.columns.find((c) => c.column_id === id))
    .filter((c): c is TimeTablesColumnMeta => c != null);

  if (selectedCols.length === 0) return {};

  // Group columns by physical unit family.
  const unitGroups: { key: string; cols: TimeTablesColumnMeta[] }[] = [];
  for (const col of selectedCols) {
    const key = unitGroupKey(col);
    const existing = unitGroups.find((g) => g.key === key);
    if (existing) {
      existing.cols.push(col);
    } else {
      unitGroups.push({ key, cols: [col] });
    }
  }

  const effectiveLayout: TimeTablesAxisLayout =
    settings.axisLayout === "split-panes" && unitGroups.length > 1
      ? "split-panes"
      : settings.axisLayout === "dual-unit" && unitGroups.length >= 2
        ? "dual-unit"
        : "single";

  const visibleOverlays = settings.showCompareOverlays ? overlays : [];
  const cursorX =
    isTime && activeFrameTimeS != null && Number.isFinite(activeFrameTimeS)
      ? activeFrameTimeS * timeScale.scale
      : null;
  const maxScaledX = (xRange?.max ?? 0) * timeScale.scale;
  const cursorNearLeft = cursorX != null && maxScaledX > 0 && cursorX < maxScaledX * 0.25;

  const buildSeriesEntry = (
    table: TimeTablesTableData,
    col: TimeTablesColumnMeta,
    colorIndex: number,
    axisIndex: number,
    isOverlay: boolean,
    attachCursor: boolean,
  ) => {
    const data = extractXYTrace(table, xCol.column_id, col.column_id, {
      xScale: timeScale.scale,
      baselineSubtract: settings.baselineSubtract,
      showDerivative: settings.showDerivative,
      logY: settings.logY,
    });
    const baseName = settings.showDerivative
      ? `d(${col.label})/d${xCol.label}`
      : settings.baselineSubtract
        ? `Δ${col.label}`
        : col.label;
    const name = isOverlay ? `${baseName} · ${table.sourceLabel}` : baseName;
    const color = seriesColorForColumn(col.column_id, colorIndex, palette);

    return {
      name,
      type: "line" as const,
      xAxisIndex: effectiveLayout === "split-panes" ? axisIndex : 0,
      yAxisIndex: axisIndex,
      showSymbol: settings.showMarkers || data.length <= 24,
      symbolSize: settings.showMarkers ? 5 : 4,
      smooth: false,
      sampling: "lttb" as const,
      lineStyle: {
        width: isOverlay ? 1.5 : 2,
        type: isOverlay ? ("dashed" as const) : ("solid" as const),
        color,
        opacity: isOverlay ? 0.8 : 1,
      },
      itemStyle: { color },
      data,
      ...(attachCursor && cursorX != null
        ? {
            markLine: {
              symbol: ["none", "none"],
              silent: true,
              animation: false,
              lineStyle: {
                color: palette.warning,
                width: 1.5,
                type: "dashed" as const,
              },
              label: {
                show: true,
                position: "insideEndTop" as const,
                rotate: 0,
                align: cursorNearLeft ? ("left" as const) : ("right" as const),
                distance: 6,
                formatter: `t = ${formatTimeSeconds(activeFrameTimeS!)}`,
                color: palette.warning,
                backgroundColor: palette.panelBackground,
                borderColor: palette.warning,
                borderWidth: 1,
                borderRadius: 3,
                padding: [2, 5],
                fontFamily: palette.monoFontFamily,
                fontSize: 10,
              },
              data: [{ xAxis: cursorX }],
            },
          }
        : {}),
    };
  };

  if (effectiveLayout === "split-panes") {
    const paneCount = Math.min(unitGroups.length, 3);
    const activeGroups = unitGroups.slice(0, paneCount);
    const topPct = 13;
    const bottomPct = 16;
    const gapPct = 9;
    const availPct = 100 - topPct - bottomPct - gapPct * (paneCount - 1);
    const paneHeightPct = availPct / paneCount;

    const grids = activeGroups.map((_, idx) => ({
      left: 74,
      right: 22,
      top: `${(topPct + idx * (paneHeightPct + gapPct)).toFixed(1)}%`,
      height: `${paneHeightPct.toFixed(1)}%`,
    }));

    const xAxes = activeGroups.map((_, idx) => ({
      type: "value" as const,
      gridIndex: idx,
      name: idx === paneCount - 1 ? xAxisName : "",
      nameLocation: "middle" as const,
      nameGap: 24,
      scale: true,
      axisLine: { lineStyle: { color: palette.borderControl } },
      axisLabel: {
        show: idx === paneCount - 1,
        color: palette.textMuted,
        fontFamily: palette.monoFontFamily,
        fontSize: 11,
        formatter: formatAxisTick,
      },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
    }));

    const yAxes = activeGroups.map((group, idx) => ({
      type: (settings.logY ? "log" : "value") as "log" | "value",
      gridIndex: idx,
      name: settings.showDerivative ? `d/d${xCol.label} ${group.key}` : group.key,
      nameGap: 10,
      nameTextStyle: { color: palette.textSecondary, fontSize: 11, align: "left" as const },
      scale: true,
      axisLine: { show: true, lineStyle: { color: palette.borderControl } },
      axisLabel: {
        color: palette.textMuted,
        fontFamily: palette.monoFontFamily,
        fontSize: 10,
        formatter: formatAxisTick,
      },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
    }));

    const series: NonNullable<EChartsOption["series"]> = [];
    let colorCounter = 0;
    activeGroups.forEach((group, gIdx) => {
      group.cols.forEach((col, cIdx) => {
        series.push(
          buildSeriesEntry(primaryTable, col, colorCounter, gIdx, false, cIdx === 0),
        );
        for (const overlay of visibleOverlays) {
          if (overlay.table.columns.some((c) => c.column_id === col.column_id)) {
            series.push(
              buildSeriesEntry(overlay.table, col, colorCounter, gIdx, true, false),
            );
          }
        }
        colorCounter += 1;
      });
    });

    return {
      animation: false,
      backgroundColor: "transparent",
      axisPointer: { link: [{ xAxisIndex: "all" }] },
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 11 },
      },
      legend: {
        top: 2,
        right: 12,
        type: "scroll",
        textStyle: { color: palette.textSecondary, fontSize: 11 },
      },
      grid: grids,
      xAxis: xAxes,
      yAxis: yAxes,
      dataZoom: [
        { type: "inside", xAxisIndex: activeGroups.map((_, i) => i) },
        {
          type: "slider",
          xAxisIndex: activeGroups.map((_, i) => i),
          height: 18,
          bottom: 4,
          borderColor: palette.borderSubtle,
          textStyle: { color: palette.textMuted, fontSize: 10 },
        },
      ],
      series,
    };
  }

  // Single or Dual-Unit Twin-Y layout
  const useTwinY = effectiveLayout === "dual-unit" && unitGroups.length >= 2;
  const primaryGroupKey = unitGroups[0]!.key;
  const secondaryGroupKey = useTwinY ? unitGroups[1]!.key : null;

  const yAxes: NonNullable<EChartsOption["yAxis"]> = [
    {
      type: settings.logY ? "log" : "value",
      name: settings.showDerivative ? `d/d${xCol.label} ${primaryGroupKey}` : primaryGroupKey,
      nameGap: 14,
      nameTextStyle: { color: palette.textSecondary, fontSize: 11, align: "left" as const },
      scale: true,
      axisLine: { show: true, lineStyle: { color: palette.borderControl } },
      axisLabel: {
        color: palette.textMuted,
        fontFamily: palette.monoFontFamily,
        fontSize: 10,
        formatter: formatAxisTick,
      },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
    },
    ...(secondaryGroupKey
      ? [
          {
            type: (settings.logY ? "log" : "value") as "log" | "value",
            position: "right" as const,
            name: settings.showDerivative
              ? `d/d${xCol.label} ${secondaryGroupKey}`
              : secondaryGroupKey,
            nameGap: 14,
            nameTextStyle: { color: palette.textSecondary, fontSize: 11, align: "right" as const },
            scale: true,
            axisLine: { show: true, lineStyle: { color: palette.borderControl } },
            axisLabel: {
              color: palette.textMuted,
              fontFamily: palette.monoFontFamily,
              fontSize: 10,
              formatter: formatAxisTick,
            },
            splitLine: { show: false },
          },
        ]
      : []),
  ];

  const series: NonNullable<EChartsOption["series"]> = [];
  selectedCols.forEach((col, idx) => {
    const key = unitGroupKey(col);
    const axisIndex = useTwinY && key !== primaryGroupKey ? 1 : 0;
    series.push(buildSeriesEntry(primaryTable, col, idx, axisIndex, false, idx === 0));
    for (const overlay of visibleOverlays) {
      if (overlay.table.columns.some((c) => c.column_id === col.column_id)) {
        series.push(buildSeriesEntry(overlay.table, col, idx, axisIndex, true, false));
      }
    }
  });

  return {
    animation: false,
    backgroundColor: "transparent",
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 11 },
    },
    legend: {
      top: 4,
      right: 12,
      type: "scroll",
      textStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    grid: {
      left: 74,
      right: useTwinY ? 74 : 22,
      top: 56,
      bottom: 58,
    },
    xAxis: {
      type: "value",
      name: xAxisName,
      nameLocation: "middle",
      nameGap: 24,
      scale: true,
      axisLine: { lineStyle: { color: palette.borderControl } },
      axisLabel: {
        color: palette.textMuted,
        fontFamily: palette.monoFontFamily,
        fontSize: 11,
        formatter: formatAxisTick,
      },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
    },
    yAxis: yAxes,
    dataZoom: [
      { type: "inside", xAxisIndex: 0 },
      {
        type: "slider",
        xAxisIndex: 0,
        height: 18,
        bottom: 4,
        borderColor: palette.borderSubtle,
        textStyle: { color: palette.textMuted, fontSize: 10 },
      },
    ],
    series,
  };
}

// ============================================================================
// Spatial Magnetization Frame Bridge (Zero cross-plugin imports!)
// ============================================================================

export interface TimeFrameSpatialGridPayload {
  readonly kind: "fdm-grid";
  readonly nx: number;
  readonly ny: number;
  readonly nz: number;
  readonly bounds: readonly [number, number, number, number, number, number];
  readonly vector: ComplexModeVector;
  readonly label: string;
}

const VECTOR_COMPONENTS_TEMPLATE = [
  { value: "x", label: "x component" },
  { value: "y", label: "y component" },
  { value: "z", label: "z component" },
  { value: "magnitude", label: "Magnitude |v|" },
] as const;

const SCALAR_COMPONENTS_TEMPLATE = [
  { value: "magnitude", label: "Value", outputKind: "scalar" as const },
] as const;

const METADATA_ARRAY_NAMES = new Set([
  "t",
  "time",
  "time_s",
  "step",
  "steps",
  "mean_m",
  "mean",
  "coords",
  "coordinates",
  "positions",
  "mask",
  "region_id",
  "regions",
]);

function inferSpatialQuantityMeta(
  arrayName: string,
  shape: readonly number[],
  fallbackStem?: string,
): { readonly id: string; readonly label: string; readonly unit: string; readonly vector: boolean } {
  const leaf = arrayName.split("/").filter(Boolean).pop() ?? arrayName;
  const normalizedRaw = leaf.toLowerCase();
  const baseName =
    (normalizedRaw === "data" || normalizedRaw === "field" || normalizedRaw === "values") && fallbackStem
      ? fallbackStem.toLowerCase()
      : normalizedRaw;

  const lastDim = shape[shape.length - 1] ?? 1;
  const inferredVectorFromShape =
    shape.length >= 5 ? lastDim >= 3 : shape.length === 4 ? lastDim === 3 : false;

  if (baseName === "m" || baseName === "m_t" || baseName === "magnetization") {
    return { id: "m", label: "Magnetization", unit: "1", vector: true };
  }
  if (baseName === "b_ext" || baseName === "b_ext_t" || baseName === "bext") {
    return { id: "b_ext", label: "External Field", unit: "T", vector: true };
  }
  if (baseName === "b_eff" || baseName === "b_eff_t" || baseName === "beff") {
    return { id: "b_eff", label: "Effective Field", unit: "T", vector: true };
  }
  if (baseName === "b_demag" || baseName === "b_demag_t" || baseName === "bdemag") {
    return { id: "b_demag", label: "Demag Field", unit: "T", vector: true };
  }
  if (baseName === "b_exch" || baseName === "b_exch_t" || baseName === "b_ex") {
    return { id: "b_exch", label: "Exchange Field", unit: "T", vector: true };
  }
  if (baseName.startsWith("h_")) {
    return {
      id: baseName.replace(/_t$/, ""),
      label: baseName.replace(/_t$/, "").toUpperCase().replace("_", " "),
      unit: "A/m",
      vector: inferredVectorFromShape || true,
    };
  }
  if (
    baseName === "e_dens" ||
    baseName === "e_dens_t" ||
    baseName === "e_total_dens" ||
    baseName === "edens" ||
    baseName === "energy_density"
  ) {
    return { id: "e_dens", label: "Energy Density", unit: "J/m³", vector: false };
  }
  if (baseName.includes("dens") || baseName.startsWith("e_")) {
    const cleanId = baseName.replace(/_t$/, "");
    const label = cleanId
      .split("_")
      .map((part) => (part ? part[0]!.toUpperCase() + part.slice(1) : ""))
      .join(" ");
    return { id: cleanId, label, unit: "J/m³", vector: false };
  }
  if (baseName.includes("torque") || baseName.includes("dm_dt")) {
    const cleanId = baseName.replace(/_t$/, "");
    return { id: cleanId, label: cleanId, unit: "1/s", vector: true };
  }

  const cleanId = baseName.replace(/_t$/, "") || "field";
  const label = cleanId
    .split("_")
    .map((part) => (part ? part[0]!.toUpperCase() + part.slice(1) : ""))
    .join(" ");
  return {
    id: cleanId,
    label,
    unit: cleanId.startsWith("b_") ? "T" : "1",
    vector: inferredVectorFromShape,
  };
}

function fileStemOfPath(path: string): string {
  const leaf = path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? "";
  return leaf.replace(/\.(?:zarr\.zip|zarr|hdf5|h5)$/i, "");
}

/**
 * Discovers all spatial time-series quantities (e.g. `m`, `b_ext`, `e_dens`) stored
 * across one or more inspected `.zarr` / `.h5` trajectory stores so the shared 2D/3D
 * inspector can constrain its Quantity selector strictly to saved data available at
 * the active timestamp.
 */
export function discoverSpatialQuantities(
  primaryInspect: TrajectoryInspectResponse,
  siblingInspects: readonly TrajectoryInspectResponse[] = [],
): readonly AnalyzeSpatialQuantityOption[] {
  const allInspects = [primaryInspect, ...siblingInspects];
  const byId = new Map<string, AnalyzeSpatialQuantityOption>();

  for (const inspect of allInspects) {
    const stem = fileStemOfPath(inspect.path);
    const arrays =
      inspect.arrays.length > 0
        ? inspect.arrays
        : inspect.selected_array
          ? [{ name: inspect.selected_array, shape: [1, 1, 1, 1, 3], chunks: [], dtype: "f4", size_bytes: 0 }]
          : [];

    for (const arr of arrays) {
      const leaf = (arr.name.split("/").filter(Boolean).pop() ?? arr.name).toLowerCase();
      if (METADATA_ARRAY_NAMES.has(leaf)) continue;
      if (arr.shape.length < 3) continue;
      if (arr.shape.length === 3 && (arr.shape[1] ?? 0) <= 1) continue;

      const meta = inferSpatialQuantityMeta(arr.name, arr.shape, stem);
      if (byId.has(meta.id)) continue;
      byId.set(meta.id, {
        id: meta.id,
        label: meta.label,
        unit: meta.unit,
        vector: meta.vector,
        path: inspect.path,
        arrayName: arr.name,
        components: meta.vector ? [...VECTOR_COMPONENTS_TEMPLATE] : [...SCALAR_COMPONENTS_TEMPLATE],
      });
    }
  }

  // Keep Magnetization first when present for predictable default selection
  const list = Array.from(byId.values());
  list.sort((a, b) => {
    if (a.id === "m" && b.id !== "m") return -1;
    if (b.id === "m" && a.id !== "m") return 1;
    return 0;
  });
  return list;
}

export function buildSpatialGridPayloadFromFrame(
  frame: TrajectoryFrameResponse,
  quantity?: AnalyzeSpatialQuantityOption | null,
): TimeFrameSpatialGridPayload {
  const [nx, ny, nz] = frame.grid_shape;
  const [dx, dy, dz] = frame.cell_size_m;
  const total = Math.max(1, nx * ny * nz);
  const reX = new Float64Array(total);
  const imX = new Float64Array(total);
  const reY = new Float64Array(total);
  const imY = new Float64Array(total);
  const reZ = new Float64Array(total);
  const imZ = new Float64Array(total);

  const vecs = frame.vectors;
  const limit = Math.min(total, Math.floor(vecs.length / 3));
  for (let i = 0; i < limit; i += 1) {
    const base = i * 3;
    reX[i] = vecs[base] ?? 0;
    reY[i] = vecs[base + 1] ?? 0;
    reZ[i] = vecs[base + 2] ?? 0;
  }

  const symbol = quantity ? quantity.id : "m";
  return {
    kind: "fdm-grid",
    nx,
    ny,
    nz,
    bounds: [0, nx * dx, 0, ny * dy, 0, nz * dz],
    vector: { reX, imX, reY, imY, reZ, imZ },
    label: `${symbol}(r, t = ${formatTimeSeconds(frame.time_s)})`,
  };
}

export function publishSpatialFrameToContext(input: {
  readonly frame: TrajectoryFrameResponse;
  readonly sourceId: string;
  readonly component: TimeTablesSpatialComponent;
  readonly plane: ActiveResultFieldPlane;
  readonly showArrows: boolean;
  readonly quantity?: AnalyzeSpatialQuantityOption | null;
  readonly store: AnalysisContextStore;
  readonly registry?: DerivedDatasetRegistry;
}): ActiveResultFieldRef {
  const { frame, sourceId, component, plane, showArrows, quantity, store } = input;
  const registry = input.registry ?? derivedDatasetRegistry;
  const payload = buildSpatialGridPayloadFromFrame(frame, quantity);
  const quantityId = quantity?.id ?? "m";
  const leaseId = `time-frame:${sourceId}:${quantityId}:${frame.selected_array}:${frame.frame_index}`;
  registry.putPayload(leaseId, payload);

  const isScalar = quantity ? !quantity.vector : false;
  const componentSelector: ModeComponentSelector = isScalar
    ? "z"
    : component === "norm"
      ? "dominant"
      : component;

  const ref: ActiveResultFieldRef = {
    id: leaseId,
    sourceId,
    sourceKind: "saved-field",
    discretization: "fdm",
    label: `${payload.label} · Frame ${frame.frame_index + 1}/${frame.total_frames}`,
    quantityId,
    frameIndex: frame.frame_index,
    component: componentSelector,
    representation: !isScalar && component === "norm" ? "amplitude" : "phasor",
    plane,
    sliceFraction: 0.5,
    showNodes: false,
    showArrows: isScalar ? false : showArrows,
    payloadLeaseId: leaseId,
  };

  store.setActiveResultFieldRef(ref);
  store.setFocus({
    pointIndex: frame.frame_index,
  });
  return ref;
}

// ============================================================================
// Sessionless Data Loaders
// ============================================================================

export interface TimeTablesLoadDeps {
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly quantity?: AnalyzeSpatialQuantityOption | null;
}

function isTableFilePath(path: string): boolean {
  const lower = path.trim().toLowerCase();
  return (
    lower.endsWith(".csv") ||
    lower.endsWith(".tsv") ||
    lower.endsWith(".txt") ||
    lower.endsWith(".json")
  );
}

function isTrajectoryPath(path: string): boolean {
  const lower = path.trim().toLowerCase();
  return (
    lower.endsWith(".zarr") ||
    lower.endsWith(".zarr.zip") ||
    lower.endsWith(".h5") ||
    lower.endsWith(".hdf5")
  );
}

function trajectoryInfoFromInspect(inspect: TrajectoryInspectResponse): TimeTablesTrajectoryInfo | null {
  const primary =
    inspect.arrays.find((a) => a.name === inspect.selected_array) ?? inspect.arrays[0];
  if (!primary || primary.shape.length === 0) return null;
  const totalFrames = Math.max(1, primary.shape[0] ?? 1);
  const nx = primary.shape.length >= 4 ? Math.max(1, primary.shape[1] ?? 1) : 1;
  const ny = primary.shape.length >= 4 ? Math.max(1, primary.shape[2] ?? 1) : 1;
  const nz = primary.shape.length >= 5 ? Math.max(1, primary.shape[3] ?? 1) : 1;
  const dtS = inspect.dt_s > 0 ? inspect.dt_s : 1e-12;
  const timeS =
    inspect.time_s_preview.length === totalFrames
      ? inspect.time_s_preview
      : Array.from({ length: totalFrames }, (_, i) => i * dtS);
  return {
    path: inspect.path,
    arrayName: inspect.selected_array,
    totalFrames,
    dtS,
    cellSizeM: [
      inspect.cell_size_m[0] ?? 5e-9,
      inspect.cell_size_m[1] ?? 5e-9,
      inspect.cell_size_m[2] ?? 5e-9,
    ],
    gridShape: [nx, ny, nz],
    timeS,
  };
}

export async function loadTimeTablesForSource(
  source: AnalysisSource,
  preferredTableId: string | null,
  deps: TimeTablesLoadDeps = {},
  signal?: AbortSignal,
): Promise<{
  readonly availableTables: readonly TableResource[];
  readonly activeTable: TimeTablesTableData | null;
  readonly trajectory: TimeTablesTrajectoryInfo | null;
  readonly spatialQuantities: readonly AnalyzeSpatialQuantityOption[];
}> {
  const target = deps.client ?? { sessionless: true, ...deps.clientOptions };

  // 1) Standalone file (.csv/.tsv/.txt table OR .zarr/.h5 trajectory)
  if (source.kind === "standalone-file") {
    if (isTableFilePath(source.path)) {
      const listed: TableListResource = await listRunScopedTables(
        "file",
        { folder_path: source.path },
        target,
        { signal },
      );
      const chosenId =
        preferredTableId && listed.tables.some((t) => t.table_id === preferredTableId)
          ? preferredTableId
          : (listed.tables[0]?.table_id ?? "default");
      const rows = await fetchRunScopedTableRows(
        "file",
        chosenId,
        { folder_path: source.path, target_points: 4000 },
        target,
        { signal },
      );
      return {
        availableTables: listed.tables,
        activeTable: augmentTableWithMagnetizationNorm(rows, {
          sourceId: source.id,
          sourceLabel: source.label,
          origin: "disk-table",
        }),
        trajectory: null,
        spatialQuantities: [],
      };
    }

    const inspect = await inspectTrajectory(
      { path: source.path, array_name: source.arrayName ?? null },
      target,
      { signal },
    );
    const activeTable = buildTableFromTrajectoryInspect(inspect, source.id, source.label);
    const trajectory = trajectoryInfoFromInspect(inspect);
    const spatialQuantities = discoverSpatialQuantities(inspect);
    return {
      availableTables: [],
      activeTable,
      trajectory,
      spatialQuantities,
    };
  }

  // 2) Active Study or Saved Run (folder or durable run)
  if (source.kind === "active-study" || source.kind === "saved-run") {
    const runId = source.runId;
    const folderPath = source.kind === "saved-run" ? source.folderPath : undefined;
    const projectId = source.kind === "saved-run" ? source.projectId : undefined;

    let listed: TableListResource = { revision: 0, tables: [] };
    try {
      listed = await listRunScopedTables(
        runId,
        { folder_path: folderPath, project_id: projectId },
        target,
        { signal },
      );
    } catch {
      listed = { revision: 0, tables: [] };
    }

    let activeTable: TimeTablesTableData | null = null;
    if (listed.tables.length > 0) {
      const chosenId =
        preferredTableId && listed.tables.some((t) => t.table_id === preferredTableId)
          ? preferredTableId
          : listed.tables[0]!.table_id;
      const rows = await fetchRunScopedTableRows(
        runId,
        chosenId,
        { folder_path: folderPath, project_id: projectId, target_points: 4000 },
        target,
        { signal },
      );
      activeTable = augmentTableWithMagnetizationNorm(rows, {
        sourceId: source.id,
        sourceLabel: source.label,
        origin: source.kind === "active-study" && !folderPath ? "live-session" : "disk-table",
      });
    }

    // Also inspect all trajectory stores in the simulation folder (up to 6) for synchronized
    // multi-quantity 2D/3D playback (e.g. m, b_ext, e_dens stored in one or sibling stores).
    let trajectory: TimeTablesTrajectoryInfo | null = null;
    let spatialQuantities: readonly AnalyzeSpatialQuantityOption[] = [];
    if (folderPath) {
      try {
        const scanned = await scanTrajectoryFolder(
          { folder_path: folderPath, recursive: true },
          target,
          { signal },
        );
        const trajMembers = scanned.members
          .filter((m) => m.kind === "trajectory" || isTrajectoryPath(m.path))
          .slice(0, 6);
        if (trajMembers.length > 0) {
          const settled = await Promise.all(
            trajMembers.map(async (member) => {
              try {
                return await inspectTrajectory({ path: member.path }, target, { signal });
              } catch {
                return null;
              }
            }),
          );
          const inspects = settled.filter(
            (item): item is TrajectoryInspectResponse => item != null,
          );
          if (inspects.length > 0) {
            const primaryIdx = Math.max(
              0,
              inspects.findIndex((ins) =>
                ins.arrays.some((a) => {
                  const n = (a.name.split("/").pop() ?? a.name).toLowerCase();
                  return n === "m" || n === "m_t" || n === "magnetization";
                }),
              ),
            );
            const primaryInspect = inspects[primaryIdx]!;
            const siblingInspects = inspects.filter((_, idx) => idx !== primaryIdx);
            trajectory = trajectoryInfoFromInspect(primaryInspect);
            spatialQuantities = discoverSpatialQuantities(primaryInspect, siblingInspects);
            if (!activeTable) {
              activeTable = buildTableFromTrajectoryInspect(primaryInspect, source.id, source.label);
            }
          }
        }
      } catch {
        // Optional trajectory enrichment; table plots remain fully usable without it.
      }
    }

    return {
      availableTables: listed.tables,
      activeTable,
      trajectory,
      spatialQuantities,
    };
  }

  // 3) Folder Batch (load first member as primary)
  const firstMember = source.memberPaths[0];
  if (!firstMember) {
    return { availableTables: [], activeTable: null, trajectory: null, spatialQuantities: [] };
  }
  const memberSource: AnalysisSource = isTrajectoryPath(firstMember)
    ? {
        kind: "standalone-file",
        id: `${source.id}:member:0`,
        path: firstMember,
        format: firstMember.toLowerCase().endsWith(".h5") || firstMember.toLowerCase().endsWith(".hdf5")
          ? "hdf5"
          : firstMember.toLowerCase().endsWith(".zarr.zip")
            ? "zarr_zip"
            : "zarr_v2",
        label: source.label,
      }
    : {
        kind: "saved-run",
        id: `${source.id}:member:0`,
        runId: "batch-member-0",
        folderPath: firstMember,
        label: source.label,
      };

  return loadTimeTablesForSource(memberSource, preferredTableId, deps, signal);
}

export async function loadTrajectoryFrameForInfo(
  trajectory: TimeTablesTrajectoryInfo,
  frameIndex: number,
  deps: TimeTablesLoadDeps = {},
  signal?: AbortSignal,
): Promise<TrajectoryFrameResponse> {
  const clamped = Math.max(0, Math.min(trajectory.totalFrames - 1, Math.floor(frameIndex)));
  const selectedQuantity = deps.quantity ?? null;
  if (trajectory.syntheticDemo) {
    return createSyntheticDemoTrajectoryFrame(
      clamped,
      trajectory.totalFrames,
      selectedQuantity?.id ?? "m",
    );
  }
  const target = deps.client ?? { sessionless: true, ...deps.clientOptions };
  return fetchTrajectoryFrame(
    {
      path: selectedQuantity?.path ?? trajectory.path,
      array_name: selectedQuantity?.arrayName ?? trajectory.arrayName,
      frame_index: clamped,
    },
    target,
    { signal },
  );
}

// ============================================================================
// CSV Export
// ============================================================================

export function exportPlottedTableCsv(
  table: TimeTablesTableData,
  xColumnId: string,
  yColumnIds: readonly string[],
  options: {
    readonly baselineSubtract?: boolean;
    readonly showDerivative?: boolean;
  } = {},
): string {
  const xCol = table.columns.find((c) => c.column_id === xColumnId);
  const yCols = yColumnIds
    .map((id) => table.columns.find((c) => c.column_id === id))
    .filter((c): c is TimeTablesColumnMeta => c != null);
  if (!xCol || yCols.length === 0) return "";

  const header = [
    xCol.unit && xCol.unit !== "1" ? `${xCol.column_id} (${xCol.unit})` : xCol.column_id,
    ...yCols.map((c) => {
      const prefix = options.showDerivative
        ? `d_${c.column_id}_d_${xCol.column_id}`
        : options.baselineSubtract
          ? `delta_${c.column_id}`
          : c.column_id;
      return c.unit && c.unit !== "1" ? `${prefix} (${c.unit})` : prefix;
    }),
  ];

  const traces = yCols.map((c) =>
    extractXYTrace(table, xCol.column_id, c.column_id, {
      baselineSubtract: options.baselineSubtract,
      showDerivative: options.showDerivative,
    }),
  );
  const rowCount = traces[0]?.length ?? 0;
  const lines = [header.join(",")];
  for (let i = 0; i < rowCount; i += 1) {
    const xVal = traces[0]![i]?.[0];
    if (xVal === undefined) continue;
    const cells = [
      String(xVal),
      ...traces.map((tr) => {
        const yv = tr[i]?.[1];
        return yv !== undefined && Number.isFinite(yv) ? String(yv) : "";
      }),
    ];
    lines.push(cells.join(","));
  }
  return lines.join("\n");
}

// ============================================================================
// Explicit Interactive Demo (Damped LLG Precession + 2D Vortex Relaxation)
// ============================================================================

export function createSyntheticDemoTimeTable(): {
  readonly table: TimeTablesTableData;
  readonly trajectory: TimeTablesTrajectoryInfo;
  readonly initialFrame: TrajectoryFrameResponse;
  readonly spatialQuantities: readonly AnalyzeSpatialQuantityOption[];
} {
  const nFrames = 64;
  const dtS = 20e-12; // 20 ps steps -> 1.26 ns total
  const omega = 2 * Math.PI * 5.2e9; // 5.2 GHz Larmor precession
  const tau = 0.55e-9; // Gilbert damping envelope
  const columns: TimeTablesColumnMeta[] = [
    { column_id: "step", quantity_id: "step", label: "step", unit: "1", dimension: "count" },
    { column_id: "t", quantity_id: "t", label: "t", unit: "s", dimension: "time" },
    { column_id: "mx", quantity_id: "mx", label: "mx", unit: "1", dimension: "normalized_magnetization", component: "x" },
    { column_id: "my", quantity_id: "my", label: "my", unit: "1", dimension: "normalized_magnetization", component: "y" },
    { column_id: "mz", quantity_id: "mz", label: "mz", unit: "1", dimension: "normalized_magnetization", component: "z" },
    { column_id: "m_norm", quantity_id: "m_norm", label: "|m|", unit: "1", dimension: "normalized_magnetization", component: "norm", virtual: true },
    { column_id: "e_ex", quantity_id: "e_ex", label: "E ex", unit: "J", dimension: "energy" },
    { column_id: "e_demag", quantity_id: "e_demag", label: "E demag", unit: "J", dimension: "energy" },
    { column_id: "e_ext", quantity_id: "e_ext", label: "E ext", unit: "J", dimension: "energy" },
    { column_id: "e_total", quantity_id: "e_total", label: "E total", unit: "J", dimension: "energy" },
    { column_id: "max_dm_dt", quantity_id: "max_dm_dt", label: "max dm/dt", unit: "1/s", dimension: "rate" },
  ];

  const rows: number[][] = [];
  const timeS: number[] = [];
  for (let i = 0; i < nFrames; i += 1) {
    const t = i * dtS;
    timeS.push(t);
    const env = Math.exp(-t / tau);
    const theta = 0.65 * env;
    const phi = omega * t;
    const mx = Math.sin(theta) * Math.cos(phi);
    const my = Math.sin(theta) * Math.sin(phi);
    const mz = Math.cos(theta);
    const mNorm = Math.sqrt(mx * mx + my * my + mz * mz);
    const eEx = 1.4e-18 * env * env;
    const eDemag = 6.2e-18 * (0.25 + 0.75 * env * env);
    const eExt = -9.5e-18 * mz;
    const eTotal = eEx + eDemag + eExt;
    const maxDmDt = omega * Math.sin(theta) + 0.15e9 * env;
    rows.push([i * 10, t, mx, my, mz, mNorm, eEx, eDemag, eExt, eTotal, maxDmDt]);
  }

  const table: TimeTablesTableData = {
    tableId: "demo_llg_precession",
    sourceId: "demo:llg-precession",
    sourceLabel: "Demo LLG Precession (5.2 GHz)",
    origin: "demo",
    totalRows: nFrames,
    decimated: false,
    columns,
    rows,
  };

  const trajectory: TimeTablesTrajectoryInfo = {
    path: "demo://llg-precession.zarr",
    arrayName: "m_t",
    totalFrames: nFrames,
    dtS,
    cellSizeM: [4e-9, 4e-9, 5e-9],
    gridShape: [24, 24, 1],
    timeS,
    syntheticDemo: true,
  };

  const spatialQuantities: readonly AnalyzeSpatialQuantityOption[] = [
    {
      id: "m",
      label: "Magnetization",
      unit: "1",
      vector: true,
      path: trajectory.path,
      arrayName: "m_t",
      components: [...VECTOR_COMPONENTS_TEMPLATE],
    },
    {
      id: "b_ext",
      label: "External Field",
      unit: "T",
      vector: true,
      path: trajectory.path,
      arrayName: "b_ext",
      components: [...VECTOR_COMPONENTS_TEMPLATE],
    },
    {
      id: "e_dens",
      label: "Energy Density",
      unit: "J/m³",
      vector: false,
      path: trajectory.path,
      arrayName: "e_dens",
      components: [...SCALAR_COMPONENTS_TEMPLATE],
    },
  ];

  return {
    table,
    trajectory,
    initialFrame: createSyntheticDemoTrajectoryFrame(0, nFrames, "m"),
    spatialQuantities,
  };
}

export function createSyntheticDemoTrajectoryFrame(
  frameIndex: number,
  totalFrames = 64,
  quantityId = "m",
): TrajectoryFrameResponse {
  const nx = 24;
  const ny = 24;
  const nz = 1;
  const dtS = 20e-12;
  const t = frameIndex * dtS;
  const omega = 2 * Math.PI * 5.2e9;
  const tau = 0.55e-9;
  const env = Math.exp(-t / tau);
  const vectors = new Array<number>(nx * ny * nz * 3);
  let sumX = 0;
  let sumY = 0;
  let sumZ = 0;

  for (let iy = 0; iy < ny; iy += 1) {
    const nyCoord = (iy / (ny - 1)) * 2 - 1;
    for (let ix = 0; ix < nx; ix += 1) {
      const nxCoord = (ix / (nx - 1)) * 2 - 1;
      const r = Math.sqrt(nxCoord * nxCoord + nyCoord * nyCoord);
      const base = (iy * nx + ix) * 3;
      let vx = 0;
      let vy = 0;
      let vz = 0;

      if (quantityId === "b_ext") {
        // Spatial antenna RF excitation + static Zeeman bias field (T)
        const rfAmp = 0.015 * Math.exp(-1.5 * nxCoord * nxCoord);
        vx = rfAmp * Math.cos(omega * t - 2.2 * nxCoord);
        vy = rfAmp * Math.sin(omega * t + 1.1 * nyCoord);
        vz = 0.12 + 0.012 * Math.cos(Math.PI * nyCoord);
      } else if (quantityId === "e_dens") {
        // Scalar energy density (J/m^3), packed into Z channel matching backend nc=1
        const spatialWave = Math.cos(2.4 * r - omega * t * 0.5) * env;
        vz = 4.5e4 * (0.35 + 0.65 * Math.exp(-1.8 * r * r)) + 2.2e4 * spatialWave;
      } else {
        const spatialMod = Math.cos(0.9 * r) * env;
        const theta = Math.max(0.02, 0.72 * Math.abs(spatialMod));
        const phi = omega * t + 1.4 * r + Math.atan2(nyCoord, nxCoord) * 0.35;
        vx = Math.sin(theta) * Math.cos(phi);
        vy = Math.sin(theta) * Math.sin(phi);
        vz = Math.cos(theta);
      }

      vectors[base] = vx;
      vectors[base + 1] = vy;
      vectors[base + 2] = vz;
      sumX += vx;
      sumY += vy;
      sumZ += vz;
    }
  }

  const count = nx * ny * nz;
  return {
    format: "zarr_v2",
    path: "demo://llg-precession.zarr",
    selected_array: quantityId === "m" ? "m_t" : quantityId,
    frame_index: frameIndex,
    total_frames: totalFrames,
    time_s: t,
    dt_s: dtS,
    grid_shape: [nx, ny, nz],
    source_grid_shape: [nx, ny, nz],
    cell_size_m: [4e-9, 4e-9, 5e-9],
    mean_m: [sumX / count, sumY / count, sumZ / count],
    vectors,
  };
}

import { DATA_TABLE_ROWS_PATH } from "@/kernel/api/apiPaths";
import type { ResourceStatus } from "@/kernel/resources/resourceTypes";
import { tableChartSeriesId } from "@/shared/analysis-charts/chartSeriesSelection";

import type { AnalysisChartResourceRef } from "./chartCursorPoint";
import type { ChartPoint, ChartSeries } from "./chartSeries";

interface TableColumnMeta {
  column_id: string;
  component?: string | null;
  dimension?: string;
  label: string;
  quantity_id?: string;
  reduction?: string | null;
  scope?: string;
  unit: string;
}

export type ChartAxisSlot = 0 | 1;

export interface ScalarTableChartSeries extends ChartSeries {
  /** Assigned Y axis slot when Twin Y / explicit dual-axis mapping is active (0 = Y1 left, 1 = Y2 right). */
  yAxisIndex?: ChartAxisSlot;
}

export interface TableRowsLike {
  columns: readonly TableColumnMeta[];
  rowCount?: number;
  rows?: readonly (readonly number[])[];
  valueAt?: (rowIndex: number, columnIndex: number) => number | undefined;
}

export interface ScalarTableChartInput {
  dataRevision?: string | number | null;
  status?: ResourceStatus;
  table: TableRowsLike;
  tableId?: string;
  xAxisId?: string;
  yAxisIds?: readonly string[];
  /** Explicit per-series (keyed by series id or column_id) Y1 (0) / Y2 (1) axis assignment. */
  seriesAxisMap?: Readonly<Record<string, ChartAxisSlot>>;
  /**
   * Controls multi-unit axis assignment:
   * - `"dual-axis"` (default): preserves every requested series without silently dropping a 3rd unit family;
   *   attaches `yAxisIndex` when `seriesAxisMap` is supplied.
   * - `"twin-y"`: explicitly attaches `yAxisIndex: 0 | 1` to every series from `seriesAxisMap` or unit family.
   * - `"split-panes"`: preserves every unit family for separate panes.
   */
  unitLayout?: "dual-axis" | "twin-y" | "split-panes";
}

const DEFAULT_X_AXIS_COLUMN_ID = "step";

export function resolveScalarSeriesAxisMap(
  columns: readonly Pick<TableColumnMeta, "column_id" | "unit">[],
  explicitMap?: Readonly<Record<string, ChartAxisSlot>>,
  seriesIdForColumn?: (columnId: string) => string,
): Record<string, ChartAxisSlot> {
  const result: Record<string, ChartAxisSlot> = {};
  const unitSlots = new Map<string, ChartAxisSlot>();
  for (const column of columns) {
    const seriesId = seriesIdForColumn?.(column.column_id);
    const explicit =
      (seriesId !== undefined ? explicitMap?.[seriesId] : undefined) ??
      explicitMap?.[column.column_id];
    if (explicit === 0 || explicit === 1) {
      result[column.column_id] = explicit;
      if (seriesId !== undefined) result[seriesId] = explicit;
      if (!unitSlots.has(column.unit)) unitSlots.set(column.unit, explicit);
      continue;
    }
    let slot = unitSlots.get(column.unit);
    if (slot === undefined) {
      slot = unitSlots.size === 0 ? 0 : 1;
      unitSlots.set(column.unit, slot);
    }
    result[column.column_id] = slot;
    if (seriesId !== undefined) result[seriesId] = slot;
  }
  return result;
}

export function buildScalarTableSeries({
  dataRevision = null,
  status = "ready",
  table,
  tableId = "default",
  xAxisId = DEFAULT_X_AXIS_COLUMN_ID,
  yAxisIds,
  seriesAxisMap,
  unitLayout = "dual-axis",
}: ScalarTableChartInput): ScalarTableChartSeries[] {
  const columnIds = table.columns.map((column) => column.column_id);
  const resolvedXAxisId = resolveScalarTableXAxisId(columnIds, xAxisId);
  const xColumnIndex = columnIds.indexOf(resolvedXAxisId);
  const xColumn = table.columns[xColumnIndex];
  const yAxisIdSet = new Set(
    yAxisIds ?? columnIds.filter((columnId) => columnId !== resolvedXAxisId),
  );
  yAxisIdSet.delete(resolvedXAxisId);
  const yColumns = table.columns.filter((column) =>
    yAxisIdSet.has(column.column_id),
  );
  const attachAxisIndex = Boolean(seriesAxisMap) || unitLayout === "twin-y";
  const resolvedAxisMap = attachAxisIndex
    ? resolveScalarSeriesAxisMap(
        yColumns,
        seriesAxisMap,
        (columnId) => tableChartSeriesId(tableId, resolvedXAxisId, columnId),
      )
    : null;
  const source: AnalysisChartResourceRef = {
    kind: "data.table.rows",
    resourceKey: tableRowsSourceKey(tableId),
    tableId,
  };

  return yColumns.map((column) => {
    const yColumnIndex = columnIds.indexOf(column.column_id);
    const id = tableChartSeriesId(tableId, resolvedXAxisId, column.column_id);
    const yAxisIndex = resolvedAxisMap?.[id] ?? resolvedAxisMap?.[column.column_id];
    return {
      ...(dataRevision == null ? {} : { dataRevision }),
      columnId: column.column_id,
      ...(column.component !== undefined ? { component: column.component } : {}),
      ...(column.dimension !== undefined ? { dimension: column.dimension } : {}),
      id,
      label: column.label || column.column_id,
      points: chartPointsForColumns(table, xColumnIndex, yColumnIndex),
      quantity: column.quantity_id ?? column.column_id,
      ...(column.reduction !== undefined ? { reduction: column.reduction } : {}),
      ...(column.scope !== undefined ? { scope: column.scope } : {}),
      source,
      status,
      unit: column.unit,
      xUnit: xColumn?.unit ?? "",
      ...(yAxisIndex !== undefined ? { yAxisIndex } : {}),
    };
  });
}

export function buildScalarChartSeries(
  table: TableRowsLike,
  input: Omit<ScalarTableChartInput, "table"> = {},
): ScalarTableChartSeries[] {
  return buildScalarTableSeries({ ...input, table });
}

function chartPointsForColumns(
  table: TableRowsLike,
  xColumnIndex: number,
  yColumnIndex: number,
): ChartPoint[] {
  const points: ChartPoint[] = [];
  const count = table.rows?.length ?? table.rowCount ?? 0;
  for (let rowIndex = 0; rowIndex < count; rowIndex += 1) {
    const x = Number(tableValueAt(table, rowIndex, xColumnIndex));
    const y = Number(tableValueAt(table, rowIndex, yColumnIndex));
    if (Number.isFinite(x) && Number.isFinite(y)) {
      points.push({ rowIndex, x, y });
    }
  }
  return points;
}

function tableValueAt(
  table: TableRowsLike,
  rowIndex: number,
  columnIndex: number,
): number | undefined {
  return table.valueAt
    ? table.valueAt(rowIndex, columnIndex)
    : table.rows?.[rowIndex]?.[columnIndex];
}

export function resolveScalarTableXAxisId(columnIds: readonly string[], xAxisId: string): string {
  return columnIds.includes(xAxisId)
    ? xAxisId
    : columnIds.includes(DEFAULT_X_AXIS_COLUMN_ID)
      ? DEFAULT_X_AXIS_COLUMN_ID
      : (columnIds[0] ?? DEFAULT_X_AXIS_COLUMN_ID);
}

function tableRowsSourceKey(tableId: string): string {
  return DATA_TABLE_ROWS_PATH.replace(
    "{table_id}",
    encodeURIComponent(tableId),
  );
}

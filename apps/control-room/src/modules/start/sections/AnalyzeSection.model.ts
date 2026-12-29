import type { TableColumnMeta, TableRowsResource } from "@/kernel/api/apiTypes";

import type { ApiWorkspaceItem } from "../model/workspaceApiTypes";

// The indexed folder is its own workspace item. Only a source project,
// never the workspace item ID or a source script, identifies a project run.
export function resultProjectId(item: ApiWorkspaceItem, linkedSource?: ApiWorkspaceItem): string | undefined {
  const source = item.meta.source;
  if (source && typeof source === "object" && "kind" in source && source.kind === "project" &&
    "project_id" in source && typeof source.project_id === "string" && source.project_id.trim()) {
    return source.project_id.trim();
  }
  return item.projectId?.trim() || (linkedSource?.kind === "project" ? linkedSource.projectId?.trim() : undefined) || undefined;
}

const TIME_IN_NS = new Map([
  ["s", 1e9], ["ms", 1e6], ["µs", 1e3], ["μs", 1e3], ["us", 1e3], ["ns", 1], ["ps", 1e-3], ["fs", 1e-6],
]);
const PREFERRED = ["mx", "my", "mz", "e_total", "E_total"];

function isTime(column: TableColumnMeta): boolean {
  return ["t", "time", "time_s"].includes(column.column_id) && TIME_IN_NS.has(column.unit);
}

/** One time axis and up to four scalar columns. The full catalog stays in Analyze. */
export function choosePreviewColumns(columns: readonly TableColumnMeta[]): TableColumnMeta[] {
  const time = columns.find(isTime);
  if (!time) return [];
  const values = columns.filter((column) =>
    !isTime(column) && column.column_id !== "step" && column.column_id && !column.column_id.includes(","));
  const preferred = PREFERRED.flatMap((id) => values.filter((column) => column.column_id === id));
  return values.length ? [time, ...[...preferred, ...values.filter((column) => !preferred.includes(column))].slice(0, 4)] : [];
}

export function compatibleColumn(a: TableColumnMeta, b: TableColumnMeta): boolean {
  return a.column_id === b.column_id && a.quantity_id === b.quantity_id && a.unit === b.unit &&
    a.dimension === b.dimension && a.scope === b.scope && a.component === b.component &&
    a.reduction === b.reduction && a.object_id === b.object_id && a.expression_id === b.expression_id &&
    a.weighting === b.weighting && a.value_type === b.value_type;
}

export type PreviewSample = [timeNs: number, value: number | null];

export function previewSamples(
  table: Pick<TableRowsResource, "columns" | "rows">,
  columnId: string,
): PreviewSample[] {
  const time = table.columns.findIndex(isTime);
  const value = table.columns.findIndex((column) => column.column_id === columnId);
  if (time < 0 || value < 0) return [];
  const factor = TIME_IN_NS.get(table.columns[time]!.unit)!;
  const points: PreviewSample[] = [];
  for (const row of table.rows) {
    const raw = row[time];
    if (typeof raw !== "number" || !Number.isFinite(raw * factor)) continue;
    const y = row[value];
    points.push([raw * factor, typeof y === "number" && Number.isFinite(y) ? y : null]);
  }
  return points;
}

export function nearestSample(points: readonly PreviewSample[], time: number): number {
  let nearest = 0;
  let distance = Infinity;
  for (let index = 0; index < points.length; index += 1) {
    const delta = Math.abs(points[index]![0] - time);
    if (delta < distance) {
      nearest = index;
      distance = delta;
    }
  }
  return nearest;
}

export function quantityLabel(column: TableColumnMeta): string {
  if (column.reduction === "average" && /^m[xyz]$/.test(column.column_id)) return "⟨" + column.column_id + "⟩";
  if (column.column_id === "e_total" || column.column_id === "E_total") return "Energy";
  return column.label || column.column_id;
}

export interface PreviewTrace {
  readonly item: { readonly id: string; readonly name: string };
  readonly tableId: string;
  readonly points: readonly PreviewSample[];
}

// Quote every label and prevent spreadsheet expressions from being evaluated.
// Raw numeric samples are kept independent of display precision and SI prefixes.
function csvText(text: string): string {
  const clean = text.replace(/[\r\n\t]+/g, " ");
  const safe = /^\s*[=+\-@]/.test(clean) ? "'" + clean : clean;
  return '"' + safe.replaceAll('"', '""') + '"';
}

export function previewCsv(column: TableColumnMeta, traces: readonly PreviewTrace[]): string {
  const rows = ["series,workspace_item_id,result_name,table_id,column_id,unit,time_ns,value"];
  traces.forEach(({ item, tableId, points }, order) => {
    const source = [item.id, item.name, tableId, column.column_id, column.unit].map(csvText).join(",");
    for (const [time, value] of points) rows.push([order + 1, source, time, value ?? ""].join(","));
  });
  return rows.join("\r\n");
}

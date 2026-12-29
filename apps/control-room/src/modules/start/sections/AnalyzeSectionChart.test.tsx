import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { TableColumnMeta, TableRowsResource } from "@/kernel/api/apiTypes";

import { apiItem } from "../model/__fixtures__/workspaceApi";
import { useAnalyzePreview } from "./AnalyzeSection.usePreview";
import { AnalyzeLivePreview } from "./AnalyzeSectionChart";

vi.mock("./AnalyzeSection.usePreview", () => ({ useAnalyzePreview: vi.fn() }));

const base = apiItem({ id: "run-a", name: "One", kind: "result" });
const other = apiItem({ id: "run-b", name: "Two", kind: "result" });
const time: TableColumnMeta = {
  column_id: "t", quantity_id: "time", label: "Time", unit: "s",
  value_type: "float", scope: "global", dimension: "time",
};
const moment: TableColumnMeta = {
  column_id: "mx", quantity_id: "m", label: "mx", unit: "1", reduction: "average",
  value_type: "float", scope: "global", dimension: "dimensionless", component: "x",
};

function resource(columns: TableColumnMeta[], rows: number[][]): ReturnType<typeof useAnalyzePreview> {
  const table: TableRowsResource = {
    table_id: "signals", columns, rows, total_rows: 57, returned_rows: rows.length, revision: 1,
    schema_revision: 1, resync_required: false, cursor_start: 0, cursor_end: rows.length,
  };
  return { status: "ready", revision: 1, data: { revision: "1", table }, error: null, refetch: vi.fn() };
}

function renderComparison(alternative: TableColumnMeta, rows: number[][] = [[1e-9, 0.125], [2e-9, -0.5]]) {
  vi.mocked(useAnalyzePreview).mockImplementation((source) => source?.id === base.id
    ? resource([time, moment], rows)
    : resource([{ ...time, unit: "ps" }, alternative], [[10, 0.4], [1500, 0.8]]));
  return renderToStaticMarkup(
    <AnalyzeLivePreview actions={(tableButton) => tableButton} compare={other} fallback="No preview" item={base} />,
  );
}

describe("Analyze preview of indexed results", () => {
  it("shows aligned unit labels and reports the nearest measured sample without interpolating the comparison", () => {
    const html = renderComparison(moment);
    expect(html).toContain("One compared with Two");
    expect(html).toContain("2 of 57 samples");
    expect(html).toContain("<strong>0.125</strong>");
    expect(html).toContain("<strong>0.8</strong>");
    expect(html).toContain("at 1.5 ns");
    expect(html).toContain("Preview sample");
    expect(html).toContain("Data table");
  });

  it("does not overlay an incompatible measurement or present invented samples when primary data is missing", () => {
    const mismatch = renderComparison({ ...moment, scope: "object" });
    expect(mismatch).toContain("No matching time series for Two");
    expect(mismatch).not.toContain("compared with");
    const empty = renderComparison(moment, [[1e-9, Number.NaN]]);
    expect(empty).toContain("No preview");
    expect(empty).not.toContain("Data table");
    expect(empty).not.toContain('role="img"');
  });
});

import { describe, expect, it } from "vitest";
import type { TableColumnMeta, TableRowsResource } from "@/kernel/api/apiTypes";

import { apiItem } from "../model/__fixtures__/workspaceApi";
import { choosePreviewColumns, compatibleColumn, previewCsv, previewSamples, resultProjectId } from "./AnalyzeSection.model";

function column(id: string, unit = "1", options: Partial<TableColumnMeta> = {}): TableColumnMeta {
  return {
    column_id: id, quantity_id: id, label: id, dimension: unit === "1" ? "scalar" : "time",
    scope: "global", unit, value_type: "float", ...options,
  };
}

describe("Analyze preview of saved scalar tables", () => {
  it("uses physical time, favors the three magnetization components and total energy, and bounds the query", () => {
    const cols = [column("step"), column("dt", "s"), column("t", "s"), column("e_ex", "J"),
      column("mx"), column("my"), column("mz"), column("e_total", "J")];
    expect(choosePreviewColumns(cols).map((c) => c.column_id)).toEqual(["t", "mx", "my", "mz", "e_total"]);
    expect(choosePreviewColumns([column("step"), column("dt", "s"), column("mx")])).toEqual([]);
  });

  it("rejects mismatched quantities, units, and averaging scopes before comparison", () => {
    const primary = column("m", "1", { component: "x", reduction: "average" });
    expect(compatibleColumn(primary, { ...primary })).toBe(true);
    for (const patch of [{ unit: "T" }, { component: "y" }, { reduction: "sum" }, { object_id: "body" }, { scope: "object" }]) {
      expect(compatibleColumn(primary, { ...primary, ...patch })).toBe(false);
    }
  });

  it("converts timestamps to nanoseconds, preserves sample gaps and excludes invalid times", () => {
    const table = {
      columns: [column("t", "ps"), column("mx")],
      rows: [[0, 0.1], [50, Number.NaN], [100, 0], [Number.NaN, 1]],
    } as TableRowsResource;
    expect(previewSamples(table, "mx")).toEqual([[0, 0.1], [0.05, null], [0.1, 0]]);
    expect(previewSamples(table, "my")).toEqual([]);
    expect(previewSamples({ ...table, columns: [column("t", "steps"), column("mx")] }, "mx")).toEqual([]);
  });

  it("exports the original quantity, units and source IDs without interpolating samples or treating names as formulas", () => {
    const csv = previewCsv(column("e_total", "J"), [{
      item: { id: "=unsafe,\"id\"", name: "+sample" },
      tableId: "energy",
      points: [[0, 1.4e-18], [0.2, null], [0.6, -2.6e-18]],
    }]);
    expect(csv.split("\r\n")).toEqual([
      "series,workspace_item_id,result_name,table_id,column_id,unit,time_ns,value",
      "1,\"'=unsafe,\"\"id\"\"\",\"'+sample\",\"energy\",\"e_total\",\"J\",0,1.4e-18",
      "1,\"'=unsafe,\"\"id\"\"\",\"'+sample\",\"energy\",\"e_total\",\"J\",0.2,",
      "1,\"'=unsafe,\"\"id\"\"\",\"'+sample\",\"energy\",\"e_total\",\"J\",0.6,-2.6e-18",
    ]);
  });

  it("uses the manifest project ID and can fall back to a linked project without promoting script or index IDs", () => {
    const result = apiItem({ id: "index-1", kind: "result" });
    const linked = apiItem({ id: "index-2", kind: "project", projectId: "linked-project" });
    expect(resultProjectId({ ...result, meta: { source: { kind: "project", project_id: "p-source" } } }, linked)).toBe("p-source");
    expect(resultProjectId({ ...result, projectId: "p-legacy" })).toBe("p-legacy");
    expect(resultProjectId(result, linked)).toBe("linked-project");
    expect(resultProjectId(result, { ...linked, kind: "script" })).toBeUndefined();
    expect(resultProjectId({ ...result, meta: { source: { kind: "script", project_id: "invalid" } } })).toBeUndefined();
  });
});

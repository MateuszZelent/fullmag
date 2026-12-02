import { describe, expect, it } from "vitest";

import { DATA_TABLE_ROWS_PATH } from "@/kernel/api/apiPaths";

import { buildScalarTableSeries, resolveScalarTableXAxisId } from "./scalarTableChart";

describe("buildScalarTableSeries", () => {
  it("keeps every unit family without silently dropping a third unit family", () => {
    const table = {
      columns: [
        { column_id: "step", label: "Step", unit: "1" },
        { column_id: "mx", label: "mx", unit: "1" },
        { column_id: "energy", label: "Energy", unit: "J" },
        { column_id: "torque", label: "Torque", unit: "A/m" },
      ],
      rows: [[0, 0.8, 1e-18, 2e-3]],
    };
    expect(buildScalarTableSeries({ table, unitLayout: "split-panes" }).map((series) => series.unit)).toEqual(["1", "J", "A/m"]);
    expect(buildScalarTableSeries({ table }).map((series) => series.unit)).toEqual(["1", "J", "A/m"]);
  });

  it("supports explicit Twin Y per-series axis assignment via seriesAxisMap", () => {
    const table = {
      columns: [
        { column_id: "t", label: "t", unit: "s" },
        { column_id: "mx", label: "mx", unit: "1" },
        { column_id: "my", label: "my", unit: "1" },
        { column_id: "mz", label: "mz", unit: "1" },
        { column_id: "e_total", label: "E_tot", unit: "J" },
        { column_id: "max_torque_Apm", label: "tau_max", unit: "A/m" },
      ],
      rows: [[0, 0.05, 0.02, 0.98, -3e-16, 420]],
    };
    const assigned = buildScalarTableSeries({
      table,
      xAxisId: "t",
      unitLayout: "twin-y",
      seriesAxisMap: {
        mz: 0,
        mx: 1,
        my: 1,
        e_total: 1,
        max_torque_Apm: 1,
      },
    });
    expect(assigned.map((s) => [s.columnId, s.yAxisIndex])).toEqual([
      ["mx", 1],
      ["my", 1],
      ["mz", 0],
      ["e_total", 1],
      ["max_torque_Apm", 1],
    ]);
  });
  it("keeps canonical quantity, component, reduction, scope, and dimension on table series", () => {
    const [series] = buildScalarTableSeries({
      table: {
        columns: [
          { column_id: "step", dimension: "count", label: "step", quantity_id: "step", scope: "global", unit: "1" },
          { column_id: "mx", component: "x", dimension: "magnetization", label: "m x", quantity_id: "m", reduction: "mean", scope: "magnetic_domain", unit: "1" },
        ],
        rows: [[0, 0.5]],
      },
      yAxisIds: ["mx"],
    });

    expect(series).toMatchObject({
      columnId: "mx",
      component: "x",
      dimension: "magnetization",
      quantity: "m",
      reduction: "mean",
      scope: "magnetic_domain",
    });
  });

  it("preserves scalar-table identity, finite points, units, and provenance", () => {
    expect(buildScalarTableSeries({
      table: {
        columns: [
          { column_id: "step", label: "Step", unit: "1" },
          { column_id: "mx", label: "mx", unit: "1" },
        ],
        rows: [[0, 1], [1, Number.NaN], [2, 0.5]],
      },
      tableId: "stage:1",
      xAxisId: "step",
      yAxisIds: ["mx"],
    })).toEqual([{
      columnId: "mx",
      id: "data.table:stage:1:step:mx",
      label: "mx",
      points: [
        { rowIndex: 0, x: 0, y: 1 },
        { rowIndex: 2, x: 2, y: 0.5 },
      ],
      quantity: "mx",
      source: {
        kind: "data.table.rows",
        resourceKey: DATA_TABLE_ROWS_PATH.replace("{table_id}", encodeURIComponent("stage:1")),
        tableId: "stage:1",
      },
      status: "ready",
      unit: "1",
      xUnit: "1",
    }]);
  });

  it("resolves a stale saved axis to the published table axis", () => {
    expect(resolveScalarTableXAxisId(["step", "t", "mx"], "removed-axis")).toBe("step");
    expect(resolveScalarTableXAxisId(["t", "mx"], "removed-axis")).toBe("t");
  });
});

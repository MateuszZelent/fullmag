import { describe, expect, it } from "vitest";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import { serializeChartData } from "@/shared/analysis-charts/chartExport";
import {
  buildLiveChartColorMap,
  liveChartExportModel,
  liveChartReadings,
  liveChartXAxisOptions,
  visibleLiveChartPanes,
} from "./liveChartsPresentation";

const series: ChartSeries[] = [
  { id: "mx", label: "mx", quantity: "mx", unit: "1", xUnit: "s", points: [{ rowIndex: 0, x: 1e-9, y: 0.98 }], source: { kind: "data.table.rows", resourceKey: "table", tableId: "default" }, status: "ready" },
  { id: "energy", label: "Total energy", quantity: "energy", unit: "J", xUnit: "s", points: [{ rowIndex: 0, x: 1e-9, y: 1e-18 }], source: { kind: "data.table.rows", resourceKey: "table", tableId: "default" }, status: "ready" },
];

describe("Live Charts presentation", () => {
  it("offers only published time/step axes", () => {
    const columns = [
      { column_id: "step", label: "Iteration", unit: "1" },
      { column_id: "t", label: "t", unit: "s" },
      { column_id: "mx", label: "mx", unit: "1" },
    ];
    expect(liveChartXAxisOptions(columns)).toEqual([{ id: "step", label: "Step" }, { id: "t", label: "Time (s)" }]);
    expect(liveChartXAxisOptions(columns.slice(0, 1))).toEqual([{ id: "step", label: "Step" }]);
    expect(liveChartXAxisOptions([{ column_id: "mx", label: "mx", unit: "1" }])).toEqual([]);
  });

  it("only allocates chart space for selected quantities and preserves separate units", () => {
    expect(visibleLiveChartPanes(series, ["mx"]).map((pane) => pane.unit)).toEqual(["1"]);
    expect(visibleLiveChartPanes(series, ["mx", "energy"]).map((pane) => pane.unit)).toEqual(["1", "J"]);
    expect(visibleLiveChartPanes(series, [])).toEqual([]);
  });

  it("formats attojoule readings with SI prefix aJ without changing source SI values (LC-06)", () => {
    const readings = liveChartReadings(series);
    expect(readings[0]).toMatchObject({ id: "mx", latestValue: "0.98", unit: "1" });
    expect(readings[1]).toMatchObject({ id: "energy", latestValue: "1", unit: "aJ" });
    expect(series[1].points[0].y).toBe(1e-18);
  });

  it("assigns globally stable Catppuccin series colors without resetting per unit family (LC-07)", () => {
    const signals = [
      { id: "data.table:default:t:mx", quantity: "mx" },
      { id: "data.table:default:t:my", quantity: "my" },
      { id: "data.table:default:t:mz", quantity: "mz" },
      { id: "data.table:default:t:e_ex", quantity: "e_ex" },
      { id: "data.table:default:t:e_demag", quantity: "e_demag" },
      { id: "data.table:default:t:e_total", quantity: "e_total" },
      { id: "data.table:default:t:max_torque_Apm", quantity: "max_torque_Apm" },
      { id: "data.table:default:t:dt", quantity: "dt" },
    ];
    const forward = buildLiveChartColorMap(signals);
    const reversed = buildLiveChartColorMap([...signals].reverse());

    expect(forward.get("data.table:default:t:mz")?.colorName).toBe("blue");
    expect(forward.get("data.table:default:t:mx")?.colorName).toBe("peach");
    expect(forward.get("data.table:default:t:my")?.colorName).toBe("teal");
    expect(forward.get("data.table:default:t:e_total")?.colorName).toBe("blue");
    expect(forward.get("data.table:default:t:e_ex")?.colorName).toBe("peach");
    expect(forward.get("data.table:default:t:e_demag")?.colorName).toBe("mauve");
    expect(forward.get("data.table:default:t:max_torque_Apm")?.colorName).toBe("teal");
    expect(forward.get("data.table:default:t:dt")?.colorName).toBe("mauve");
    for (const s of signals) {
      expect(reversed.get(s.id)).toEqual(forward.get(s.id));
    }
  });

  it("exports the selected relaxation step coordinate and its dimensionless unit", () => {
    const relaxation: ChartSeries = {
      id: "simulation.solver.energies:total",
      label: "E total",
      quantity: "total",
      unit: "J",
      xUnit: "1",
      points: [
        { rowIndex: 0, x: 4, y: -3 },
        { rowIndex: 1, x: 9, y: -5 },
      ],
      source: { kind: "simulation.solver.energies.history", resourceKey: "energy-history", tableId: "solver-energies" },
      status: "ready",
    };
    const model = liveChartExportModel([relaxation], "Energy", "Step", { kind: "ready", revision: 7 });
    const csv = serializeChartData(model, "csv");

    expect(model.xAxis).toEqual({ label: "Step", unit: "1" });
    expect(csv).toContain(",0,4,-3,1,J,");
    expect(csv).toContain(",1,9,-5,1,J,");
  });

  it("preserves a missing latest sample instead of presenting an old value as current", () => {
    const missing = { ...series[0], points: [{ rowIndex: 1, x: 2e-9, y: Number.NaN }] };
    expect(liveChartReadings([missing])[0].latestValue).toBe("—");
  });
});

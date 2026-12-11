import { init } from "echarts";
import { describe, expect, it } from "vitest";

import { chartRenderModelToEChartsOption } from "@/shared/analysis-charts/chartRenderer";
import { chartSeriesRenderModel, type InteractiveChartSurfaceIdentity } from "@/shared/analysis-charts/interactiveChartModel";
import { buildScalarTableSeries } from "@/shared/domain/analysis/scalarTableChart";
import { applyLiveChartTransforms, buildOverviewPaneSlices, buildParametricXYSeries, liveChartTwinXSamples, measureLiveChartPane } from "./LiveChartSurface.model";

const columns = [["t", "s"], ["field", "T"], ["energy", "J"]].map(([id, unit]) => ({
  column_id: id!, label: id!, unit: unit!,
}));
const source = { columns, rows: [[0, 10, NaN], [1, NaN, 7], [2, 30, 8]] };
const makeSeries = (tableId = "default", dataRevision = 1) =>
  buildScalarTableSeries({ table: source, xAxisId: "t", tableId, dataRevision });
const field = makeSeries()[0]!;
const energy = makeSeries()[1]!;
const derivative = { derivative: true, normalize: false, baselineDelta: false, emaWindow: 0 } as const;
const surface: InteractiveChartSurfaceIdentity = {
  ariaLabel: "Study data", chartId: "study",
  presentationCopy: { empty: "Empty", error: "Error", loading: "Loading" },
  provenance: { dataRevision: 1, decimation: "none", query: "", resourceKey: "table" },
};

describe("scientific coordinates in a Live Charts window", () => {
  it("only pairs measurements actually made in the same row of a scalar table revision", () => {
    const [xy] = buildParametricXYSeries([energy], field);
    expect(xy!.points.map(({ rowIndex, x, y }) => [rowIndex, x, y])).toEqual([[2, 30, 8]]);
    expect(xy!.xUnit).toBe("T");
    expect(buildParametricXYSeries([energy], makeSeries("default", 2)[0])[0]!.points).toEqual([]);
    expect(buildParametricXYSeries([energy], undefined)[0]!.points).toEqual([]);
  });

  it("joins different resources only at a unique common coordinate", () => {
    const other = { ...makeSeries("other")[0]!, points: [
      { rowIndex: 0, x: 1, y: 10 }, { rowIndex: 1, x: 1, y: 11 },
      { rowIndex: 2, x: 99, y: 30 }, { rowIndex: 3, x: 2, y: 40 },
    ] };
    expect(buildParametricXYSeries([energy], other)[0]!.points).toEqual([{ rowIndex: 2, x: 40, y: 8 }]);
    const repeated = { ...energy, points: [energy.points[1]!, { ...energy.points[1]!, rowIndex: 4 }] };
    expect(buildParametricXYSeries([repeated], other)[0]!.points).toEqual([]);
  });

  it("differentiates a quadratic on adaptive steps without manufacturing zero slopes", () => {
    const quadratic = { ...energy, points: [0, 1, 3].map((x, rowIndex) => ({ rowIndex, x, y: x * x })) };
    const [slope] = applyLiveChartTransforms([quadratic], derivative);
    expect(slope!.points[1]!.y).toBe(2);
    expect(slope!.unit).toBe("J/s");
    for (const points of [[{ x: 1, y: 3 }], [{ x: 1, y: 3 }, { x: 1, y: 5 }],
      [{ x: 1, y: 3 }, { x: 2, y: 5, breakBefore: true }]]) {
      const [isolated] = applyLiveChartTransforms([{ ...energy, points: points.map((point, rowIndex) => ({ ...point, rowIndex })) }], derivative);
      expect(isolated!.points.every(({ y }) => Number.isNaN(y))).toBe(true);
    }
  });

  it("labels derived dimensions and preserves a third incompatible Y dimension", () => {
    const [normalized] = applyLiveChartTransforms([energy], { ...derivative, derivative: false, normalize: true });
    const data = [normalized!, { ...field, id: "field" }, { ...energy, id: "dt", unit: "s" }];
    const model = chartSeriesRenderModel(data, [energy, field], surface, "Time", undefined, undefined, {
      twinY: true, seriesAxisMap: { [energy.id]: 0, field: 1, dt: 1 },
    });
    expect(model.series.map((s) => model.yAxes[s.yAxis]!.unit)).toEqual(["1", "T", "s"]);
  });

  it("measures physical cursors on the actual samples with directed delta and interval extrema", () => {
    const signal = { ...energy, points: [[0, 0], [1, 100], [100, 1]].map(([x, y], rowIndex) => ({ rowIndex, x: x!, y: y! })) };
    expect(measureLiveChartPane("energy", "t", [signal], 100, 1).bySeriesId[energy.id]).toEqual({
      unit: "J", dy: 99, min: 1, max: 100,
    });
    expect(measureLiveChartPane("energy", "t", [signal], 5, 6).bySeriesId[energy.id]).toEqual({
      unit: "J", dy: 0, min: null, max: null,
    });
  });

  it("places nonuniform recorded step labels at their primary time coordinate after zoom", () => {
    const points = [[10, 100], [17, 125], [50, 307]].map(([x, y], rowIndex) => ({ rowIndex, x: x!, y: y! }));
    const samples = liveChartTwinXSamples([...points, { x: 18, y: 126 }, { x: 18, y: 127 }]);
    expect(samples.map(({ value }) => value)).toEqual([100, 125, 307]);
    const model = chartSeriesRenderModel([{ ...energy, points }], [energy], surface, "Time", undefined, undefined, {
      twinXAxis: { label: "Step", unit: "1", samples },
    });
    const chart = init(null, null, { renderer: "svg", ssr: true, width: 600, height: 350 });
    try {
      chart.setOption(chartRenderModelToEChartsOption(model));
      const checkStep = () => {
        expect(chart.renderToSVGString()).toContain(">125</text>");
        expect(chart.convertToPixel({ xAxisIndex: 1 }, 17)).toBe(chart.convertToPixel({ xAxisIndex: 0 }, 17));
      };
      checkStep();
      chart.dispatchAction({ type: "dataZoom", startValue: 12, endValue: 28 });
      checkStep();
    } finally {
      chart.dispose();
    }
  });

  it("deduplicates max_torque_t from default Convergence pane and routes max_dm_dt to Twin Y2", () => {
    const convTable = {
      columns: [
        { column_id: "t", label: "t", unit: "s" },
        { column_id: "max_torque_apm", label: "max torque", unit: "A/m" },
        { column_id: "max_torque_t", label: "max torque", unit: "T" },
        { column_id: "max_dm_dt", label: "max |dm/dt|", unit: "1/s" },
      ],
      rows: [
        [0, 5e5, 0.628, 1.2e10],
        [1e-9, 5e4, 0.0628, 1.2e9],
      ],
    };
    const convSeries = buildScalarTableSeries({ table: convTable, xAxisId: "t", tableId: "default", dataRevision: 1 });
    const slices = buildOverviewPaneSlices({
      allSeries: convSeries,
      focusedPaneId: null,
      hiddenSeriesIds: [],
      layoutMode: "hero",
      xAxisLabel: "t [s]",
    });
    const convSlice = slices.find((s) => s.paneKey === "conv");
    expect(convSlice).toBeDefined();
    expect(convSlice!.allSeries.map((s) => s.columnId)).toEqual(["max_torque_apm", "max_dm_dt"]);
    expect(convSlice!.allowTwinY).toBe(true);
    expect(convSlice!.defaultRightKeys).toContain("max_dm_dt");
  });
});

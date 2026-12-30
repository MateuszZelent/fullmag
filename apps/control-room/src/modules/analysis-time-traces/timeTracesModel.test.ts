import { describe, expect, it } from "vitest";

import {
  buildTimeTracesResult,
  DEFAULT_TIME_TRACES_PARAMS,
  exportTimeTracesCsv,
  generateTimeTracesPythonScript,
  type TimeTraceTableInput,
} from "./timeTracesModel";

const SAMPLE_TABLE: TimeTraceTableInput = {
  stageId: "stage-ringdown",
  tableId: "table:default",
  revision: "r4",
  label: "Ringdown Scalars",
  xColumnId: "t",
  columns: [
    { columnId: "t", label: "Time", unitSi: "s", quantityId: "time" },
    { columnId: "mx", label: "<mx>", unitSi: "1", quantityId: "m_x" },
    { columnId: "mz", label: "<mz>", unitSi: "1", quantityId: "m_z" },
    { columnId: "e_total", label: "Total Energy", unitSi: "J", quantityId: "energy" },
  ],
  rows: [
    { sampleId: "s-0", values: { t: 0.0, mx: 1.0, mz: 0.1, e_total: 1.0e-18 } },
    { sampleId: "s-1", values: { t: 1.0e-12, mx: 0.99, mz: 0.2, e_total: 1.1e-18 } },
    { sampleId: "s-2", values: { t: 2.0e-12, mx: 0.98, mz: 0.3, e_total: 1.2e-18 } },
    { sampleId: "s-3", values: { t: 3.0e-12, mx: 0.97, mz: 0.4, e_total: 1.3e-18 } },
  ],
};

describe("analysis-time-traces timeTracesModel", () => {
  it("preserves time window, columns, baseline, detrend, SI units, and stable sampleIds", () => {
    const res = buildTimeTracesResult(SAMPLE_TABLE, {
      ...DEFAULT_TIME_TRACES_PARAMS,
      stageId: "stage-ringdown",
      tableId: "table:default",
      yColumnIds: ["mz", "e_total"],
      tStartS: 1.0e-12,
      tEndS: 3.0e-12,
      baseline: "initial",
      detrend: "none",
    });

    expect(res.sampling.status).toBe("uniform");
    expect(res.windowedRowCount).toBe(3);
    expect(res.series).toHaveLength(2);
    expect(res.series[0]?.sampleIds).toEqual(["s-1", "s-2", "s-3"]);
    expect(res.series[0]?.yValuesSi[0]).toBeCloseTo(0, 12);
    expect(res.series[0]?.yValuesSi[2]).toBeCloseTo(0.2, 12);
    expect(res.series[1]?.unitSi).toBe("J");

    const csv = exportTimeTracesCsv(res);
    expect(csv).toContain("sample_id,t [s],mz [1],e_total [J]");
    expect(csv).toContain("s-1,");
    expect(csv).not.toContain("s-0,");

    const py = generateTimeTracesPythonScript(
      {
        ...DEFAULT_TIME_TRACES_PARAMS,
        yColumnIds: ["mz"],
        tStartS: 1e-12,
        tEndS: 3e-12,
        baseline: "initial",
        detrend: "linear",
      },
      { stageId: "stage-ringdown", tableId: "table:default", revision: "r4" },
    );
    expect(py).toContain('STAGE_ID = "stage-ringdown"');
    expect(py).toContain('BASELINE = "initial"');
    expect(py).toContain('DETREND = "linear"');
  });

  it("flags irregular timestamps cleanly while still allowing raw time-domain table viewing", () => {
    const irregularTable: TimeTraceTableInput = {
      ...SAMPLE_TABLE,
      rows: [
        { sampleId: "s-0", values: { t: 0.0, mx: 1.0, mz: 0.1 } },
        { sampleId: "s-1", values: { t: 0.4e-12, mx: 0.99, mz: 0.2 } },
        { sampleId: "s-2", values: { t: 3.1e-12, mx: 0.97, mz: 0.3 } },
      ],
    };
    const res = buildTimeTracesResult(irregularTable, {
      ...DEFAULT_TIME_TRACES_PARAMS,
      yColumnIds: ["mz"],
    });
    expect(res.sampling.status).toBe("irregular");
    expect(res.series[0]?.yValuesSi).toEqual([0.1, 0.2, 0.3]);
    expect(res.warnings.some((w) => w.includes("Non-uniform time sampling"))).toBe(true);
  });
});

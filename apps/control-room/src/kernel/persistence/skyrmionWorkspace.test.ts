import { describe, expect, it } from "vitest";
import { exportReport, readReport, restoreReport, writeReport, type ReportState } from "./skyrmionWorkspace";

const state: ReportState = {
  expanded: true, page: 1, open: true, view: "trajectory",
  loaded: { id: 0, filename: "fege.json", report: {
    schema: "fullmag.skyrmion.v1", source: "FeGe", layer: 0,
    samples: Array.from({ length: 151 }, (_, index) => ({
      time_s: index * 1e-10, q: -1, x_m: 4e-7, y_m: 1e-7,
      vx_m_s: null, vy_m_s: null, energy_J: -9e-16, status: "ok",
    })),
  } },
};

describe("skyrmion workspace persistence", () => {
  it("round trips all samples, plot and table through JSON with isolated session identities", () => {
    writeReport("source", state);
    const bytes = JSON.stringify(exportReport("source", true));
    writeReport("source", undefined);
    restoreReport("opened", JSON.parse(bytes));
    expect(readReport("opened")).toEqual(state);
    expect(readReport("source")).toBeUndefined();
  });

  it("keeps the plot but omits values and filename in a compact workspace", () => {
    writeReport("model", state);
    const compact = exportReport("model", false);
    expect(compact).toEqual({ skyrmion: { view: "trajectory", expanded: true, page: 0, open: true } });
    restoreReport("model", compact);
    expect(readReport("model")).toEqual({ ...state, loaded: null, page: 0 });
  });

  it("does not reuse stale samples on malformed or missing reports", () => {
    writeReport("invalid", state);
    restoreReport("invalid", { skyrmion: { report: {}, filename: "bad", view: "bad" } });
    expect(readReport("invalid")?.loaded).toBeNull();
    restoreReport("invalid", {});
    expect(readReport("invalid")).toBeUndefined();
  });
});

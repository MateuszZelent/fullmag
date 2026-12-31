import { describe, expect, it, vi } from "vitest";

import {
  reopenSavedHysteresisLoopSessionless,
  sortHysteresisPointsPreservingSelection,
  type StableHysteresisPointRow,
} from "./hysteresisInstanceModel";

const POINTS: readonly StableHysteresisPointRow[] = [
  {
    pointId: "pt-desc-0",
    sampleId: "s-0",
    branchId: "branch-descending",
    fieldId: "field-0",
    stepIndex: 0,
    fieldT: 0.2,
    mParallel: 0.99,
    converged: true,
  },
  {
    pointId: "pt-desc-1",
    sampleId: "s-1",
    branchId: "branch-descending",
    fieldId: "field-1",
    stepIndex: 1,
    fieldT: -0.05,
    mParallel: -0.1,
    converged: true,
  },
  {
    pointId: "pt-asc-0",
    sampleId: "s-2",
    branchId: "branch-ascending",
    fieldId: null,
    stepIndex: 2,
    fieldT: 0.05,
    mParallel: -0.2,
    converged: true,
  },
];

describe("analysis-hysteresis hysteresisInstanceModel", () => {
  it("keeps selected pointId and branchId invariant to table re-sorting", () => {
    const byField = sortHysteresisPointsPreservingSelection(POINTS, "field", "asc", "pt-desc-1");
    expect(byField.selectedPointId).toBe("pt-desc-1");
    expect(byField.selectedBranchId).toBe("branch-descending");
    expect(byField.selectedRowDisplayIndex).toBe(0);

    const byM = sortHysteresisPointsPreservingSelection(POINTS, "mParallel", "desc", "pt-desc-1");
    expect(byM.selectedPointId).toBe("pt-desc-1");
    expect(byM.selectedRowDisplayIndex).toBe(1);
  });

  it("reopens a saved hysteresis loop cleanly without an active session and zero compute calls", async () => {
    const loader = vi.fn(async () => ({
      points: POINTS,
      branchIds: ["branch-descending", "branch-ascending"],
    }));

    const res = await reopenSavedHysteresisLoopSessionless(
      {
        runId: "run-hyst-1",
        stageId: "stage_0",
        folderPath: "/data/hyst-run",
        hasLiveSession: false,
      },
      loader,
    );
    expect(loader).toHaveBeenCalledTimes(1);
    expect(res.openedWithoutSession).toBe(true);
    expect(res.branchCount).toBe(2);
    expect(res.pointCount).toBe(3);
    expect(res.savedFieldPointCount).toBe(2);
    expect(res.triggeredSimulationCompute).toBe(false);
  });
});

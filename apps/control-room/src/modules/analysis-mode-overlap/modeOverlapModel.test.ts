import { describe, expect, it } from "vitest";

import { computeModeOverlap, type ModeOverlapOperand } from "./modeOverlapModel";

const MODE_A: ModeOverlapOperand = {
  modeId: "mode-0001",
  branchId: "branch-0",
  sampleId: "case-0",
  label: "Mode 1",
  discretization: "fem_nodal",
  topologyFingerprint: "fem-v3-mesh-a",
  frequencyHz: 8.8e9,
  re: [1, 0, 0, 1],
  im: [0, 0, 0, 0],
  weights: [0.25, 0.75],
};

describe("analysis-mode-overlap modeOverlapModel", () => {
  it("computes exact weighted Hermitian overlap on matching topology and rejects mismatched topologies", () => {
    const self = computeModeOverlap(MODE_A, MODE_A);
    expect(self.ok).toBe(true);
    if (self.ok) {
      expect(self.overlapMagnitude).toBeCloseTo(1.0, 12);
      expect(self.weighted).toBe(true);
    }

    const ortho = computeModeOverlap(MODE_A, {
      ...MODE_A,
      modeId: "mode-0002",
      re: [0, 1, 1, 0],
    });
    expect(ortho.ok).toBe(true);
    if (ortho.ok) {
      expect(ortho.overlapMagnitude).toBeCloseTo(0.0, 12);
    }

    const mismatchedMesh = computeModeOverlap(MODE_A, {
      ...MODE_A,
      modeId: "mode-other-mesh",
      topologyFingerprint: "fem-v3-mesh-b",
    });
    expect(mismatchedMesh.ok).toBe(false);
    if (!mismatchedMesh.ok) {
      expect(mismatchedMesh.code).toBe("topology_mismatch");
    }

    const mismatchedDisc = computeModeOverlap(MODE_A, {
      ...MODE_A,
      discretization: "fdm",
    });
    expect(mismatchedDisc.ok).toBe(false);
    if (!mismatchedDisc.ok) {
      expect(mismatchedDisc.code).toBe("discretization_mismatch");
    }
  });
});

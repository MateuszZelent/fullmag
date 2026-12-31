import { describe, expect, it } from "vitest";

import {
  buildParametricCubePointIdentity,
  evaluateParametricCubeFieldGate,
  supportsParametricCubeAxis,
} from "./parametricCubeShared";

describe("parametricCubeShared", () => {
  it("blocks only unsafe field reads on retention omission or stale mesh while keeping spectrum interactive", () => {
    const omitted = evaluateParametricCubeFieldGate({
      retainedByPolicy: false,
      retentionSummary: "keep top 4 modes only",
      meshTopologyMatches: true,
    });
    expect(omitted.canFetchField).toBe(false);
    expect(omitted.blockedCode).toBe("mode_field_omitted_by_retention");
    expect(omitted.spectrumRemainsInteractive).toBe(true);
    expect(omitted.selectionRemainsPreserved).toBe(true);

    const staleMesh = evaluateParametricCubeFieldGate({
      retainedByPolicy: true,
      meshTopologyMatches: false,
      expectedTopologyFingerprint: "mesh-v1",
      activeTopologyFingerprint: "mesh-v2",
    });
    expect(staleMesh.canFetchField).toBe(false);
    expect(staleMesh.blockedCode).toBe("stale_eigen_mode_mesh");
    expect(staleMesh.spectrumRemainsInteractive).toBe(true);

    const allowed = evaluateParametricCubeFieldGate({
      retainedByPolicy: true,
      meshTopologyMatches: true,
    });
    expect(allowed.canFetchField).toBe(true);
    expect(allowed.blockedCode).toBeNull();
  });

  it("constructs stable Carbon #2 point identities and gates k_axis vs sweep_axis", () => {
    const id = buildParametricCubePointIdentity({
      caseId: "case-H100mT",
      kPointId: "k-004",
      branchId: "branch-de-0",
      modeId: "mode-0001",
    });
    expect(id.sampleId).toBe("case-H100mT:k-004:branch-de-0:mode-0001");

    expect(supportsParametricCubeAxis({ kCount: 1, sweepCaseCount: 5 }, "k_axis").supported).toBe(
      false,
    );
    expect(supportsParametricCubeAxis({ kCount: 32, sweepCaseCount: 5 }, "k_axis").supported).toBe(
      true,
    );
  });
});

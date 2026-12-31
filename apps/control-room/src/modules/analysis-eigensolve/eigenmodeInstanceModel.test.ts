import { describe, expect, it } from "vitest";

import {
  evaluateEigenModeFieldReadGate,
  sortEigenModesPreservingSelection,
  type StableEigenModeRow,
} from "./eigenmodeInstanceModel";

const MODES: readonly StableEigenModeRow[] = [
  {
    modeId: "mode-alpha",
    branchId: "branch-1",
    sampleId: "case-0",
    frequencyHz: 14.2e9,
    qFactor: 45,
    topologyFingerprint: "mesh-fp-1",
    retainedByPolicy: true,
  },
  {
    modeId: "mode-beta",
    branchId: "branch-0",
    sampleId: "case-0",
    frequencyHz: 8.8e9,
    qFactor: 120,
    topologyFingerprint: "mesh-fp-1",
    retainedByPolicy: false,
  },
  {
    modeId: "mode-gamma",
    branchId: "branch-2",
    sampleId: "case-0",
    frequencyHz: 11.5e9,
    qFactor: 80,
    topologyFingerprint: "mesh-fp-old",
    retainedByPolicy: true,
  },
];

describe("analysis-eigensolve eigenmodeInstanceModel", () => {
  it("preserves selected modeId/branchId/sampleId across arbitrary table re-sorts", () => {
    const byFreq = sortEigenModesPreservingSelection(MODES, "frequency", "asc", "mode-beta");
    expect(byFreq.selectedRow?.modeId).toBe("mode-beta");
    expect(byFreq.selectedRowDisplayIndex).toBe(0);

    const byFreqDesc = sortEigenModesPreservingSelection(MODES, "frequency", "desc", "mode-beta");
    expect(byFreqDesc.selectedRow?.modeId).toBe("mode-beta");
    expect(byFreqDesc.selectedRowDisplayIndex).toBe(2);

    const byQ = sortEigenModesPreservingSelection(MODES, "qFactor", "desc", "mode-beta");
    expect(byQ.selectedRow?.modeId).toBe("mode-beta");
    expect(byQ.selectedRow?.branchId).toBe("branch-0");
    expect(byQ.selectedRowDisplayIndex).toBe(0);
  });

  it("blocks only unsafe field fetch on retention omission or stale mesh while keeping table interactive", () => {
    const omitted = evaluateEigenModeFieldReadGate(MODES[1]!, "mesh-fp-1", "top-1 only");
    expect(omitted.fieldGate.canFetchField).toBe(false);
    expect(omitted.fieldGate.blockedCode).toBe("mode_field_omitted_by_retention");
    expect(omitted.fieldGate.spectrumRemainsInteractive).toBe(true);

    const stale = evaluateEigenModeFieldReadGate(MODES[2]!, "mesh-fp-1");
    expect(stale.fieldGate.canFetchField).toBe(false);
    expect(stale.fieldGate.blockedCode).toBe("stale_eigen_mode_mesh");
    expect(stale.fieldGate.selectionRemainsPreserved).toBe(true);

    const ok = evaluateEigenModeFieldReadGate(MODES[0]!, "mesh-fp-1");
    expect(ok.fieldGate.canFetchField).toBe(true);
  });
});

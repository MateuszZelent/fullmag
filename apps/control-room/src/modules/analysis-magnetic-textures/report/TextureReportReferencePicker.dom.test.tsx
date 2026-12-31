// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import type { MultiRunSweepComparisonRow } from "../magneticTexturesTypes";
import { eligibleTextureReportReferences, TextureReportReferencePicker } from "./TextureReportReferencePicker";

function row(id: string, eligible: boolean): MultiRunSweepComparisonRow {
  return {runId:id,label:id,resultId:id,comparisonEligible:eligible,parameterName:"field",
    parameterValue:1,parameterUnit:"T",coreCount:1,meanSpeedMS:null,hallAngleDeg:null,
    gyrotropicFreqGHz:null,doubletSplittingMHz:null,status:"ok"};
}

describe("report reference selection", () => {
  it("only offers distinct qualified results for a qualified primary", () => {
    const rows = [row("primary",true),row("other",true),row("other",true),row("failed",false)];
    expect(eligibleTextureReportReferences(rows,"primary").map(r=>r.resultId)).toEqual(["other"]);
    expect(eligibleTextureReportReferences(rows,"failed")).toEqual([]);
    expect(eligibleTextureReportReferences(rows,null)).toEqual([]);
  });

  it("returns the chosen reference or no reference", () => {
    (globalThis as {IS_REACT_ACT_ENVIRONMENT?:boolean}).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onChange = vi.fn();
    try {
      act(() => root.render(<TextureReportReferencePicker rows={[row("other",true)]} selectedId={null} onChange={onChange} />));
      const select = container.querySelector("select")!;
      act(() => { select.value = "other"; select.dispatchEvent(new Event("change",{bubbles:true})); });
      expect(onChange).toHaveBeenLastCalledWith("other");
      act(() => { select.value = ""; select.dispatchEvent(new Event("change",{bubbles:true})); });
      expect(onChange).toHaveBeenLastCalledWith(null);
    } finally { act(() => root.unmount()); container.remove(); }
  });
});

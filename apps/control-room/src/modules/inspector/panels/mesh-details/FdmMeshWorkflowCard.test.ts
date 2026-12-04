import { describe, expect, it } from "vitest";

import { describeFdmCellSizeState } from "./FdmMeshWorkflowCard";

describe("FDM Cell size workflow status", () => {
  it("distinguishes defaults, drafts and saved scene values with the commit action", () => {
    expect(describeFdmCellSizeState({ saved: false, modified: false, canAutoSave: true, cellText: "2 × 2 × 2 nm" })).toEqual({
      label: "Default",
      summary: "2 × 2 × 2 nm · Default; Build Grid saves and applies this spacing.",
    });
    expect(describeFdmCellSizeState({ saved: false, modified: true, canAutoSave: true, cellText: "3 × 3 × 3 nm" }).label).toBe("Draft");
    expect(describeFdmCellSizeState({ saved: true, modified: false, canAutoSave: false, cellText: "2 × 2 × 2 nm" }).label).toBe("Saved");
    expect(describeFdmCellSizeState({ saved: false, modified: false, canAutoSave: false }).label).toBe("Not set");
  });
});

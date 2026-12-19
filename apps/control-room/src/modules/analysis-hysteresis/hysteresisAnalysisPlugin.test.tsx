import { describe, expect, it } from "vitest";

import hysteresisAnalysisPlugin, {
  HYSTERESIS_RIGHT_TOOL_PANELS,
} from "./public";

describe("analysis-hysteresis plugin contract", () => {
  it("exports default AnalyzeModulePlugin (id: analysis.hysteresis) with 5 right tool panels", () => {
    expect(hysteresisAnalysisPlugin.id).toBe("analysis.hysteresis");
    expect(hysteresisAnalysisPlugin.label).toBe("Hysteresis");
    expect(hysteresisAnalysisPlugin.supportsBatchFolder).toBe(true);
    expect(hysteresisAnalysisPlugin.acceptsSources).toEqual([
      "active-study",
      "saved-run",
      "folder-batch",
    ]);
    expect(hysteresisAnalysisPlugin.acceptsDatasetKinds).toContain("hysteresis_loop");
    expect(hysteresisAnalysisPlugin.acceptsDatasetKinds).toContain("saved_scalar_trace");
    expect(typeof hysteresisAnalysisPlugin.LeftPanel).toBe("function");
    expect(typeof hysteresisAnalysisPlugin.CenterWorkspace).toBe("function");

    expect(HYSTERESIS_RIGHT_TOOL_PANELS.map((panel) => panel.label)).toEqual([
      "Loop & Branches",
      "Supervisor",
      "Field State 2D/3D",
      "Compare Runs",
      "Export & Python",
    ]);
    expect(hysteresisAnalysisPlugin.RightToolPanels.length).toBe(5);
  });
});

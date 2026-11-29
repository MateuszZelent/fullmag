import { describe, expect, it } from "vitest";

import runsAnalysisPlugin, {
  DirectoryBrowserDialog,
  RUNS_RIGHT_TOOL_PANELS,
} from "./public";

describe("analysis-runs plugin contract", () => {
  it("exports default AnalyzeModulePlugin (id: analysis.runs) with 4 right tool panels and named DirectoryBrowserDialog", () => {
    expect(runsAnalysisPlugin.id).toBe("analysis.runs");
    expect(runsAnalysisPlugin.label).toBe("Runs & Sweeps");
    expect(runsAnalysisPlugin.supportsBatchFolder).toBe(true);
    expect(runsAnalysisPlugin.acceptsSources).toEqual([
      "active-study",
      "saved-run",
      "folder-batch",
      "standalone-file",
    ]);
    expect(typeof runsAnalysisPlugin.LeftPanel).toBe("function");
    expect(typeof runsAnalysisPlugin.CenterWorkspace).toBe("function");
    expect(typeof DirectoryBrowserDialog).toBe("function");

    expect(RUNS_RIGHT_TOOL_PANELS.map((panel) => panel.label)).toEqual([
      "Run Summary",
      "Compare & Refs",
      "Saved Recipes",
      "Export & Provenance",
    ]);
    expect(runsAnalysisPlugin.RightToolPanels.length).toBe(4);
  });
});

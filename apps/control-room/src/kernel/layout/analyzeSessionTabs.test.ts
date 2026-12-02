import { afterEach, describe, expect, it, vi } from "vitest";

import { analysisContextStore } from "../analysis/analysisContextStore";
import type { AnalysisSource } from "../analysis/analysisContextTypes";
import { analyzeShellState } from "./analyzeShellState";
import { analyzeSessionTabs } from "./analyzeSessionTabs";
import { homeView } from "./homeView";
import { instanceTabs } from "./instanceTabs";

const SOURCE_A: AnalysisSource = {
  kind: "saved-run",
  id: "saved-run:folder:/runs/permalloy_a",
  runId: "permalloy_a",
  folderPath: "/runs/permalloy_a",
  label: "permalloy_a",
};

const SOURCE_B: AnalysisSource = {
  kind: "folder-batch",
  id: "folder-batch:/runs/sweep_b",
  rootPath: "/runs/sweep_b",
  label: "sweep_b",
  memberPaths: [],
  discoveryRevision: 0,
};

const LIVE_SOURCE: AnalysisSource = {
  kind: "active-study",
  id: "active-study:live-1",
  sessionId: "live-1",
  label: "Live Study",
};

afterEach(() => {
  analyzeSessionTabs.resetForTests();
  analysisContextStore.reset();
  analyzeShellState.resetForTests();
  homeView.resetForTests();
  instanceTabs.resetForTests();
});

describe("analyzeSessionTabs", () => {
  it("opens multiple completely independent Analyze tabs and isolates their state", () => {
    const tab1 = analyzeSessionTabs.openNew({
      mode: "standalone-folder",
      initialAnalysisState: {
        activeSource: SOURCE_A,
        activeModuleId: "analysis.dispersion",
      },
    });
    expect(tab1.title).toBe("permalloy_a");
    expect(analysisContextStore.get().activeSource?.id).toBe(SOURCE_A.id);
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.dispersion");

    // Mutate Tab 1 state (split mode + pin + focus).
    analysisContextStore.setSplitMode("split-3d");
    analysisContextStore.pinCompareSource(SOURCE_A);
    analysisContextStore.setFocus({ frequencyHz: 9.4e9 });

    // Open a second independent Analyze tab with a different source & module.
    const tab2 = analyzeSessionTabs.openNew({
      mode: "standalone-folder",
      initialAnalysisState: {
        activeSource: SOURCE_B,
        activeModuleId: "analysis.hysteresis",
      },
    });

    expect(tab2.id).not.toBe(tab1.id);
    expect(tab2.title).toBe("sweep_b");
    expect(analyzeSessionTabs.getSnapshot().tabs).toHaveLength(2);
    expect(analyzeSessionTabs.getSnapshot().activeTabId).toBe(tab2.id);

    // Tab 2 starts clean with ZERO leakage from Tab 1.
    expect(analysisContextStore.get().activeSource?.id).toBe(SOURCE_B.id);
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.hysteresis");
    expect(analysisContextStore.get().splitMode).toBe("solo");
    expect(analysisContextStore.get().pinnedCompareSources).toEqual([]);
    expect(analysisContextStore.get().focus).toBeNull();

    // Switch back to Tab 1 — Tab 1's state is completely preserved.
    analyzeSessionTabs.activate(tab1.id);
    expect(analysisContextStore.get().activeSource?.id).toBe(SOURCE_A.id);
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.dispersion");
    expect(analysisContextStore.get().splitMode).toBe("split-3d");
    expect(analysisContextStore.get().pinnedCompareSources).toHaveLength(1);
    expect(analysisContextStore.get().focus).toEqual({ frequencyHz: 9.4e9 });

    // Switch back to Tab 2 — Tab 2's state is also preserved.
    analyzeSessionTabs.activate(tab2.id);
    expect(analysisContextStore.get().activeSource?.id).toBe(SOURCE_B.id);
    expect(analysisContextStore.get().activeModuleId).toBe("analysis.hysteresis");
    expect(analysisContextStore.get().splitMode).toBe("solo");
  });

  it("numbers multiple empty Analyze Studio tabs and auto-renames when a source loads", () => {
    const first = analyzeSessionTabs.openNew({ mode: "empty-session" });
    const second = analyzeSessionTabs.openNew({ mode: "empty-session" });

    expect(first.title).toBe("Analyze Studio");
    expect(second.title).toBe("Analyze Studio 2");

    // Loading a source inside the second tab auto-updates its title and mode.
    analysisContextStore.applyOpenTarget({
      source: SOURCE_B,
      moduleId: "analysis.postprocess",
    });

    const refreshedSecond = analyzeSessionTabs.getTab(second.id);
    expect(refreshedSecond?.title).toBe("sweep_b");
    expect(refreshedSecond?.mode).toBe("standalone-folder");
    expect(analyzeSessionTabs.getTab(first.id)?.title).toBe("Analyze Studio");
  });

  it("preserves and restores the live simulation's analysis state and viewport module on deactivate", () => {
    let activeViewport = "viewport-3d";
    const setViewport = vi.fn((next: string) => {
      activeViewport = next;
    });
    const unbind = analyzeSessionTabs.bindViewportRestore(
      () => activeViewport,
      setViewport,
    );

    try {
      analysisContextStore.applyOpenTarget({
        source: LIVE_SOURCE,
        moduleId: "analysis.eigensolve",
      });

      const tab = analyzeSessionTabs.openNew({
        mode: "standalone-folder",
        initialAnalysisState: {
          activeSource: SOURCE_A,
          activeModuleId: "analysis.resonance",
        },
      });
      activeViewport = "analysis-plots";

      expect(analysisContextStore.get().activeSource?.id).toBe(SOURCE_A.id);
      expect(analyzeSessionTabs.getSnapshot().activeTabId).toBe(tab.id);

      // Returning to the live simulation restores its own source, module, and viewport tab.
      analyzeSessionTabs.deactivate();
      expect(analyzeSessionTabs.getSnapshot().activeTabId).toBeNull();
      expect(analyzeSessionTabs.getSnapshot().tabs).toHaveLength(1);
      expect(analysisContextStore.get().activeSource?.id).toBe(LIVE_SOURCE.id);
      expect(analysisContextStore.get().activeModuleId).toBe("analysis.eigensolve");
      expect(setViewport).toHaveBeenCalledWith("viewport-3d");
    } finally {
      unbind();
    }
  });

  it("activates adjacent tab on close and clears activeTabId when the last tab closes", () => {
    const tab1 = analyzeSessionTabs.openNew({
      initialAnalysisState: { activeSource: SOURCE_A, activeModuleId: "analysis.runs" },
    });
    const tab2 = analyzeSessionTabs.openNew({
      initialAnalysisState: { activeSource: SOURCE_B, activeModuleId: "analysis.resonance" },
    });

    analyzeSessionTabs.close(tab2.id);
    expect(analyzeSessionTabs.takeClosed()).toBe(tab2.id);
    expect(analyzeSessionTabs.getSnapshot().activeTabId).toBe(tab1.id);
    expect(analysisContextStore.get().activeSource?.id).toBe(SOURCE_A.id);

    analyzeSessionTabs.close(tab1.id);
    expect(analyzeSessionTabs.getSnapshot()).toEqual({ tabs: [], activeTabId: null });
    expect(analysisContextStore.get().activeSource).toBeNull();
  });
});

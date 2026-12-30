import { afterEach, describe, expect, it, vi } from "vitest";

import { analysisContextStore } from "../analysis/analysisContextStore";
import type { AnalysisSource } from "../analysis/analysisContextTypes";
import { projectSolverResults } from "../analysis/workspace/solverResultsProjection";
import { analyzeWorkspaceStore } from "../analysis/workspace/analyzeWorkspaceStore";
import { analyzeShellState } from "./analyzeShellState";
import { ANALYZE_SESSION_TABS_STORAGE_KEY, analyzeSessionTabs } from "./analyzeSessionTabs";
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
  analyzeWorkspaceStore.reset();
  analyzeShellState.resetForTests();
  homeView.resetForTests();
  instanceTabs.resetForTests();
});

describe("analyzeSessionTabs", () => {
  it("does not claim in-memory results or running jobs survived a full page reload", () => {
    const data = new Map<string, string>();
    const storage = {
      setItem: (key: string, value: string) => data.set(key, value),
      getItem: (key: string) => data.get(key) ?? null,
      removeItem: (key: string) => data.delete(key),
    };
    vi.stubGlobal("window", { sessionStorage: storage });
    try {
      const tab = analyzeSessionTabs.openNew({ mode: "standalone-folder" });
      const instance = analyzeWorkspaceStore.createDraftInstance({
        moduleId: "analysis.fft-spectrum", label: "FFT A", draftParams: { window: "hann" },
      });
      const model = analyzeWorkspaceStore.createAnalyticalModelInstance({
        modelId: "fmr.kittel", label: "FMR", formulationId: "uniform_saturated",
      });
      const state = {
        ...analyzeWorkspaceStore.getWorkspaceState(),
        instances: [{ ...instance, status: "ready", resultDatasetId: "missing-payload" }],
        analyticalModels: [{ ...model, status: "running" }],
      };
      analyzeSessionTabs.resetForTests();
      storage.setItem(ANALYZE_SESSION_TABS_STORAGE_KEY, JSON.stringify({ tabs: [{ ...tab, workspaceState: state }] }));
      const restored = analyzeSessionTabs.getSnapshot().tabs[0]?.workspaceState;
      expect(restored?.instances[0]).toMatchObject({
        status: "stale", resultDatasetId: null, draftParams: { window: "hann" },
      });
      expect(restored?.analyticalModels[0]).toMatchObject({ status: "stale", activeAttempt: null });
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("isolates live stages, archive inspections, and save targets across a round trip", () => {
    const store = analyzeWorkspaceStore;
    store.reset("live-scope");
    const study = { study_pipeline: { version: "study_pipeline.v3", nodes: [{
      id: "eig-2", node_kind: "primitive", stage_kind: "eigenmodes", enabled: true, payload: {},
    }] } };
    store.registerSource(LIVE_SOURCE);
    store.setSolverResults(projectSolverResults({
      study, sources: store.get().sources, sourceInspections: {},
    }));
    expect(store.get().solverResults[0]?.stageId).toBe("eig-2");
    store.select({ kind: "solver-result", sourceId: LIVE_SOURCE.id, stageId: "eig-2" });
    const archive = analyzeSessionTabs.openNew({
      mode: "standalone-folder", initialAnalysisState: { activeSource: SOURCE_A },
    });
    expect(store.get().solverResults).toEqual([]);
    expect(store.get().lastProductBySolverStageKey).toEqual({});
    store.setSourceInspection(SOURCE_A.id, {
      status: "ready", capabilities: null, datasets: [], spatialAxisCount: null,
      isFemNodalTrajectory: false, isPartial: false, isSynthetic: false,
      inspectedRevision: "r1", errorMessage: null, trajectoryPath: "/archive/a.zarr",
    });
    store.setSidecarMeta({ folderPath: "/archive", revision: 6 });
    analyzeSessionTabs.openNew({ mode: "empty-session" });
    expect(store.get().sourceInspections).toEqual({});
    expect(store.get().sidecarMeta.folderPath).toBeNull();
    analyzeSessionTabs.activate(archive.id);
    expect(store.get().sourceInspections[SOURCE_A.id]?.trajectoryPath).toBe("/archive/a.zarr");
    expect(store.get().sidecarMeta.revision).toBe(6);
    expect(store.get().solverResults).toEqual([]);
    analyzeSessionTabs.deactivate();
    expect(store.get().documentOwnerKey).toBe("live-scope");
    expect(store.get().selection).toMatchObject({ kind: "solver-result", stageId: "eig-2" });
    expect(store.get().sidecarMeta.folderPath).toBeNull();
    expect(store.get().sourceInspections).toEqual({});
  });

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

  it("never restores a detached archive as the live study when the tab manager remounts", () => {
    const archive = analyzeSessionTabs.openNew({
      mode: "standalone-folder", initialAnalysisState: { activeSource: SOURCE_A },
    });
    analyzeWorkspaceStore.registerSource(SOURCE_A);
    const saved = analyzeSessionTabs.getTab(archive.id)!;

    // A module reload can recreate the tab manager while the bound kernel still owns this archive.
    analyzeSessionTabs.resetForTests();
    expect(analyzeWorkspaceStore.get().documentOwnerKey).toBe(`analyze-tab:${archive.id}`);
    const restoredId = analyzeSessionTabs.importCopy(saved)!;
    expect(analyzeSessionTabs.activate(restoredId)).toBe(true);
    analyzeSessionTabs.deactivate();

    expect(analyzeWorkspaceStore.get().documentOwnerKey).toBe("live-session");
    expect(analyzeWorkspaceStore.get().sources).toEqual([]);
    expect(analysisContextStore.get().activeSource).toBeNull();
    expect(analyzeSessionTabs.getTab(restoredId)?.workspaceState.sources[0]?.id).toBe(SOURCE_A.id);
  });

  it("detaches a stale tab owner on direct return to a live session after a remount", () => {
    analyzeSessionTabs.openNew({ initialAnalysisState: { activeSource: SOURCE_A } });
    analyzeSessionTabs.resetForTests();
    analyzeSessionTabs.deactivate();
    expect(analyzeWorkspaceStore.get().documentOwnerKey).toBe("live-session");
    expect(analysisContextStore.get().activeSource).toBeNull();

    analyzeWorkspaceStore.registerSource(LIVE_SOURCE);
    analyzeSessionTabs.deactivate();
    expect(analyzeWorkspaceStore.get().sources[0]?.id).toBe(LIVE_SOURCE.id);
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

  it("isolates AnalyzeWorkspaceStore (tree instances, folders, analytical models, drafts, selection) per Analyze tab", () => {
    const tab1 = analyzeSessionTabs.openNew({
      mode: "standalone-folder",
      initialAnalysisState: { activeSource: SOURCE_A },
    });
    const folder1 = analyzeWorkspaceStore.createFolder({
      label: "Tab 1 Folder",
      section: "analyses",
    });
    const inst1 = analyzeWorkspaceStore.createDraftInstance({
      moduleId: "analysis.fft-spectrum",
      label: "FFT Tab 1",
      sourceId: SOURCE_A.id,
      folderId: folder1.folderId,
      draftParams: { window: "blackman" },
    });
    expect(analyzeWorkspaceStore.get().instances).toHaveLength(1);
    expect(analyzeWorkspaceStore.get().folders).toHaveLength(1);

    // Open Tab 2 -> completely isolated workspace tree with zero leakage from Tab 1
    const tab2 = analyzeSessionTabs.openNew({
      mode: "standalone-folder",
      initialAnalysisState: { activeSource: SOURCE_B },
    });
    expect(analyzeWorkspaceStore.get().instances).toHaveLength(0);
    expect(analyzeWorkspaceStore.get().folders).toHaveLength(0);
    expect(analyzeWorkspaceStore.get().sources.map((s) => s.id)).toEqual([SOURCE_B.id]);

    const model2 = analyzeWorkspaceStore.createAnalyticalModelInstance({
      modelId: "kittel_fmr",
      modelVersion: "1.0.0",
      formulationId: "in_plane_thin_film",
      label: "Kittel Tab 2",
    });
    expect(analyzeWorkspaceStore.get().analyticalModels).toHaveLength(1);

    // Switching back to Tab 1 restores Tab 1's exact tree & unsaved draft
    analyzeSessionTabs.activate(tab1.id);
    expect(analyzeWorkspaceStore.get().instances.map((i) => i.instanceId)).toEqual([inst1.instanceId]);
    expect(analyzeWorkspaceStore.get().instances[0]?.draftParams.window).toBe("blackman");
    expect(analyzeWorkspaceStore.get().folders.map((f) => f.label)).toEqual(["Tab 1 Folder"]);
    expect(analyzeWorkspaceStore.get().analyticalModels).toHaveLength(0);

    // Switching back to Tab 2 restores Tab 2's analytical model
    analyzeSessionTabs.activate(tab2.id);
    expect(analyzeWorkspaceStore.get().analyticalModels.map((m) => m.modelInstanceId)).toEqual([
      model2.modelInstanceId,
    ]);
    expect(analyzeWorkspaceStore.get().instances).toHaveLength(0);
  });
});

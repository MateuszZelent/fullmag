import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";

import {
  createAnalysisContextStore,
  createAnalysisPersistenceAdapter,
  createAnalysisSourceAdapterRegistry,
  MAX_PINNED_COMPARE_SOURCES,
  openAnalyzeForSource,
  resolvePersistenceScopeForSource,
  type AnalysisDatasetDescriptor,
  type AnalysisSource,
  type SavedAnalysisRecord,
  type StorageLike,
} from "@/kernel/analysis";
import type {
  TrajectoryFolderScanResponse,
  WorkspaceBrowseEntry,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  buildCompareMatrixRows,
  buildEntriesFromProjectRuns,
  buildEntriesFromTrajectorySummaries,
  buildEntriesFromWorkspaceItems,
  buildEntryFromAnalysisSource,
  buildFolderBatchSourceFromScan,
  buildRunsProvenanceSnapshot,
  classifyBrowseEntrySelection,
  exportRunsCatalogJson,
  formatParamReadout,
  generateRunsReproPythonScript,
  groupAndFilterRunsShelf,
  mergeRecentFolders,
  normalizeDiscretizationLabel,
  normalizeStatusLabel,
  resolveDirectoryDialogSelection,
  RunsShelfRegistry,
  saveRecentFolderToStorage,
  sortBrowseEntries,
  validateHostPathInput,
} from "./runsAnalysisModel";

const MODULE_DIR = path.dirname(fileURLToPath(import.meta.url));
const RESULTS_NAVIGATOR_PUBLIC = path.resolve(MODULE_DIR, "../results-navigator/public.ts");

function createMemoryStorage(): StorageLike {
  const map = new Map<string, string>();
  return {
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => {
      map.set(key, value);
    },
    removeItem: (key) => {
      map.delete(key);
    },
  };
}

function collectFilesRecursive(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...collectFilesRecursive(full));
    } else if (/\.(ts|tsx)$/.test(entry.name) && !entry.name.includes(".test.")) {
      out.push(full);
    }
  }
  return out;
}

describe("analysis-runs pure model & shelf orchestration", () => {
  it("lists Active Study, Saved Project Runs, Workspace Folders, Folder Batches, and Standalone .zarr/.h5 in one flat shelf with zero contract gap or unknown labels", () => {
    const activeStudy: AnalysisSource = {
      kind: "active-study",
      id: "active-study:sess-1:run-live",
      sessionId: "sess-1",
      runId: "run-live",
      status: "running",
      label: "Active Permalloy Study",
      discretization: "fem",
    };

    const projectEntries = buildEntriesFromProjectRuns("proj-alpha", [
      {
        run_id: "run-fem-01",
        catalog_state: "ready",
        discretization: "fem",
        label: "FEM Nanodisk Modes",
        folder_path: "/data/projects/alpha/run-fem-01",
      },
      {
        run_id: "run-fdm-02",
        catalog_state: "completed",
        discretization: "fdm",
        label: "FDM Waveguide Dispersion",
        folder_path: "/data/projects/alpha/run-fdm-02",
      },
    ]);

    const workspaceEntries = buildEntriesFromWorkspaceItems([
      {
        id: "wi-1",
        kind: "result",
        name: "Saved Hysteresis Folder",
        path: "/mnt/hpc/hyst_run_01",
        status: "ready",
        meta: { discretization: "fdm" },
      },
    ]);

    const trajEntries = buildEntriesFromTrajectorySummaries([
      {
        path: "/mnt/hpc/trajectories/sinc_waveguide.zarr",
        name: "sinc_waveguide.zarr",
        format: "zarr_v2",
        size_bytes: 12_582_912,
        source: "workspace",
      },
      // Internal modal eigenmode archives must NOT appear as standalone Time-Domain trajectory cards
      {
        path: "/runs/session/stage/eigen/mode_fields.zarr",
        name: "mode_fields.zarr",
        format: "zarr_v2",
        size_bytes: 28_311_552,
        source: "workspace",
      },
      {
        path: "/runs/session/frequency_domain/k0_modes.h5",
        name: "k0_modes.h5",
        format: "hdf5",
        size_bytes: 4_194_304,
        source: "workspace",
      },
    ]);
    expect(
      trajEntries.map((entry) =>
        entry.source.kind === "standalone-file" ? entry.source.path : "",
      ),
    ).toEqual(["/mnt/hpc/trajectories/sinc_waveguide.zarr"]);

    const entries = [
      buildEntryFromAnalysisSource(activeStudy),
      ...projectEntries,
      ...workspaceEntries,
      ...trajEntries,
    ];

    const allItems = groupAndFilterRunsShelf(entries, { search: "", filter: "all" });
    expect(allItems.length).toBe(5);

    const serialized = JSON.stringify(allItems).toLowerCase();
    expect(serialized.includes("contract gap")).toBe(false);
    expect(serialized.includes('"unknown"')).toBe(false);

    // Filter pills work cleanly
    const femOnly = groupAndFilterRunsShelf(entries, { search: "", filter: "fem" });
    expect(femOnly.length).toBe(2);

    const fdmOnly = groupAndFilterRunsShelf(entries, { search: "", filter: "fdm" });
    expect(fdmOnly.length).toBe(2);

    const zarrOnly = groupAndFilterRunsShelf(entries, { search: "", filter: "zarr-h5" });
    expect(zarrOnly.length).toBe(1);
    expect(zarrOnly[0]?.kind).toBe("single");

    // Flat search matches title, path, or run id
    const searchHits = groupAndFilterRunsShelf(entries, { search: "waveguide", filter: "all" });
    expect(searchHits.length).toBe(2);
  });

  it("collapses sweep runs into 1 scrubbable SweepGroupCard sorted by numeric parameter value with Unicode minus and thin space", () => {
    const projectEntries = buildEntriesFromProjectRuns("proj-sweep", [
      {
        run_id: "field_050",
        discretization: "fdm",
        label: "H = 50 mT",
        folder_path: "/data/sweeps/kittel/H_050mT",
        sweep_group: "Kittel Field Sweep",
        sweep_param_name: "H_0",
        sweep_param_unit: "mT",
        sweep_param_value: 50,
      },
      {
        run_id: "field_neg20",
        discretization: "fdm",
        label: "H = -20 mT",
        folder_path: "/data/sweeps/kittel/H_-20mT",
        sweep_group: "Kittel Field Sweep",
        sweep_param_name: "H_0",
        sweep_param_unit: "mT",
        sweep_param_value: -20,
      },
      {
        run_id: "field_010",
        discretization: "fdm",
        label: "H = 10 mT",
        folder_path: "/data/sweeps/kittel/H_010mT",
        sweep_group: "Kittel Field Sweep",
        sweep_param_name: "H_0",
        sweep_param_unit: "mT",
        sweep_param_value: 10,
      },
    ]);

    const items = groupAndFilterRunsShelf(projectEntries, { search: "", filter: "sweeps" });
    expect(items.length).toBe(1);
    const card = items[0];
    expect(card?.kind).toBe("sweep-group");
    if (card?.kind === "sweep-group") {
      expect(card.entries.map((e) => e.sweepParamValue)).toEqual([-20, 10, 50]);
      expect(card.folderBatchSource.kind).toBe("folder-batch");
      expect(card.folderBatchSource.memberPaths.length).toBe(3);
      expect(formatParamReadout("H_0", -20, "mT")).toBe("H_0 = \u221220\u2009mT");
    }
  });

  it("pins up to 4 compare sources without wiping shelf entries on saved-run selection", async () => {
    const store = createAnalysisContextStore();
    const layoutMock = { setActiveViewportMainModule: vi.fn() };
    const shelf = new RunsShelfRegistry();

    const sources: AnalysisSource[] = Array.from({ length: 5 }, (_, idx) => ({
      kind: "saved-run",
      id: `saved-run:r${idx + 1}`,
      runId: `r${idx + 1}`,
      folderPath: `/data/runs/r${idx + 1}`,
      label: `Saved Run ${idx + 1}`,
      discretization: idx % 2 === 0 ? "fem" : "fdm",
    }));

    for (const src of sources) shelf.addSource(src);
    expect(shelf.getEntries().length).toBe(5);

    // Selecting a saved run must NOT wipe shelf entries
    await openAnalyzeForSource(
      { source: sources[0]!, moduleId: "analysis.runs" },
      {
        analysisContext: store,
        adapterRegistry: createAnalysisSourceAdapterRegistry(),
        layout: layoutMock,
      },
    );
    expect(store.get().activeSource?.id).toBe("saved-run:r1");
    expect(shelf.getEntries().length).toBe(5);

    // Pinning caps cleanly at MAX_PINNED_COMPARE_SOURCES (4)
    expect(store.pinCompareSource(sources[0]!)).toBe(true);
    expect(store.pinCompareSource(sources[1]!)).toBe(true);
    expect(store.pinCompareSource(sources[2]!)).toBe(true);
    expect(store.pinCompareSource(sources[3]!)).toBe(true);
    expect(store.pinCompareSource(sources[4]!)).toBe(false);
    expect(store.get().pinnedCompareSources.length).toBe(MAX_PINNED_COMPARE_SOURCES);

    const dsMap = new Map<string, readonly AnalysisDatasetDescriptor[]>([
      [
        "saved-run:r1",
        [
          {
            datasetId: "ds-1",
            sourceId: "saved-run:r1",
            kind: "hysteresis_loop",
            label: "M(H)",
            revision: "1",
            isDerived: false,
          },
        ],
      ],
    ]);
    const matrix = buildCompareMatrixRows(
      store.get().activeSource,
      store.get().pinnedCompareSources,
      dsMap,
    );
    expect(matrix.length).toBe(4);
    expect(matrix[0]?.role).toBe("Active");
    expect(matrix[0]?.datasetCount).toBe(1);
    expect(matrix[1]?.role).toBe("Pinned");
  });

  it("enforces Call C host path validation, sorts directory entries, and resolves folder-batch via scanTrajectoryFolder or standalone-file", async () => {
    expect(validateHostPathInput("").valid).toBe(false);
    expect(validateHostPathInput("../etc/passwd").valid).toBe(false);
    expect(validateHostPathInput("/data/runs/../secret").valid).toBe(false);
    expect(validateHostPathInput("relative/path").valid).toBe(false);
    expect(validateHostPathInput("/data/sim/kittel_sweep").valid).toBe(true);
    expect(validateHostPathInput("C:\\Simulations\\run1").valid).toBe(true);

    const unsorted: WorkspaceBrowseEntry[] = [
      { name: "notes.txt", path: "/data/notes.txt", kind: "file", readable: true },
      { name: "traj.zarr", path: "/data/traj.zarr", kind: "zarr", readable: true },
      { name: "alpha_dir", path: "/data/alpha_dir", kind: "dir", readable: true },
      { name: "run_01", path: "/data/run_01", kind: "run_dir", readable: true },
    ];
    const sorted = sortBrowseEntries(unsorted);
    expect(sorted.map((e) => e.kind)).toEqual(["run_dir", "dir", "zarr", "file"]);

    expect(classifyBrowseEntrySelection(unsorted[1]!, "file")).toBe("open-standalone-file");
    expect(classifyBrowseEntrySelection(unsorted[2]!, "folder")).toBe("navigate-dir");
    expect(classifyBrowseEntrySelection(unsorted[3]!, "folder")).toBe("open-saved-run");
    expect(
      classifyBrowseEntrySelection(
        { name: "locked", path: "/data/locked", kind: "dir", readable: false },
        "folder",
      ),
    ).toBe("unsupported");

    // Folder selection -> calls scanTrajectoryFolder and produces folder-batch with detected sweep
    const scanResponse: TrajectoryFolderScanResponse = {
      root_path: "/data/sweeps/bias",
      members: [
        { path: "/data/sweeps/bias/H_010mT.zarr", name: "H_010mT.zarr", kind: "trajectory", format: "zarr_v2", size_bytes: 1024, sweep_value: 10 },
        { path: "/data/sweeps/bias/H_020mT.zarr", name: "H_020mT.zarr", kind: "trajectory", format: "zarr_v2", size_bytes: 1024, sweep_value: 20 },
      ],
      detected_sweep: { name: "H", unit: "mT", source: "filename", values: [10, 20] },
      warnings: [],
    };
    const scanMock = vi.fn(async () => scanResponse);

    const folderOutcome = await resolveDirectoryDialogSelection({
      mode: "folder",
      targetPath: "/data/sweeps/bias",
      scanFolder: scanMock,
    });
    expect(scanMock).toHaveBeenCalledWith("/data/sweeps/bias");
    expect(folderOutcome.source.kind).toBe("folder-batch");
    if (folderOutcome.source.kind === "folder-batch") {
      expect(folderOutcome.source.memberPaths.length).toBe(2);
      expect(folderOutcome.source.sweepParameter?.name).toBe("H");
      expect(folderOutcome.source.sweepParameter?.unit).toBe("mT");
    }

    // Standalone .zarr/.h5 selection -> opens standalone-file directly into modular analysis.fft-spectrum
    const fileOutcome = await resolveDirectoryDialogSelection({
      mode: "file",
      targetPath: "/data/sweeps/bias/H_010mT.zarr",
      entry: { name: "H_010mT.zarr", path: "/data/sweeps/bias/H_010mT.zarr", kind: "zarr", readable: true },
    });
    expect(fileOutcome.source.kind).toBe("standalone-file");
    expect(fileOutcome.moduleId).toBe("analysis.fft-spectrum");

    // Build folder-batch source directly from scan
    const directBatch = buildFolderBatchSourceFromScan(scanResponse);
    expect(directBatch.id).toBe("folder-batch:/data/sweeps/bias");
  });

  it("persists Saved Recipes sessionlessly via AnalysisPersistenceAdapter and stores recent folders cleanly", async () => {
    const storage = createMemoryStorage();
    const recents = saveRecentFolderToStorage(
      { path: "/data/sim/run1", label: "run1", kind: "folder" },
      storage,
    );
    expect(recents.length).toBe(1);

    const merged = mergeRecentFolders(
      [{ id: "w1", kind: "result", name: "Result A", path: "/data/sim/resA" }],
      recents,
    );
    expect(merged.map((m) => m.path)).toEqual(["/data/sim/run1", "/data/sim/resA"]);

    const savedSource: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:/data/sim/run1",
      runId: "run1",
      folderPath: "/data/sim/run1",
      label: "Run 1",
      discretization: "fem",
    };

    const scope = resolvePersistenceScopeForSource(savedSource, false);
    expect(scope).toBe("folder-sidecar");

    // Simulate read-only directory (403) falling back cleanly to workspace-local
    const adapter = createAnalysisPersistenceAdapter(scope, {
      storage,
      getSidecar: async () => {
        throw { status: 404, message: "Not found" };
      },
      putSidecar: async () => {
        throw { status: 403, message: "Read-only" };
      },
    });

    const record: SavedAnalysisRecord = {
      recordId: "rec-1",
      kind: "pinned-view",
      sourceId: savedSource.id,
      moduleId: "analysis.runs",
      label: "Baseline Run 1",
      schemaVersion: "1",
      payload: { note: "baseline" },
      updatedAtIso: "2026-11-26T00:00:00.000Z",
    };
    await adapter.saveRecord(savedSource, record);
    const listed = await adapter.listRecords(savedSource);
    expect(listed.length).toBe(1);
    expect(listed[0]?.label).toBe("Baseline Run 1");

    const provenance = buildRunsProvenanceSnapshot(savedSource, [], []);
    expect(provenance.Discretization).toBe("FEM");
    expect(JSON.stringify(provenance).toLowerCase().includes("unknown")).toBe(false);

    expect(normalizeDiscretizationLabel(null, "saved-run")).not.toBe("unknown");
    expect(normalizeStatusLabel(null)).not.toBe("unknown");

    const exportedJson = exportRunsCatalogJson(savedSource, [], [], []);
    expect(exportedJson).toContain("saved-run:/data/sim/run1");
    expect(generateRunsReproPythonScript(savedSource)).toContain("/data/sim/run1");
  });

  it("enforces strict modularity, zero hygiene violations, and results-navigator backward compatibility", () => {
    const sourceFiles = collectFilesRecursive(MODULE_DIR);
    expect(sourceFiles.length).toBeGreaterThanOrEqual(6);

    for (const filePath of sourceFiles) {
      const content = readFileSync(filePath, "utf8");
      // Strict Modularity: zero imports from sibling analysis-* or analysis-plots or results-navigator
      expect(content).not.toMatch(/@\/modules\/analysis-(?!runs)/);
      expect(content).not.toMatch(/@\/modules\/results-navigator/);
      // Visual & API Hygiene
      expect(content).not.toMatch(/shadowBlur|shadowColor/);
      expect(content).not.toMatch(/data-state="active"|data-state='active'/);
      expect(content).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
      expect(content).not.toMatch(/\brgb\s*\(/);
      expect(content).not.toMatch(/\bfetch\s*\(/);
      expect(content).not.toMatch(/Math\.(min|max)\s*\(\s*\.\.\./);
      expect(content).not.toMatch(/"\/v2\//);
    }

    // Verify results-navigator/public.ts marks supersession and keeps inspector helpers
    const legacyPublic = readFileSync(RESULTS_NAVIGATOR_PUBLIC, "utf8");
    expect(legacyPublic).toContain('RESULTS_NAVIGATOR_SUPERSEDED_BY = "analysis.runs"');
    expect(legacyPublic).toContain("navigatorFieldSweepFromResource");
    expect(legacyPublic).toContain("formatFieldSweepSampleLabel");
  });
});

import { describe, expect, it } from "vitest";

import {
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  createAnalysisContextStore,
  createAnalyzeWorkspaceStore,
  openAnalyzeForSource,
  type AnalysisSourceCapabilities,
  type OpenAnalyzeForSourceInput,
} from "@/kernel/analysis";

import { shouldAutoRevealModelTab } from "../explorerStore";
import type { ModelTreeSnapshot } from "../explorerTypes";
import { buildModelTree, flattenExplorerNodes } from "./buildModelTree";
import {
  buildActiveStudyAnalysisSource,
  buildOpenAnalyzeInputForLink,
  buildModelResultsShortcutsNode,
  buildStageResultLink,
  MODEL_RESULTS_SHORTCUTS_ROOT_ID,
} from "./modelResultsShortcuts";
import {
  buildPhysicsFirstResultsTree,
  formatPhysicalFrequencySi,
  formatPhysicalModeLeafLabel,
  formatPhysicalResponseLeafLabel,
  physicsFirstResultsSnapshotFromResources,
} from "./resultsExplorerNodes";
import { buildStudyNodes } from "./study/studyExplorerNodes";

describe("COMSOL Living Links — Model Builder Results shortcuts & StageResultLink", () => {
  it("appends lightweight Results shortcut branch directly below Study with only All Runs & Folders… on an empty model", () => {
    const tree = buildModelTree(null);
    const sessionRoot = tree[0];
    expect(sessionRoot?.id).toBe("model:session");

    const topChildren = sessionRoot?.children ?? [];
    const studyIdx = topChildren.findIndex((node) => node.id === "model:study");
    const resultsIdx = topChildren.findIndex(
      (node) => node.id === MODEL_RESULTS_SHORTCUTS_ROOT_ID,
    );
    expect(studyIdx).toBeGreaterThanOrEqual(0);
    expect(resultsIdx).toBe(studyIdx + 1);

    const resultsNode = topChildren[resultsIdx]!;
    expect(resultsNode.kind).toBe("model.results.shortcuts");
    expect(resultsNode.label).toBe("Results");
    expect(resultsNode.children?.map((child) => child.label)).toEqual([
      "All Runs & Folders…",
    ]);

    const flatLabels = flattenExplorerNodes([resultsNode]).map((node) =>
      node.label.toLowerCase(),
    );
    for (const forbidden of [
      "solutionset",
      "member",
      "projection",
      "contract gap",
      "unavailable",
      "unknown",
    ]) {
      expect(flatLabels.some((label) => label.includes(forbidden))).toBe(false);
    }
  });

  it("shows ONLY applicable ready/partial physics shortcuts + always-visible All Runs & Folders…", () => {
    const snapshot: ModelTreeSnapshot = {
      domainDiscretization: "fem",
      study: {
        stages: [
          {
            index: 0,
            kind: "relax",
            stageId: "relax_1",
            status: "completed",
          },
          {
            index: 1,
            kind: "eigenmodes",
            stageId: "eigen_1",
            calculationMode: "free_modes",
            status: "completed",
            resultOutputCount: 12,
          },
          {
            index: 2,
            kind: "frequency_response",
            stageId: "fmr_1",
            calculationMode: "fmr_response",
            status: "running",
          },
          {
            index: 3,
            kind: "hysteresis",
            stageId: "hyst_1",
            status: "queued",
          },
        ],
      },
    };

    const shortcutsNode = buildModelResultsShortcutsNode(snapshot);
    const labels = (shortcutsNode.children ?? []).map((child) => child.label);
    // Only actually computed/running physics results appear under Results — static Relax does NOT
    // populate Time-Domain .zarr/.h5, and queued/absent Dispersion or Hysteresis are omitted.
    expect(labels).toEqual([
      "Eigenmodes",
      "FMR / χ(f)",
      "All Runs & Folders…",
    ]);
    expect(labels).not.toContain("Time-Domain .zarr / .h5");
    expect(labels).not.toContain("Hysteresis M(H)");
    expect(labels).not.toContain("Dispersion f(k)");

    const eigenShortcut = shortcutsNode.children?.find(
      (child) => child.id === `${MODEL_RESULTS_SHORTCUTS_ROOT_ID}:eigensolve`,
    );
    expect(eigenShortcut?.stageResultLink).toMatchObject({
      moduleId: "analysis.eigensolve",
      badgeLabel: "12 modes ↗",
      status: "ready",
      stageId: "eigen_1",
    });
    expect(eigenShortcut?.contextCommands).toContain(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID);
    const openInput = eigenShortcut?.contextCommandInputs?.[
      OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID
    ] as OpenAnalyzeForSourceInput;
    expect(openInput.moduleId).toBe("analysis.eigensolve");
    expect(openInput.source.kind).toBe("active-study");
  });

  it("omits uncomputed ANALYTIC MODEL placeholders and internal eigenmode mode_fields.zarr stores from Results", () => {
    const caps: AnalysisSourceCapabilities = {
      discretization: "fem",
      availableDatasets: [],
      supportedModules: ["analysis.runs"],
      supportsSpatial2D: false,
      supportsSpatial3D: false,
      supportsComparison: false,
      isPartial: false,
      hasMaterialParamsForAnalytic: true,
    };

    const shortcutsNode = buildModelResultsShortcutsNode(null, caps);
    const children = shortcutsNode.children ?? [];
    expect(children.map((c) => c.label)).toEqual(["All Runs & Folders…"]);
    expect(shortcutsNode.badge).toBe("Analyze");

    // Relax + k=0 Eigenmodes with an internal eigen/mode_fields.zarr store must show ONLY Eigenmodes
    const eigenOnlySnapshot: ModelTreeSnapshot = {
      domainDiscretization: "fem",
      materials: [{ id: "py", label: "Permalloy", propertyKeys: ["Ms", "Aex"] }],
      study: {
        stages: [
          { index: 0, kind: "relax", stageId: "relax_1", status: "completed" },
          {
            index: 1,
            kind: "eigenmodes",
            stageId: "eigen_1",
            calculationMode: "free_modes",
            status: "completed",
            resultOutputCount: 28,
          },
        ],
      },
    };
    const eigenResults = buildModelResultsShortcutsNode(eigenOnlySnapshot, {
      artifacts: {
        data: [
          {
            id: "a1",
            path: "/runs/epoch-1/analysis/frequency_domain/generations/abc/eigen/mode_fields.zarr",
          },
        ],
      },
    } as never);
    expect(eigenResults.badge).toBe("1 ready");
    expect((eigenResults.children ?? []).map((c) => c.label)).toEqual([
      "Eigenmodes",
      "All Runs & Folders…",
    ]);

    // Single-point k=0 (Γ) eigensolve explicitly labels "Eigenmodes · k = 0 (FMR)"
    // and does NOT falsely advertise "Dispersion f(k)" even when a 1-sample eigen/dispersion.csv is ready.
    const k0Results = buildModelResultsShortcutsNode(eigenOnlySnapshot, {
      frequencyDomainManifest: {
        result_manifest: {
          status: "ready",
          payload: {
            study_product: "modal_eigen",
            validated_scope: "fem_k0_periodic_airbox_p1_double_cpu_slepc",
          },
        },
      },
      frequencyDomainSpectrum: {
        status: "ready",
        payload: {
          mode_count: 28,
          samples: [{ sample_id: "k-sample-0000", label: "Γ", k_vector: [0, 0, 0], modes: [] }],
        },
      },
      frequencyDomainDispersion: {
        status: "ready",
        text: "sample_index,sample_id,frequency_hz\n0,k-sample-0000,5.26e9\n0,k-sample-0000,5.27e9\n",
      },
    } as never);
    expect(k0Results.badge).toBe("1 ready");
    expect((k0Results.children ?? []).map((c) => c.label)).toEqual([
      "Eigenmodes · k = 0 (FMR)",
      "All Runs & Folders…",
    ]);
    expect(k0Results.children?.[0]?.badge).toBe("k=0 · 28 modes ↗");

    // Multi-k eigensolve explicitly labels "Eigenmodes · Dispersion f(k)" AND enables Dispersion f(k).
    const multiKResults = buildModelResultsShortcutsNode(eigenOnlySnapshot, {
      frequencyDomainSpectrum: {
        status: "ready",
        payload: {
          samples: [
            { sample_id: "k-0", label: "Γ", k_vector: [0, 0, 0], modes: [] },
            { sample_id: "k-1", label: "X", k_vector: [1e7, 0, 0], modes: [] },
          ],
        },
      },
    } as never);
    expect((multiKResults.children ?? []).map((c) => c.label)).toEqual([
      "Eigenmodes · Dispersion f(k)",
      "Dispersion f(k)",
      "All Runs & Folders…",
    ]);
    expect(multiKResults.children?.[0]?.badge).toBe("f(k) · 2 k-pts ↗");
  });

  it("attaches StageResultLink metadata & context menu across all physics stages (ready and running/partial)", () => {
    const studyNode = buildStudyNodes({
      stages: [
        {
          index: 0,
          kind: "eigenmodes",
          stageId: "eigen_free",
          calculationMode: "free_modes",
          status: "completed",
          resultOutputCount: 8,
        },
        {
          index: 1,
          kind: "eigenmodes",
          stageId: "eigen_disp",
          calculationMode: "dispersion_modal",
          kSamplingKind: "path",
          status: "completed",
        },
        {
          index: 2,
          kind: "frequency_response",
          stageId: "fmr_sweep",
          calculationMode: "fmr_response",
          status: "running",
        },
        {
          index: 3,
          kind: "frequency_response",
          stageId: "resp_map",
          calculationMode: "response_map",
          status: "completed",
        },
        {
          index: 4,
          kind: "fft_response",
          stageId: "fft_k",
          fftAnalysis: "finite_k",
          status: "completed",
        },
        {
          index: 5,
          kind: "fft_response",
          stageId: "fft_gamma",
          fftAnalysis: "gamma",
          status: "completed",
        },
        {
          index: 6,
          kind: "hysteresis",
          stageId: "hyst_loop",
          status: "running",
          hysteresisCurrentPointIndex: 14,
        },
        {
          index: 7,
          kind: "run",
          stageId: "run_zarr",
          status: "running",
          hasAutosaveTrajectory: true,
          resultOutputCount: 512,
        },
        {
          index: 8,
          kind: "antenna_field_solve",
          stageId: "ant_1",
          status: "completed",
        },
        {
          index: 9,
          kind: "add_field_drive",
          stageId: "drive_1",
          status: "completed",
        },
        {
          index: 10,
          kind: "run",
          stageId: "run_not_started",
          status: "queued",
        },
      ],
    });

    const stageNodes = studyNode.children?.find((n) => n.kind === "study.stages")?.children ?? [];
    const byStageId = new Map(stageNodes.map((n) => [n.stageId, n]));

    expect(byStageId.get("eigen_free")?.stageResultLink).toMatchObject({
      moduleId: "analysis.eigensolve",
      badgeLabel: "8 modes ↗",
      status: "ready",
    });
    expect(
      byStageId.get("eigen_free")?.contextCommandLabels?.[OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID],
    ).toBe("Open in Analyze → Eigensolve");

    expect(byStageId.get("eigen_disp")?.stageResultLink?.moduleId).toBe("analysis.eigensolve");
    expect(byStageId.get("fmr_sweep")?.stageResultLink).toMatchObject({
      moduleId: "analysis.resonance",
      status: "partial",
    });
    expect(byStageId.get("resp_map")?.stageResultLink?.moduleId).toBe("analysis.dispersion");
    expect(byStageId.get("fft_k")?.stageResultLink?.moduleId).toBe("analysis.dispersion");
    expect(byStageId.get("fft_gamma")?.stageResultLink?.moduleId).toBe("analysis.resonance");
    expect(byStageId.get("hyst_loop")?.stageResultLink).toMatchObject({
      moduleId: "analysis.hysteresis",
      badgeLabel: "15 pts ↗",
      status: "partial",
    });
    expect(byStageId.get("run_zarr")?.stageResultLink).toMatchObject({
      moduleId: "analysis.time-traces",
      badgeLabel: "512 frames (live) ↗",
      status: "partial",
    });
    expect(byStageId.get("ant_1")?.stageResultLink).toMatchObject({
      moduleId: "analysis.resonance",
      rightToolId: "antenna",
      status: "ready",
    });
    expect(byStageId.get("drive_1")?.stageResultLink).toBeUndefined();
    expect(byStageId.get("run_not_started")?.stageResultLink).toBeUndefined();
    expect(
      buildStageResultLink({ index: 0, kind: "relax", stageId: "relax_idle", status: "ready" }),
    ).toBeNull();
  });

  it.each(["run", "eigenmodes"] as const)("opens a live %s shortcut on its stage without creating a result instance", async (kind) => {
    const link = buildStageResultLink({
      index: 1, kind, stageId: "second", status: "completed", resultOutputCount: 6,
    });
    expect(link).toBeTruthy();
    const analyzeWorkspace = createAnalyzeWorkspaceStore();
    const analysisContext = createAnalysisContextStore();
    const sessionId = "session-a";
    const source = buildActiveStudyAnalysisSource({ sessionId, runId: "published" });
    analyzeWorkspace.registerSource(source);
    const input = buildOpenAnalyzeInputForLink(link!, { sessionId, runId: source.runId });
    const opened = await openAnalyzeForSource(input, { analyzeWorkspace, analysisContext });
    expect(opened.source.id).toBe(source.id);
    expect(analyzeWorkspace.get().selection).toMatchObject({
      kind: "solver-result", sourceId: source.id, stageId: "second",
    });
    expect(analyzeWorkspace.get().instances).toHaveLength(0);
    expect(analyzeWorkspace.get().sources).toHaveLength(1);
    expect(analysisContext.get().focus?.stageId).toBe("second");
  });

  it("removes hidden Model -> Object -> Active Analysis Overlay injection", () => {
    const tree = buildModelTree(
      {
        objects: [{ id: "film", label: "Permalloy Film", objectRole: "magnet" }],
      },
      {
        activeAnalysisFieldOverlay: {
          fieldId: "analysis:eigen:sample-0001:mode-0001",
          label: "Mode 1 · 12.03 GHz",
          query: { component: "full", phase_rad: 0, scope_kind: "full", view: "real" },
          source: "eigen-mode",
        },
      },
    );

    const flat = flattenExplorerNodes(tree);
    expect(flat.some((n) => n.kind === "object.mode_visualization")).toBe(false);
    expect(flat.some((n) => n.label === "Active Analysis Overlay")).toBe(false);
  });

  it("removes permanent contract gap nodes from Results tree and formats mode/response leaves with SI units", () => {
    const emptyTree = buildPhysicsFirstResultsTree({
      entries: [],
      resultContextRunId: "run-clean",
    });
    const emptyLabels = flattenExplorerNodes(emptyTree).map((n) => n.label);
    expect(emptyLabels).not.toContain("Analysis Views unavailable");
    expect(emptyLabels).not.toContain("Derived Values unavailable");
    expect(emptyLabels).not.toContain("Tables unavailable");
    expect(emptyLabels).not.toContain("Exports unavailable");

    expect(formatPhysicalFrequencySi(12.03e9)).toBe("12.03\u2009GHz");
    expect(formatPhysicalFrequencySi(450e6)).toBe("450.00\u2009MHz");
    expect(formatPhysicalModeLeafLabel(0, 12.03e9)).toBe("Mode 1 · 12.03\u2009GHz");
    expect(formatPhysicalModeLeafLabel(2, 14.5e9, 15e6)).toBe(
      "Mode 3 · 14.50\u2009GHz · k = 15.0\u2009rad/µm",
    );
    expect(formatPhysicalResponseLeafLabel(9.75e9, 4)).toBe("Response · 9.75\u2009GHz");

    const adapted = physicsFirstResultsSnapshotFromResources({
      currentRun: { revision: 3, run_id: "run-si" },
      manifest: {
        result_manifest: {
          payload: {
            equilibrium_identity: "eq-1",
            requested_execution: { boundary_context: "finite_open" },
            revision: "eigen-r1",
            stage_id: "eigen_1",
            study_product: "modal_eigen",
          },
          status: "ready",
        },
      },
      spectrum: {
        payload: {
          modes: [
            {
              frequency_hz: 12.03e9,
              mode_field_id: "analysis:eigen:sample-0000:mode-0000",
              mode_field_resource_key:
                "data/fields/analysis:eigen:sample-0000:mode-0000",
              raw_mode_index: 0,
              sample_index: 0,
            },
          ],
        },
        status: "ready",
      },
    });
    const modeLabel = adapted.snapshot.entries[0]?.analysisFieldTargets?.[0]?.label ?? "";
    expect(modeLabel).toBe("Mode 1 · 12.03\u2009GHz");
    expect(modeLabel.toLowerCase()).not.toContain("unknown");
    expect(modeLabel).not.toContain("Sample 0");
  });

  it("never auto-yanks Explorer back to Model when focusing analysis modes, shortcuts, or working in Analyze", () => {
    expect(
      shouldAutoRevealModelTab(
        "results:run:1:mode-0",
        "model:object:film:visualization:mode-visualization",
        "results",
      ),
    ).toBe(false);
    expect(
      shouldAutoRevealModelTab(
        "results:run:1",
        "model:results:shortcuts:eigensolve",
        "results",
      ),
    ).toBe(false);
    expect(
      shouldAutoRevealModelTab("results:run:1", "model:object:film", "results", {
        activeViewportMainModuleId: "analysis-plots",
      }),
    ).toBe(false);
    expect(
      shouldAutoRevealModelTab("results:run:1", "model:object:film", "results", {
        selectedRefType: "frequency-domain",
      }),
    ).toBe(false);
    // Genuine live 3D model selection still reveals Model tab when on Live viewport.
    expect(
      shouldAutoRevealModelTab("results:field:m", "model:object:film", "results", {
        activeViewportMainModuleId: "viewport-3d",
        selectedRefType: "scene-object",
      }),
    ).toBe(true);
  });

  it("scopes active-study source IDs by sessionId and apiBaseUrl so distinct workspaces with identical runId never collide", () => {
    const sessA = buildActiveStudyAnalysisSource({
      runId: "run-1",
      sessionId: "sess-a",
    });
    const sessB = buildActiveStudyAnalysisSource({
      runId: "run-1",
      sessionId: "sess-b",
    });
    const remoteA = buildActiveStudyAnalysisSource({
      runId: "run-1",
      sessionId: "sess-a",
      apiBaseUrl: "https://proxy.example/team-a",
    });
    const remoteB = buildActiveStudyAnalysisSource({
      runId: "run-1",
      sessionId: "sess-a",
      apiBaseUrl: "https://proxy.example/team-b",
    });

    expect(sessA.id).not.toBe(sessB.id);
    expect(remoteA.id).not.toBe(remoteB.id);
    expect(sessA.id).toContain("sess-a");
    expect(sessB.id).toContain("sess-b");
  });
});

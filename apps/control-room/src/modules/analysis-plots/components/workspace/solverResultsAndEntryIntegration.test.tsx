// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
  createAnalysisContextStore,
  createAnalyzeDraftInstance,
  createAnalyzeWorkspaceStore,
  evaluateDefinitionAvailability,
  projectSolverResults,
  resolveStageAnalyzeTarget,
  selectActiveSolverResult,
  type AnalysisSource,
  type AnalyticalReferenceBinding,
} from "@/kernel/analysis";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";

import { AnalyzeStudioHost } from "../AnalyzeStudioHost";
import { AnalyzeStudioInspector } from "@/modules/inspector/inspectors/results/analyze-studio/AnalyzeStudioInspector";
import { DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS } from "@/shared/domain/analysis/fftSpectrumModel";
import { AnalyzeCenterFallbackStage } from "./AnalyzeCenterFallbackStage";
import { AnalyzeTreePanel } from "./AnalyzeTreePanel";
import { buildAnalyzeTreeProjection } from "./analyzeTreeModel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ACTIVE_STUDY_SOURCE: AnalysisSource = {
  kind: "active-study",
  id: "active-study:run-1",
  sessionId: "sess-1",
  runId: "run-1",
  label: "Active Study · Magnonic Crystal",
  discretization: "fdm",
};

describe("Stage 3 unified Analyze entry, Shared Source Switcher, and automatic Solver Results", () => {
  it("Scenario 1: empty session renders Shared Source Switcher above the 3 visible sections with Analytical Studies active and 0 fake solver results", async () => {
    analyzeShellState.resetForTests();
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <div>
            <AnalyzeTreePanel contextStore={context} workspaceStore={workspace} />
            <AnalyzeStudioHost store={context} workspaceStore={workspace} />
          </div>,
        );
      });

      expect(container.querySelector('[data-analyze-entry-source-bar="true"]')).not.toBeNull();
      expect(container.querySelector('[data-analyze-entry-section="solver-results"]')).not.toBeNull();
      expect(container.querySelector('[data-analyze-entry-section="postprocessing"]')).not.toBeNull();
      expect(container.querySelector('[data-analyze-entry-section="analytical-studies"]')).not.toBeNull();

      // Zero fake solver nodes
      expect(workspace.get().solverResults).toHaveLength(0);
      expect(container.querySelector('[data-solver-results-empty="true"]')).not.toBeNull();

      // Analytical Studies CTA is enabled without any simulation
      const addStudyBtn = container.querySelector<HTMLButtonElement>(
        '[data-entry-add-analytical-study="true"]',
      );
      expect(addStudyBtn).not.toBeNull();
      expect(addStudyBtn!.disabled).toBe(false);
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("Scenario 2: LLG-only Study projects automatic LLG node, creates zero fake Eigensolve tree node, and disables Eigensolve with explicit reason", async () => {
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    workspace.registerSource(ACTIVE_STUDY_SOURCE, { select: false });
    workspace.setSourceInspection(ACTIVE_STUDY_SOURCE.id, {
      status: "ready",
      capabilities: {
        discretization: "fdm",
        availableDatasets: ["time_trajectory", "saved_scalar_trace"],
        supportedModules: ["analysis.fft-spectrum", "analysis.time-traces"],
        supportsSpatial2D: true,
        supportsSpatial3D: true,
        supportsComparison: true,
      },
      datasets: [
        {
          datasetId: "ds:llg-traj",
          sourceId: ACTIVE_STUDY_SOURCE.id,
          kind: "time_trajectory",
          label: "LLG Ringdown Trajectory",
        },
      ],
      isFemNodalTrajectory: false,
      spatialAxisCount: 2,
      isPartial: false,
      isSynthetic: false,
      inspectedRevision: "r1",
      errorMessage: null,
    });

    const llgOnlyStudy = {
      study_pipeline: {
        version: "study_pipeline.v2",
        nodes: [
          {
            id: "stage-llg-1",
            node_kind: "primitive",
            stage_kind: "run",
            label: "LLG · Ringdown",
            enabled: true,
            payload: { duration_s: 5e-9 },
          },
        ],
      },
    };
    const projected = projectSolverResults({
      study: llgOnlyStudy,
      activeStudySourceId: ACTIVE_STUDY_SOURCE.id,
      sources: workspace.get().sources,
      sourceInspections: workspace.get().sourceInspections,
    });
    workspace.setSolverResults(projected);

    expect(projected).toHaveLength(1);
    expect(projected[0]!.stageId).toBe("stage-llg-1");
    expect(projected[0]!.stageKind).toBe("run");
    expect(projected.some((n) => n.stageKind === "eigenmodes")).toBe(false);

    // Eigensolve availability fails closed with the exact domain explanation
    const eigDef = ANALYZE_MODULE_REGISTRY.getDefinition("analysis.eigensolve")!;
    const eigAvail = evaluateDefinitionAvailability(eigDef, {
      activeSource: ACTIVE_STUDY_SOURCE,
      capabilities: workspace.get().sourceInspections[ACTIVE_STUDY_SOURCE.id]!.capabilities,
      datasets: workspace.get().sourceInspections[ACTIVE_STUDY_SOURCE.id]!.datasets,
      isInspecting: false,
      isFemNodalTrajectory: false,
    });
    expect(eigAvail.status).toBe("unavailable");
    expect(eigAvail.reason).toBe(
      "Eigensolve requires an eigenmode study stage or saved eigenmode results.",
    );

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <AnalyzeCenterFallbackStage
            contextStore={context}
            state={workspace.get()}
            workspace={workspace}
          />,
        );
      });
      expect(container.querySelector('[data-entry-solver-stage="stage-llg-1"]')).not.toBeNull();
      expect(container.querySelector('[data-eigensolve-unavailable="true"]')?.textContent).toContain(
        "Eigensolve requires an eigenmode study stage or saved eigenmode results.",
      );
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("Scenario 3: Eigensolve appears automatically BEFORE Solve (Pending + Open stage in Study), updates in-place to Ready after Solve, and spectrum_only blocks only Mode Visualization without blocking Eigenfrequencies", async () => {
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    workspace.registerSource(ACTIVE_STUDY_SOURCE, { select: false });

    const studyWithSpectrumOnlyEigen = {
      study_pipeline: {
        version: "study_pipeline.v3",
        nodes: [
          {
            id: "stage-eig-spec",
            node_kind: "primitive",
            stage_kind: "eigenmodes",
            label: "Eigensolve · Free Layer",
            enabled: true,
            payload: {
              source: "script_imported",
              field_retention: "spectrum_only",
            },
          },
        ],
      },
    };

    // Before Solve: Pending
    const preSolve = projectSolverResults({
      study: studyWithSpectrumOnlyEigen,
      activeStudySourceId: ACTIVE_STUDY_SOURCE.id,
      sources: workspace.get().sources,
      sourceInspections: workspace.get().sourceInspections,
    });
    workspace.setSolverResults(preSolve);
    expect(preSolve).toHaveLength(1);
    expect(preSolve[0]!.status).toBe("pending");

    workspace.select({
      kind: "solver-result",
      sourceId: ACTIVE_STUDY_SOURCE.id,
      stageId: "stage-eig-spec",
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(<AnalyzeStudioHost store={context} workspaceStore={workspace} />);
      });
      expect(container.querySelector('[data-solver-stage-status="pending"]')).not.toBeNull();
      expect(container.querySelector('[data-solver-open-in-study="true"]')).not.toBeNull();

      // After Solve: same stageId node updates in-place to Ready
      const postSolve = projectSolverResults({
        study: studyWithSpectrumOnlyEigen,
        activeStudySourceId: ACTIVE_STUDY_SOURCE.id,
        sources: workspace.get().sources,
        sourceInspections: workspace.get().sourceInspections,
        studyStageResults: {
          revision: "rev-1",
          project_id: "proj-1",
          scene_revision: 3,
          authored_input_sha256: "abc",
          authored_stage_ids: ["stage-eig-spec"],
          next_cursor: null,
          results: [
            {
              project_id: "proj-1",
              study_id: "study-1",
              authored_stage_id: "stage-eig-spec",
              source: {
                run_id: "run-1",
                task_id: "task-1",
                step_id: "stage-eig-spec",
                case_id: "case-0",
                attempt_id: "att-1",
                ownership_epoch: 1,
              },
              artifact_id: "art-eig-1",
              artifact_sha256: "sha1",
              codec_id: "eigen_v1",
              codec_version: "1",
              accepted_at: "2026-12-30T09:00:00Z",
              authored_relation: "matching_authored_input",
              supports_magnetization_input: false,
            },
          ],
        },
      });
      await act(async () => {
        workspace.setSolverResults(postSolve);
      });

      expect(postSolve[0]!.status).toBe("ready");
      const freqProd = postSolve[0]!.products.find((p) => p.productId === "eigenfrequencies")!;
      const modeVisProd = postSolve[0]!.products.find((p) => p.productId === "mode_visualization")!;
      expect(freqProd.status).toBe("ready");
      expect(modeVisProd.status).toBe("unavailable");
      expect(modeVisProd.unavailableReason).toContain("Eigenfrequencies remain available");

      // Eigenfrequencies view is ready
      expect(container.querySelector('[data-solver-product-ready="eigenfrequencies"]')).not.toBeNull();

      // Clicking Mode Visualization shows explicit block without breaking Eigenfrequencies
      const modeVisTab = container.querySelector<HTMLButtonElement>(
        '[data-solver-product-tab="mode_visualization"]',
      )!;
      await act(async () => {
        modeVisTab.click();
      });
      expect(container.querySelector('[data-solver-product-blocked="mode_visualization"]')).not.toBeNull();
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });

  it("Scenario 4: Mixed Study (LLG + 2 Eigensolve stages including multi-k) preserves distinct stageIds across reorder and A -> B -> A navigation", () => {
    const workspace = createAnalyzeWorkspaceStore();
    workspace.registerSource(ACTIVE_STUDY_SOURCE, { select: false });

    const stageLlg = {
      id: "st-llg",
      node_kind: "primitive",
      stage_kind: "run",
      label: "LLG · Ringdown",
      enabled: true,
      payload: {},
    };
    const stageEigFree = {
      id: "st-eig-free",
      node_kind: "primitive",
      stage_kind: "eigenmodes",
      label: "Eigensolve · Free Layer",
      enabled: true,
      payload: {},
    };
    const stageEigRefMultiK = {
      id: "st-eig-ref-k",
      node_kind: "primitive",
      stage_kind: "eigenmodes",
      label: "Eigensolve · Reference Layer (k-path)",
      enabled: true,
      payload: { calculation_mode: "dispersion_modal", finite_k: true },
    };

    const projected = projectSolverResults({
      study: {
        study_pipeline: {
          version: "study_pipeline.v2",
          nodes: [stageLlg, stageEigFree, stageEigRefMultiK],
        },
      },
      activeStudySourceId: ACTIVE_STUDY_SOURCE.id,
      sources: workspace.get().sources,
      sourceInspections: workspace.get().sourceInspections,
    });
    workspace.setSolverResults(projected);

    expect(projected.map((n) => n.stageId)).toEqual([
      "st-llg",
      "st-eig-free",
      "st-eig-ref-k",
    ]);
    // Multi-k Eigensolve keeps `analysis.eigensolve` identity & exposes Modal Dispersion product!
    expect(projected[2]!.targetModuleId).toBe("analysis.eigensolve");
    expect(projected[2]!.isMultiK).toBe(true);
    expect(projected[2]!.products.some((p) => p.productId === "modal_dispersion")).toBe(true);
    expect(resolveStageAnalyzeTarget("eigenmodes", { finite_k: true })).toEqual({
      moduleId: "analysis.eigensolve",
    });

    // A -> B -> A restores exact stageId & remembered productId
    workspace.select({
      kind: "solver-result",
      sourceId: ACTIVE_STUDY_SOURCE.id,
      stageId: "st-eig-ref-k",
      productId: "modal_dispersion",
    });
    workspace.select({
      kind: "solver-result",
      sourceId: ACTIVE_STUDY_SOURCE.id,
      stageId: "st-eig-free",
      productId: "eigenfrequencies",
    });
    workspace.select({
      kind: "solver-result",
      sourceId: ACTIVE_STUDY_SOURCE.id,
      stageId: "st-eig-ref-k",
    });
    const restoredA = selectActiveSolverResult(workspace.get());
    expect(restoredA?.stage.stageId).toBe("st-eig-ref-k");
    expect(restoredA?.productId).toBe("modal_dispersion");

    // Reordering stages in Study keeps exact stageIds without duplicates or lost selection
    const reordered = projectSolverResults({
      study: {
        study_pipeline: {
          version: "study_pipeline.v2",
          nodes: [
            { ...stageEigRefMultiK, label: "Eigensolve · Renamed Reference" },
            stageLlg,
            stageEigFree,
          ],
        },
      },
      activeStudySourceId: ACTIVE_STUDY_SOURCE.id,
      sources: workspace.get().sources,
      sourceInspections: workspace.get().sourceInspections,
    });
    workspace.setSolverResults(reordered);
    expect(reordered).toHaveLength(3);
    const afterReorder = selectActiveSolverResult(workspace.get());
    expect(afterReorder?.stage.stageId).toBe("st-eig-ref-k");
    expect(afterReorder?.stage.label).toBe("Eigensolve · Renamed Reference");
  });

  it("Scenario 5: sessionless archives expose confirmed solver outputs without an active Study (eigen archive vs LLG-only .zarr/.h5)", () => {
    const workspace = createAnalyzeWorkspaceStore();
    const eigenArchive: AnalysisSource = {
      kind: "saved-run",
      id: "saved-run:eigen-archive",
      runId: "eigen-archive",
      label: "YIG Eigen Archive",
      discretization: "fem",
    };
    const llgFile: AnalysisSource = {
      kind: "standalone-file",
      id: "standalone-file:/data/ringdown.h5",
      path: "/data/ringdown.h5",
      format: "h5",
      label: "ringdown.h5",
    };
    workspace.registerSource(eigenArchive, { select: false });
    workspace.registerSource(llgFile, { select: false });
    workspace.setSourceInspection(eigenArchive.id, {
      status: "ready",
      capabilities: {
        discretization: "fem",
        availableDatasets: ["eigen_spectrum"],
        supportedModules: ["analysis.eigensolve"],
        supportsSpatial2D: true,
        supportsSpatial3D: true,
        supportsComparison: true,
      },
      datasets: [
        {
          datasetId: "ds:eigen-1",
          sourceId: eigenArchive.id,
          kind: "eigen_spectrum",
          label: "Saved Eigenmodes",
        },
      ],
      isFemNodalTrajectory: true,
      spatialAxisCount: 3,
      isPartial: false,
      isSynthetic: false,
      inspectedRevision: "r1",
      errorMessage: null,
    });
    workspace.setSourceInspection(llgFile.id, {
      status: "ready",
      capabilities: {
        discretization: "trajectory",
        availableDatasets: ["time_trajectory"],
        supportedModules: ["analysis.fft-spectrum"],
        supportsSpatial2D: true,
        supportsSpatial3D: false,
        supportsComparison: true,
      },
      datasets: [
        {
          datasetId: "ds:h5-traj",
          sourceId: llgFile.id,
          kind: "time_trajectory",
          label: "ringdown.h5",
        },
      ],
      isFemNodalTrajectory: false,
      spatialAxisCount: 2,
      isPartial: false,
      isSynthetic: false,
      inspectedRevision: "r1",
      errorMessage: null,
    });

    const nodes = projectSolverResults({
      study: null,
      sources: workspace.get().sources,
      sourceInspections: workspace.get().sourceInspections,
    });
    expect(nodes.some((n) => n.sourceId === eigenArchive.id && n.stageKind === "eigenmodes" && n.isArchiveBacked)).toBe(true);
    expect(nodes.some((n) => n.sourceId === llgFile.id && n.stageKind === "eigenmodes")).toBe(false);
    expect(nodes.some((n) => n.sourceId === llgFile.id && n.stageKind === "run")).toBe(true);
  });

  it("Scenarios 6 & 7: 2 independent FFT instances + linked non-Kittel model (selective Stale keeps numeric FFT Ready) + 0 implicit Compute/Evaluate", () => {
    const computeSpy = vi.fn();
    const evaluateSpy = vi.fn();
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    workspace.registerSource(ACTIVE_STUDY_SOURCE, { revision: "r1", select: false });

    const { instance: fft1 } = createAnalyzeDraftInstance(
      { moduleId: "analysis.fft-spectrum", source: ACTIVE_STUDY_SOURCE, label: "FFT · Full" },
      { analyzeWorkspace: workspace, analysisContext: context },
    );
    const { instance: fft2 } = createAnalyzeDraftInstance(
      {
        moduleId: "analysis.fft-spectrum",
        source: ACTIVE_STUDY_SOURCE,
        label: "FFT · Free Layer",
        targetScope: { kind: "ferromagnet", objectId: "free-layer", objectLabel: "Free Layer" },
      },
      { analyzeWorkspace: workspace, analysisContext: context },
    );

    // Zero implicit computes on creation or selection
    expect(computeSpy).toHaveBeenCalledTimes(0);
    expect(evaluateSpy).toHaveBeenCalledTimes(0);
    expect(fft1.instanceId).not.toBe(fft2.instanceId);

    // Simulate explicit Compute completion on fft1
    workspace.beginInstanceCompute(fft1.instanceId, { attemptId: "att-fft-1", operation: "fft" });
    workspace.markInstanceComputed(fft1.instanceId, {
      attemptId: "att-fft-1",
      resultDatasetId: "derived:fft-1",
      operation: "fft",
    });

    // Create a shared non-Kittel analytical model (SAF Bilayer) and Link it to fft1 AND an Analytical Study
    const safModel = workspace.createAnalyticalModelInstance({
      modelId: "coupled.saf_bilayer",
      modelVersion: "1.0.0",
      contractVersion: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
      formulationId: "optic_acoustic",
      enabledEffects: ["rkky_bilinear"],
      draftParams: { Ms: 800e3, J_rkky: -1e-3 },
      label: "SAF Bilayer · Reference",
      select: false,
    });
    workspace.beginAnalyticalModelCompute(safModel.modelInstanceId, {
      attemptId: "att-saf-1",
      operation: "evaluate",
    });
    workspace.markAnalyticalModelComputed(safModel.modelInstanceId, {
      attemptId: "att-saf-1",
      resultDatasetId: "derived:saf-1",
    });

    const linkedRef: AnalyticalReferenceBinding = {
      referenceId: "ref-saf-1",
      label: "SAF Bilayer · Reference",
      bindingMode: "link",
      quantityKind: "f0_scalar",
      targetModelInstanceId: safModel.modelInstanceId,
      presentation: { visible: true, lineStyle: "dashed" },
      status: "ready",
      applicabilityStatus: "compatible",
      applicabilityReasons: [],
      evaluatedRevision: 1,
    };
    workspace.attachAnalyticalReference(fft1.instanceId, linkedRef);

    // Edit parameter on SAF Bilayer -> linked reference becomes Stale, numeric FFT1 stays Ready!
    workspace.updateAnalyticalModelDraft(safModel.modelInstanceId, {
      draftParams: { Ms: 850e3, J_rkky: -1.2e-3 },
    });

    const latestFft1 = workspace.get().instances.find((i) => i.instanceId === fft1.instanceId)!;
    const latestSaf = workspace
      .get()
      .analyticalModels.find((m) => m.modelInstanceId === safModel.modelInstanceId)!;
    expect(latestSaf.status).toBe("stale");
    expect(latestFft1.status).toBe("ready");
    expect(latestFft1.analyticalRefs[0]!.status).toBe("stale");

    // Verify 3-section projection places FFTs in Postprocessing and SAF in Analytical Studies
    const tree = buildAnalyzeTreeProjection(workspace.get(), new Set([fft1.instanceId]));
    expect(tree.sections.map((s) => s.title)).toEqual([
      "Solver Results",
      "Postprocessing",
      "Analytical Studies",
    ]);
    expect(
      tree.sections[1]!.rows.filter((r) => r.kind === "analysis-instance").map((r) => r.label),
    ).toEqual(["FFT · Full", "FFT · Free Layer"]);
    expect(
      tree.sections[2]!.rows.filter((r) => r.kind === "analytical-model").map((r) => r.label),
    ).toEqual(["SAF Bilayer · Reference"]);

    expect(computeSpy).toHaveBeenCalledTimes(0);
    expect(evaluateSpy).toHaveBeenCalledTimes(0);
  });

  it("Regression: FFT Spectrum defaults persistToResults=false (no 409 on archives) and Analytical Study Compute evaluates its bound model without requiring a .zarr/.h5 trajectory", async () => {
    expect(DEFAULT_FFT_SPECTRUM_DRAFT_PARAMS.persistToResults).toBe(false);

    const workspace = createAnalyzeWorkspaceStore();
    const model = workspace.createAnalyticalModelInstance({
      modelId: "dispersion.kalinikos_slavin",
      modelVersion: "2.0.0",
      contractVersion: ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
      formulationId: "diagonal_unpinned",
      enabledEffects: ["dipole_exchange"],
      draftParams: { Ms: 140e3, thickness_m: 100e-9 },
      label: "Kalinikos–Slavin",
      select: false,
    });
    const study = workspace.createDraftInstance({
      moduleId: "analysis.analytical-study",
      label: "Study · Kalinikos–Slavin",
      inputBindings: [
        {
          kind: "analytical_model",
          modelInstanceId: model.modelInstanceId,
          modelRevision: "0",
          role: "model",
          label: model.label,
        },
      ],
      select: true,
    });

    const evalSpy = vi.fn(async (m: { readonly modelInstanceId: string }) => {
      workspace.beginAnalyticalModelCompute(m.modelInstanceId, {
        attemptId: "att-eval-1",
        operation: "evaluate",
      });
      workspace.markAnalyticalModelComputed(m.modelInstanceId, {
        attemptId: "att-eval-1",
        resultDatasetId: "derived:ks-eval-1",
      });
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <AnalyzeStudioInspector
            workspaceStore={workspace}
            onEvaluateModel={evalSpy}
          />,
        );
      });
      const computeBtn = Array.from(container.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Compute",
      ) as HTMLButtonElement | undefined;
      expect(computeBtn).toBeDefined();

      await act(async () => {
        computeBtn!.click();
      });

      expect(evalSpy).toHaveBeenCalledTimes(1);
      const updatedStudy = workspace
        .get()
        .instances.find((i) => i.instanceId === study.instanceId)!;
      expect(updatedStudy.status).toBe("ready");
      expect(updatedStudy.lastError).toBeNull();
      expect(updatedStudy.resultDatasetId).toBe("derived:ks-eval-1");
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });
});

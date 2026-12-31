// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";

import {
  createAnalysisContextStore,
  createAnalyzeWorkspaceStore,
  projectSolverResults,
  type AnalysisSource,
} from "@/kernel/analysis";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";

import { AnalyzeCatalogPanel } from "./AnalyzeCatalogPanel";
import { AnalyzeCenterFallbackStage } from "./AnalyzeCenterFallbackStage";
import { resolveAnalyzeSource } from "./analyzeTreeModel";
import { AnalyzeTreePanel } from "./AnalyzeTreePanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("Analyze entry and catalog", () => {
  it("keeps all three sections when switching sources and only creates a draft on request", async () => {
    const study: AnalysisSource = {
      id: "active-study:run",
      kind: "active-study",
      status: "running",
      runId: "run",
      sessionId: "session",
      label: "Study",
      discretization: "fdm",
    };
    const archive: AnalysisSource = {
      id: "standalone-file:/ringdown.h5",
      kind: "standalone-file",
      path: "/ringdown.h5",
      format: "hdf5",
      label: "Ringdown",
    };
    const context = createAnalysisContextStore();
    const workspace = createAnalyzeWorkspaceStore();
    workspace.registerSource(study, { select: false });
    workspace.registerSource(archive, { select: false });
    workspace.setSourceInspection(archive.id, {
      status: "ready",
      capabilities: null,
      datasets: [
        {
          datasetId: "trajectory",
          revision: "r1",
          isDerived: false,
          kind: "time_trajectory",
          sourceId: archive.id,
          label: "Trajectory",
        },
      ],
      isFemNodalTrajectory: false,
      spatialAxisCount: 2,
      isPartial: false,
      isSynthetic: false,
      inspectedRevision: null,
      errorMessage: null,
    });
    workspace.setSolverResults(
      projectSolverResults({
        study: {
          study_pipeline: {
            version: "study_pipeline.v3",
            nodes: ["fmr_modal", "dispersion_modal"].map((mode) => ({
              id: mode,
              node_kind: "primitive",
              stage_kind: "eigenmodes",
              label: "Eigensolve",
              enabled: true,
              payload: { calculation_mode: mode, count: mode === "fmr_modal" ? 4 : 10 },
            })),
          },
        },
        activeStudySourceId: study.id,
        sources: workspace.get().sources,
        sourceInspections: workspace.get().sourceInspections,
      }),
    );

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const renderSource = async (source: AnalysisSource) => {
      await act(async () => {
        workspace.select({ kind: "source", sourceId: source.id });
        context.setActiveSource(source);
        root.render(
          <AnalyzeCenterFallbackStage
            contextStore={context}
            selectedSource={source}
            state={workspace.get()}
            workspace={workspace}
          />,
        );
      });
      expect(container.querySelectorAll("[data-analyze-entry-section]")).toHaveLength(3);
      expect(container.querySelector("[data-entry-browse-model-library]")).not.toBeNull();
      expect(container.querySelector("[data-entry-add-analytical-study]")).not.toBeNull();
      expect(workspace.get().instances).toHaveLength(0);
    };

    try {
      await renderSource(study);
      expect(container.querySelector('[data-entry-solver-stage="fmr_modal"]')?.textContent)
        .toContain("Eigensolve · FMR");
      expect(container.querySelector('[data-entry-solver-stage="dispersion_modal"]')?.textContent)
        .toContain("Eigensolve · Multi-k");
      expect(container.querySelector("[data-eigensolve-unavailable]")).toBeNull();

      expect(container.querySelector('[data-entry-solver-stage="fmr_modal"] button')?.ariaLabel)
        .toContain("Stage 1 · 4 modes");
      expect(container.querySelector('[data-entry-solver-stage="dispersion_modal"] button')?.ariaLabel)
        .toContain("Stage 2 · 10 modes");
      await act(async () => {
        root.render(<AnalyzeTreePanel contextStore={context} workspaceStore={workspace} />);
      });
      const stageDetails = container.querySelectorAll(".fm-analyze-tree__stage-detail");
      expect(Array.from(stageDetails, (node) => node.textContent))
        .toEqual(["Stage 1 · 4 modes", "Stage 2 · 10 modes"]);

      await renderSource(archive);
      expect(container.querySelector('[data-entry-solver-stage="fmr_modal"]')).toBeNull();
      expect(container.querySelector("[data-eigensolve-unavailable]")).not.toBeNull();
      const addFft = container.querySelector<HTMLButtonElement>(
        '[data-entry-postprocess-module="analysis.fft-spectrum"] button',
      );
      expect(addFft?.disabled).toBe(false);
      const dialog = () => document.querySelector<HTMLElement>('[data-signal-setup="analysis.fft-spectrum"]');
      const press = async (label: string) => {
        const button = Array.from(dialog()!.querySelectorAll("button")).find(el => el.textContent === label);
        expect(button).toBeDefined();
        await act(async () => button!.click());
      };
      await act(async () => addFft!.click());
      expect(dialog()?.textContent).toContain("Frequency filter");
      await press("mx");
      await press("Cancel");
      expect(workspace.get().instances).toHaveLength(0);
      expect(workspace.get().selection).toEqual({ kind: "source", sourceId: archive.id });

      await act(async () => addFft!.click());
      expect(dialog()?.querySelector('[data-value="mz"]')?.getAttribute("aria-checked")).toBe("true");
      await press("my");
      await press("Create analysis");
      expect(dialog()).toBeNull();
      expect(workspace.get().instances).toMatchObject([
        { moduleId: "analysis.fft-spectrum", sourceId: archive.id, status: "draft", draftParams: { component: "my" } },
      ]);
      expect(resolveAnalyzeSource(workspace.get(), context.get().activeSource?.id ?? null))
        .toEqual(archive);
      await act(async () => {
        root.render(<AnalyzeTreePanel contextStore={context} workspaceStore={workspace} />);
      });
      const treeStages = container.querySelectorAll('[data-analyze-tree-kind="solver-stage"]');
      expect(treeStages).toHaveLength(1);
      expect(treeStages[0]?.textContent).toContain("Ringdown");
      const home = container.querySelector<HTMLButtonElement>("[data-analyze-tree-home]");
      await act(async () => home!.click());
      expect(workspace.get().selection).toEqual({ kind: "source", sourceId: archive.id });
      expect(workspace.get().instances).toHaveLength(1);
    } finally {
      await act(async () => root.unmount());
      container.remove();
      analyzeShellState.resetForTests();
    }
  });

  it("blocks incomplete summaries and opens the exact saved model in the library", async () => {
    const workspace = createAnalyzeWorkspaceStore();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <AnalyzeCatalogPanel
            analyticalModelsCatalog={[
              {
                modelId: "kittel",
                modelVersion: "1",
                title: "Kittel",
                category: "fmr",
                outputQuantities: ["f0_scalar"],
                supportsEvaluate: true,
                supportsFit: true,
                supportsValidate: true,
                supportsParameterSweep: true,
              },
            ]}
            contextStore={createAnalysisContextStore()}
            initialTab="models"
            userAnalyticalModels={["film-a", "film-b"].map((id) => ({
              id,
              name: id,
              revision: 1,
              model_id: "kittel",
              model_version: "1",
              formulation_id: "film",
              enabled_effects: [],
              parameters_si: {},
              updated_at_ms: 0,
            }))}
            workspaceStore={workspace}
          />,
        );
      });
      const card = container.querySelector('[data-catalog-analytical-model-id="kittel"]');
      expect(card?.querySelector("button:disabled")).toBeTruthy();
      expect(card?.querySelector('[role="status"]')?.textContent).toContain("Open the library");
      const saved = container.querySelector<HTMLButtonElement>(
        '[data-catalog-user-model-id="film-b"] button',
      );
      await act(async () => saved!.click());
      expect(analyzeShellState.getSnapshot().analyticalLibraryDialog).toMatchObject({
        intent: "browse",
        initialSourceTab: "my-models",
        initialModelId: "film-b",
      });
      expect(workspace.get().analyticalModels).toHaveLength(0);
    } finally {
      await act(async () => root.unmount());
      container.remove();
      analyzeShellState.resetForTests();
    }
  });
});

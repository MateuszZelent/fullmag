/** @vitest-environment jsdom */
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createAnalysisContextStore,
  createAnalyzeWorkspaceStore,
  openAnalyzeResult,
  projectSolverResults,
  selectActiveSolverResult,
  type AnalysisSource,
} from "@/kernel/analysis";
import type { StudyStageResult } from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import type { KernelApi } from "@/kernel/types";

import { StudyResultHistory } from "./StudyResultHistory";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const results = vi.hoisted(() => vi.fn());
vi.mock("@/kernel/resources/studyStageResultsResource", () => ({ useStudyStageResultsResource: results }));
vi.mock("@/kernel/resources/useSessionStatus", () => ({ useSessionStatusSelector: () => 11 }));

const accepted: StudyStageResult = {
  project_id: "project-A",
  study_id: "study",
  authored_stage_id: "ringdown",
  source: {
    run_id: "run", task_id: "task", step_id: "step", attempt_id: "try", case_id: "case", ownership_epoch: 2,
  },
  artifact_id: "state",
  artifact_sha256: "a".repeat(64),
  codec_id: "state",
  codec_version: "v1",
  accepted_at: "2026-01-01T00:00:00Z",
  authored_relation: "matching_authored_input",
  supports_magnetization_input: true,
};

afterEach(() => analyzeShellState.resetForTests());

describe("Opening saved Study results from Explorer", () => {
  it("pins the selected attempt across a session switch and another project reusing its run and step IDs", async () => {
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    const onPreviewRun = vi.fn();
    const other = { ...accepted, project_id: "project-B", artifact_sha256: "b".repeat(64) };
    const catalog = {
      revision: "v1", project_id: "project-A", scene_revision: 11,
      authored_input_sha256: null, authored_stage_ids: ["ringdown"], results: [accepted], next_cursor: null,
    };
    results.mockReturnValue({ data: catalog, status: "ready" });
    const kernel = {
      analyzeWorkspace: workspace, analysisContext: context, api: {},
      layout: { setActiveViewportMainModule: vi.fn() },
    } as unknown as KernelApi;
    const container = document.createElement("div");
    const root = createRoot(container);
    const renderHistory = () => root.render(
      <KernelContext.Provider value={kernel}>
        <StudyResultHistory onPreviewRun={onPreviewRun} />
      </KernelContext.Provider>,
    );
    try {
      await act(async () => renderHistory());
      await act(async () => container.querySelector("li button")!.dispatchEvent(new MouseEvent("click", { bubbles: true })));
      expect(onPreviewRun).toHaveBeenCalledWith("run");
      expect(workspace.get().instances).toHaveLength(0);
      expect(workspace.get().selection).toMatchObject({
        kind: "solver-result", stageId: "ringdown", productId: "magnetization",
      });
      const originalSource = workspace.get().sources[0]!;
      expect(context.get().activeResultFieldRef?.sourceId).toBe(originalSource.id);
      expect(context.get().activeModuleId).toBe("analysis.time-traces");
      expect(context.get().viewSurface).toBe("charts");

      const current: AnalysisSource = {
        kind: "active-study", id: "session-B", sessionId: "B", runId: "run", label: "New Study", status: "completed",
      };
      workspace.registerSource(current, { select: false });
      const reproject = () => workspace.setSolverResults(projectSolverResults({
        study: { study_pipeline: { version: "study_pipeline.v2", nodes: [
          { id: "ringdown", node_kind: "primitive", stage_kind: "run", enabled: true, payload: {} },
        ] } },
        studyStageResults: { ...catalog, project_id: "project-B", results: [other] },
        activeStudySourceId: current.id,
        sources: workspace.get().sources,
        sourceInspections: {},
      }));
      reproject();
      const selected = selectActiveSolverResult(workspace.get());
      expect(selected?.productId).toBe("magnetization");
      expect(selected?.stage.studyStageResult).toEqual(accepted);
      expect(selected?.stage.isArchiveBacked).toBe(true);
      expect(workspace.get().solverResults.find((node) => !node.isArchiveBacked)?.studyStageResult).toEqual(other);

      results.mockReturnValue({ data: { ...catalog, project_id: "project-B", results: [other] }, status: "ready" });
      await act(async () => renderHistory());
      await act(async () => container.querySelector("li button")!.dispatchEvent(new MouseEvent("click", { bubbles: true })));
      reproject();
      expect(selectActiveSolverResult(workspace.get())?.stage.studyStageResult).toEqual(other);
      expect(workspace.get().sources.filter((item) => item.kind === "saved-run")).toHaveLength(2);
      expect(workspace.get().sources.find((item) => item.id === originalSource.id)).toEqual(originalSource);
      expect(workspace.get().instances).toHaveLength(0);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("refuses a different artifact or digest before binding the source", () => {
    const workspace = createAnalyzeWorkspaceStore();
    const analysisContext = createAnalysisContextStore();
    const source: AnalysisSource = {
      kind: "saved-run", id: "saved", runId: "run", projectId: "project-A",
      studyStageResult: accepted, label: "Ringdown",
    };
    const input = {
      source, resultId: accepted.artifact_id, datasetRevision: accepted.artifact_sha256,
      viewId: "magnetization",
    };
    const deps = { analyzeWorkspace: workspace, analysisContext };
    for (const mismatch of [{ datasetRevision: "b".repeat(64) }, { resultId: "another-state" }]) {
      const result = openAnalyzeResult({ ...input, ...mismatch }, deps);
      expect(result.missingArtifact).toBe(true);
      expect(workspace.get().openNotice?.code).toBe("missing_result_artifact");
      expect(workspace.get().sources).toHaveLength(0);
      expect(workspace.get().selection.kind).toBe("none");
    }
    openAnalyzeResult({ ...input, datasetRevision: `sha256:${accepted.artifact_sha256}` }, deps);
    expect(workspace.get().selection.kind).toBe("solver-result");
    expect(workspace.get().instances).toHaveLength(0);
    expect(workspace.get().openNotice).toBeNull();
  });
});

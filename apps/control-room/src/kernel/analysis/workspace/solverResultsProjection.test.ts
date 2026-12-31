import { describe, expect, it } from "vitest";

import type { StudyStageResult } from "@/kernel/api/apiTypes";

import { createAnalysisContextStore } from "../analysisContextStore";
import type { ActiveStudyAnalysisSource } from "../analysisContextTypes";
import { AnalysisSourceAdapterRegistry, createAnalysisSourceAdapterRegistry } from "../analysisSourceAdapters";
import { openAnalyzeSource } from "../openAnalyzeForSource";
import { createAnalyzeWorkspaceStore } from "./analyzeWorkspaceStore";
import { projectSolverResults } from "./solverResultsProjection";

const run: ActiveStudyAnalysisSource = {
  kind: "active-study", id: "study-1", runId: "run-1", sessionId: "session-1",
  status: "completed", label: "Study",
};
const result: StudyStageResult = {
  project_id: "project", study_id: "study", authored_stage_id: "time",
  source: { run_id: "run-1", task_id: "task", step_id: "time", case_id: "case",
    attempt_id: "attempt", ownership_epoch: 1 },
  artifact_id: "current", artifact_sha256: "digest", codec_id: "state", codec_version: "v1",
  accepted_at: "2026-12-30T12:00:00Z", authored_relation: "matching_authored_input",
  supports_magnetization_input: true,
};

describe("Study result identity", () => {
  it("does not offer an unreadable standalone file as a ready trajectory", async () => {
    const workspace = createAnalyzeWorkspaceStore();
    let reads = 0;
    const opened = await openAnalyzeSource({
      source: { kind: "standalone-file", id: "missing", path: "/missing.zarr", format: "zarr_v3", label: "missing" },
      inspectionOnly: true,
    }, {
      analyzeWorkspace: workspace,
      analysisContext: createAnalysisContextStore(),
      inspectTrajectory: async () => { reads++; throw new Error("Missing file"); },
    });
    expect(reads).toBe(1);
    expect(opened.inspection).toMatchObject({ status: "error", datasets: [], trajectoryPath: null });
    expect(projectSolverResults(workspace.get())).toEqual([]);
  });

  it("uses the artifact directory for project output and rejects other owners and sibling folders", async () => {
    const file = { format: "zarr_v3" as const, size_bytes: 20, name: "results.zarr", source: "project_output" };
    const catalog = createAnalysisSourceAdapterRegistry({
      fetchRunDatasets: async () => { throw new Error("No other published datasets"); },
      listSessionTrajectories: async () => ({ trajectories: [
        { ...file, path: "/p/other/run-1/results.zarr" },
        { ...file, path: "/p/demo2/results.zarr" },
        { ...file, path: "/p/demo/results.zarr" },
        { ...file, path: "/p/demo/other.zarr", run_id: "run-1", session_id: "other-session" },
      ] }),
    });
    for (const artifactDirectory of ["/p/demo/", "/p/demo/results.zarr/run-1/time-attempt-1"]) {
      const datasets = await catalog.listDatasets({ ...run, artifactDirectory });
      expect(datasets.map((dataset) => dataset.provenance?.path)).toEqual(["/p/demo/results.zarr"]);
    }
  });

  it("does not collapse sources that reuse run numbers across projects or session generations", () => {
    const workspace = createAnalyzeWorkspaceStore();
    workspace.registerSource({ ...run, id: "active-study:session-1:scope=old:run-1" });
    workspace.registerSource({ ...run, id: "active-study:session-1:scope=new:run-1" });
    for (const projectId of ["a", "b"]) {
      workspace.registerSource({ kind: "saved-run", label: projectId, runId: run.runId,
        id: "project-" + projectId, projectId });
    }
    expect(workspace.get().sources).toHaveLength(4);
  });

  it("picks the latest accepted result of the selected run regardless of catalog ordering", () => {
    const nodes = projectSolverResults({
      study: { study_pipeline: { version: "study_pipeline.v3", nodes: [
        { id: "time", node_kind: "primitive", stage_kind: "run", enabled: true, payload: {} },
      ] } },
      sources: [run], activeStudySourceId: run.id, sourceInspections: {},
      studyStageResults: {
        revision: "r", project_id: "project", scene_revision: 3, authored_input_sha256: "123",
        authored_stage_ids: ["time"], next_cursor: null, results: [
          result,
          { ...result, artifact_id: "old", accepted_at: "2026-12-30T11:00:00Z" },
          { ...result, artifact_id: "other", source: { ...result.source, run_id: "run-2" },
            accepted_at: "2026-12-31T12:00:00Z" },
          { ...result, artifact_id: "deleted", authored_relation: "stage_absent",
            accepted_at: "2026-12-31T13:00:00Z" },
        ],
      },
    });
    expect(nodes).toHaveLength(1);
    expect(nodes[0]).toMatchObject({ stageId: "time", runId: "run-1", studyStageResult: result });
  });

  it("restores only the matching live stage and product after switching sessions", () => {
    const workspace = createAnalyzeWorkspaceStore();
    const active = { ...run, id: "active-study:session-1:scope=epoch-A:run-1" };
    const project = (source: ActiveStudyAnalysisSource) => {
      workspace.registerSource(source);
      workspace.setSolverResults(projectSolverResults({
        study: { study_pipeline: { version: "study_pipeline.v3", nodes: [
          { id: "time", node_kind: "primitive", stage_kind: "run", enabled: true, payload: {} },
        ] } },
        sources: [source], sourceInspections: {},
      }));
    };
    workspace.switchDocumentOwner("A");
    project(active);
    workspace.select({ kind: "solver-result", sourceId: active.id, stageId: "time", productId: "saved_fields" });
    workspace.switchDocumentOwner("B");
    project({ ...active, id: "active-study:session-2:scope=epoch-B:run-1", sessionId: "session-2" });
    expect(workspace.get().selection.kind).toBe("none");
    workspace.switchDocumentOwner("A");
    expect(workspace.get().solverResults).toEqual([]);
    project(active);
    expect(workspace.get().selection).toMatchObject({ stageId: "time", productId: "saved_fields" });
    workspace.switchDocumentOwner("new-epoch");
    project({ ...active, id: "active-study:session-1:scope=epoch-C:run-1" });
    expect(workspace.get().selection.kind).toBe("none");
  });

  it("promotes a pending Study without losing the selected product or leaving two sources", () => {
    const workspace = createAnalyzeWorkspaceStore();
    workspace.registerSource({ ...run, id: "pending", runId: "pending-study" });
    workspace.select({ kind: "solver-result", sourceId: "pending", stageId: "time", productId: "time_traces" });
    workspace.registerSource(run, { replacePending: true });
    expect(workspace.get().sources).toEqual([run]);
    expect(workspace.get().selection).toMatchObject({ sourceId: run.id, stageId: "time", productId: "time_traces" });
    expect(workspace.get().lastProductBySolverStageKey).toEqual({ "study-1::time": "time_traces" });
  });

  it("inspects other sources concurrently without changing the open source, inspection or save location", async () => {
    const workspace = createAnalyzeWorkspaceStore();
    const context = createAnalysisContextStore();
    context.setActiveSource(run);
    workspace.registerSource(run, { select: true });
    const deps = { analyzeWorkspace: workspace, analysisContext: context, adapterRegistry: new AnalysisSourceAdapterRegistry() };
    const inspect = (id: string) => openAnalyzeSource({
      source: { id, kind: "saved-run", runId: id, label: id, folderPath: "/results/" + id },
      inspectionOnly: true,
    }, deps);
    // Missing adapters yield scoped inspection errors without activating a folder.
    await Promise.all([inspect("a"), inspect("b")]);
    expect(Object.keys(workspace.get().sourceInspections)).toEqual(["a", "b"]);
    expect(workspace.get().sourceInspections.a?.status).toBe("error");
    expect(workspace.get().sourceInspections.b?.status).toBe("error");
    expect(workspace.get().selection).toEqual({ kind: "source", sourceId: run.id });
    expect(context.get().activeSource).toEqual(run);
    expect(workspace.get().sidecarMeta.folderPath).toBeNull();
    const pending = inspect("late");
    workspace.reset("different-owner");
    expect((await pending).cancelled).toBe(true);
    expect(workspace.get().sourceInspections).toEqual({});
  });
});

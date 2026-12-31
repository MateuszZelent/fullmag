import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  ANALYZE_MODULE_REGISTRY, buildSavedStudyStageResultFieldRef,
  createAnalysisContextStore, createAnalyzeWorkspaceStore, projectSolverResults,
  type AnalysisSource, type SolverResultStageNode, type SourceInspectionRecord,
} from "@/kernel/analysis";
import type { StudyStageResult } from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import type { KernelApi } from "@/kernel/types";

import { resolveAnalyzeTopBarState } from "../analyzeTopBarModel";
import { navigateToStudyStage, SolverResultStageWorkspace } from "./SolverResultStageWorkspace";

const mocks = vi.hoisted(() => ({
  resource: vi.fn(),
  current: vi.fn(),
  frame: vi.fn(),
  chart: vi.fn((_props: unknown) => null),
}));
vi.mock("@/kernel/resources/useResource", () => ({ useResource: mocks.resource }));
vi.mock("@/kernel/resources/studyRuntimeResources", () => ({ useScalarWindowResource: mocks.current }));
vi.mock("@/shared/analysis-charts/InteractiveChartSurface", () => ({ InteractiveChartSurface: mocks.chart }));
vi.mock("@/shared/domain/analysis/trajectoryPostprocessingApi", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/shared/domain/analysis/trajectoryPostprocessingApi")>(),
  fetchTrajectoryFrame: mocks.frame,
}));

const source: AnalysisSource = {
  kind: "active-study", id: "active", sessionId: "study-1", runId: "run-1", status: "completed", label: "Active Study",
};
const saved: StudyStageResult = {
  project_id: "project", study_id: "study-1", authored_stage_id: "ringdown",
  source: { run_id: "run-1", task_id: "task", step_id: "runtime-step", attempt_id: "attempt", case_id: "case", ownership_epoch: 1 },
  artifact_id: "accepted", artifact_sha256: "digest", codec_id: "state", codec_version: "v1",
  accepted_at: "2026-01-01T00:00:00Z", authored_relation: "matching_authored_input", supports_magnetization_input: true,
};
const [live, , secondEigen] = projectSolverResults({
  sources: [source], sourceInspections: {}, activeStudySourceId: source.id,
  study: {
    study_pipeline: {
      version: "study_pipeline.v2",
      nodes: ["ringdown", "eig-1", "eig-2"].map((id, i) => ({
        id, node_kind: "primitive", stage_kind: i ? "eigenmodes" : "run", label: id, enabled: true, payload: {},
      })),
    },
  },
  studyStageResults: {
    revision: "r1", project_id: "project", scene_revision: 1, authored_input_sha256: null,
    authored_stage_ids: ["ringdown", "eig-1", "eig-2"], results: [saved], next_cursor: null,
  },
});

const file: AnalysisSource = {
  kind: "standalone-file", id: "file", label: "Archive", path: "run.zarr", format: "zarr_v3",
};
const inspection: SourceInspectionRecord = {
  status: "ready", isPartial: false, capabilities: null, isFemNodalTrajectory: false, spatialAxisCount: 2,
  isSynthetic: false, inspectedRevision: "r1", errorMessage: null, trajectoryPath: file.path,
  datasets: [{
    datasetId: "recording", kind: "time_trajectory", sourceId: file.id, label: "Trajectory",
    revision: "r1", isDerived: false, provenance: { path: file.path },
  }],
  trajectoryInspect: {
    format: "zarr_v3", path: file.path, selected_array: "fields/m", total_frames: 2,
    arrays: [{ name: "fields/m", shape: [2, 1, 1, 1, 3], chunks: [1, 1, 1, 1, 3], dtype: "f64", size_bytes: 48 }],
    dt_s: 1e-12, uniform_sampling: true, nyquist_hz: 5e11, k_max_rad_per_m: 1e8, cell_size_m: [1e-9, 1e-9, 1e-9],
    time_s_preview: [0, 1e-12], mean_m_preview: [[0.45, 0.6], [0.1, 0.3], [0.8, 0.7]],
  },
};
const [archive] = projectSolverResults({ sources: [file], sourceInspections: { [file.id]: inspection } });

function render(stage: SolverResultStageNode, product: string, record = inspection, savedSource?: AnalysisSource) {
  const workspace = createAnalyzeWorkspaceStore();
  const context = createAnalysisContextStore();
  const open = vi.spyOn(context, "applyOpenTarget");
  const owner = savedSource ?? (stage.isArchiveBacked ? file : source);
  workspace.registerSource(owner, { select: false });
  if (owner.kind === "standalone-file") workspace.setSourceInspection(owner.id, record);
  const api = {
    getActiveSessionId: () => savedSource ? "another-session" : "study-1",
    persistence: { projects: { studyResultScalars: vi.fn() } },
  };
  const markup = renderToStaticMarkup(
    <KernelContext.Provider value={{ api } as unknown as KernelApi}>
      <SolverResultStageWorkspace
        stage={stage} source={owner} workspace={workspace} contextStore={context} activeProductId={product}
      />
    </KernelContext.Provider>,
  );
  expect(markup).not.toContain("data-solver-open-viewer");
  expect(markup).not.toContain("data-solver-embedded-module");
  expect(workspace.get().instances).toHaveLength(0);
  expect(open).not.toHaveBeenCalled();
  return { markup, api };
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.resource.mockReturnValue({ data: null, status: "loading" });
});

describe("Solver Results navigation", () => {
  it("uses the Explorer identity and index of the selected second Eigensolve and ignores archives", () => {
    const set = vi.fn();
    const kernel = {
      selection: { set }, bus: { emit: vi.fn() },
      layout: { setActiveViewportMainModule: vi.fn(), setActiveTab: vi.fn(), setPanelVisible: vi.fn() },
    } as unknown as KernelApi;
    navigateToStudyStage(kernel, secondEigen!);
    navigateToStudyStage(kernel, archive!);
    expect(set).toHaveBeenCalledTimes(1);
    const nodeId = "model:study:stages:stage:eig-2";
    expect(set).toHaveBeenCalledWith(expect.objectContaining({
      kind: "study.stage.eigenmodes", nodeId,
      ref: { type: "study-stage", nodeId, kind: "study.stage.eigenmodes", stageId: "eig-2", stageIndex: 2 },
    }), "analysis-plots");
  });
});

describe("Read-only LLG products", () => {
  it("requests only the pinned scalar window and labels terminal-only coverage", async () => {
    mocks.resource.mockReturnValue({ data: {
      columns: ["time", "mx"], rows: [[1.38, 0.437]], total_rows: 1, coverage: "terminal_sample",
    } });
    const { markup, api } = render(live!, "time_traces");
    expect(markup).toContain("Only the terminal sample");
    expect(markup).toContain("0.437");
    expect(mocks.chart).not.toHaveBeenCalled();
    const signal = new AbortController().signal;
    await mocks.resource.mock.calls[0]![0].load({ signal });
    expect(api.persistence.projects.studyResultScalars).toHaveBeenCalledWith(saved, 0, { signal, limit: 512 });
    expect(mocks.current).not.toHaveBeenCalled();
  });

  it("shows a real accepted magnetization snapshot and only reads the descriptor for Saved Fields", () => {
    mocks.resource.mockImplementation(({ resourceKey }: { resourceKey: string }) => ({
      data: resourceKey.endsWith(":magnetization:display-v1")
        ? { samples: new Float64Array([0.248, 0, 0.85]) }
        : { geometry: { kind: "fdm", grid_cells: [1, 1, 1] }, time_s: 3, step: 7, sample_count: 1 },
    }));
    expect(render(live!, "magnetization").markup).toContain("0.248");
    mocks.resource.mockClear();
    expect(render(live!, "saved_fields").markup).toContain("Saved Study fields");
    expect(mocks.resource).toHaveBeenCalledTimes(1);
  });

  it("refuses a different accepted stage or another run's current scalar samples", () => {
    const wrong = { ...live!, studyStageResult: { ...saved, authored_stage_id: "unrelated" } };
    expect(render(wrong, "time_traces").markup).toContain('data-solver-product-blocked="time_traces"');
    expect(mocks.resource).not.toHaveBeenCalled();
    const current = { ...live!, artifactId: null, studyStageResult: null };
    mocks.current.mockReturnValue({
      data: { columns: ["time"], rows: [[42424]], series: { step_id: "ringdown", run_id: "run-2" } },
    });
    const { markup } = render(current, "time_traces");
    expect(markup).toContain("No scalar series is linked");
    expect(markup).not.toContain("42424");
    expect(render(current, "saved_fields").markup).toContain("No saved artifact");
  });

  it("reads a pinned history entry through the project API when a different session is active", async () => {
    const owner: AnalysisSource = {
      kind: "saved-run", id: "history", runId: "run-1", projectId: "project", label: "Saved",
      studyStageResult: saved,
    };
    const [stage] = projectSolverResults({ sources: [owner], sourceInspections: {} });
    const { api } = render(stage!, "time_traces", inspection, owner);
    const signal = new AbortController().signal;
    await mocks.resource.mock.calls[0]![0].load({ signal });
    expect(api.persistence.projects.studyResultScalars).toHaveBeenCalledWith(saved, 0, { signal, limit: 512 });
    expect(mocks.current).not.toHaveBeenCalled();
    const rebound = { ...owner, studyStageResult: { ...saved, artifact_sha256: "different" } };
    expect(render(stage!, "time_traces", inspection, rebound).markup).toContain('data-solver-product-blocked="time_traces"');
    expect(mocks.resource).toHaveBeenCalledTimes(1);
  });

  it("allows 2D and 3D only for the selected history field and matching revision", () => {
    const field = buildSavedStudyStageResultFieldRef(saved);
    const stage = { ...live!, isArchiveBacked: true, sourceId: field.sourceId };
    const state = { activeModuleId: "analysis.time-traces", splitMode: "solo", viewSurface: "charts" } as const;
    const manifest = ANALYZE_MODULE_REGISTRY.getManifest(state.activeModuleId);
    const buttons = (activeResultFieldRef = field) => resolveAnalyzeTopBarState(
      { ...state, activeResultFieldRef }, manifest, stage,
    ).surfaceButtons.map((button) => button.disabled);
    expect(buttons()).toEqual([false, false, false]);
    expect(buttons({ ...field, sourceId: "other" })).toEqual([false, true, true]);
    expect(buttons({ ...field, studyStageResult: { ...saved, artifact_sha256: "other" } })).toEqual([false, true, true]);
    expect(resolveAnalyzeTopBarState(state, manifest, stage).surfaceButtons[2]?.disabled).toBe(true);
  });

  it("draws the inspected time series and lists actual archive arrays without extra reads", () => {
    expect(render(archive!, "time_traces").markup).toContain("0.45");
    expect(mocks.chart.mock.calls[0]?.[0]).toEqual(expect.objectContaining({
      series: expect.arrayContaining([expect.objectContaining({
        id: "mx", points: [{ rowIndex: 0, x: 0, y: 0.45 }, { rowIndex: 1, x: 1e-12, y: 0.6 }],
      })]),
    }));
    const { markup } = render(archive!, "saved_fields");
    expect(markup).toContain("Stored arrays");
    expect(markup).toContain("2 × 1 × 1 × 1 × 3");
    expect(mocks.resource).not.toHaveBeenCalled();
  });

  it("reads just the selected archive frame and rejects a mismatched response", async () => {
    const frame = {
      path: file.path, selected_array: "fields/m", frame_index: 0, total_frames: 2, time_s: 0,
      grid_shape: [1, 1, 1], source_grid_shape: [1, 1, 1], vectors: [0.875, 0, 0],
    };
    mocks.resource.mockReturnValue({ data: frame });
    const { markup, api } = render(archive!, "magnetization");
    expect(markup).toContain("0.875");
    const signal = new AbortController().signal;
    await mocks.resource.mock.calls[0]![0].load({ signal });
    expect(mocks.frame).toHaveBeenCalledWith(
      { path: file.path, array_name: "fields/m", frame_index: 0, max_cells: 4096 },
      { api, sessionless: true, fallbackToLocal: false }, { signal },
    );
    mocks.resource.mockReturnValue({ data: { ...frame, frame_index: 1 } });
    expect(render(archive!, "magnetization").markup).toContain('data-solver-product-blocked="magnetization"');
  });

  it("does not present absent or synthetic previews as recorded data", () => {
    for (const record of [{ ...inspection, trajectoryInspect: null }, { ...inspection, isSynthetic: true }]) {
      const { markup } = render(archive!, "time_traces", record);
      expect(markup).toContain('data-solver-product-blocked="time_traces"');
      expect(markup).not.toContain("data-solver-product-ready");
    }
  });
});

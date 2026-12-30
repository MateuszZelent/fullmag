// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import {
  createAnalysisContextStore,
  createAnalyzeWorkspaceStore,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { AnalyzeStudioInspector } from "@/modules/inspector/inspectors/results/analyze-studio/AnalyzeStudioInspector";
import type { KernelApi } from "@/kernel/types";

import { AnalyzeSolverResultsSync } from "./useAnalyzeSolverResultsSync";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const resources = vi.hoisted(() => ({
  scene: vi.fn(),
  results: vi.fn(() => ({ data: null })),
  inspect: vi.fn().mockRejectedValue(new Error("Missing archive")),
}));
vi.mock("@/kernel/resources/geometryLifecycleResources", async (original) => ({
  ...await original<typeof import("@/kernel/resources/geometryLifecycleResources")>(),
  useSceneResource: resources.scene,
}));
vi.mock("@/kernel/resources/studyRuntimeResources", async (original) => ({
  ...await original<typeof import("@/kernel/resources/studyRuntimeResources")>(),
  useStageExecutionResource: () => ({ data: null }),
  useResultContextRunResource: () => ({ data: null }),
}));
vi.mock("@/kernel/resources/studyStageResultsResource", async (original) => ({
  ...await original<typeof import("@/kernel/resources/studyStageResultsResource")>(),
  useStudyStageResultsResource: resources.results,
}));
vi.mock("@/kernel/resources/useSessionStatus", async (original) => ({
  ...await original<typeof import("@/kernel/resources/useSessionStatus")>(),
  useSessionStatusSelector: (select: (status: unknown) => unknown) =>
    select({ data: { session: { session_id: "A" }, lifecycle: { solver: "idle" } } }),
}));
vi.mock("@/shared/domain/analysis/trajectoryPostprocessingApi", async (original) => ({
  ...await original<typeof import("@/shared/domain/analysis/trajectoryPostprocessingApi")>(),
  createTrajectoryPostprocessingClient: () => ({ inspectTrajectory: resources.inspect }),
}));

function setup() {
  const kernel = {
    analysisContext: createAnalysisContextStore(),
    api: {
      getActiveSessionId: () => "A",
      getSessionScopeKey: () => "scope-a",
      getBaseUrl: () => "http://localhost",
      model: { scene: vi.fn() },
      simulation: { stages: { execution: vi.fn(), results: vi.fn() } },
    },
    resources: {},
  } as unknown as KernelApi;
  const workspace = createAnalyzeWorkspaceStore();
  const root = createRoot(document.createElement("div"));
  return {
    workspace,
    render: (withInspector = false) => act(async () => {
      root.render(
        <StrictMode>
          <KernelContext.Provider value={kernel}>
            {withInspector && <AnalyzeStudioInspector catalogManifests={[]} workspaceStore={workspace} />}
            <AnalyzeSolverResultsSync workspace={workspace} kernel={kernel} />
          </KernelContext.Provider>
        </StrictMode>,
      );
    }),
    dispose: () => act(async () => root.unmount()),
  };
}

describe("Analyze solver results bridge", () => {
  it("uses the scene revision and follows edited stages without a run or an inspection", async () => {
    const { workspace, render, dispose } = setup();
    const scene = (stage: string) => ({
      data: {
        revision: 7,
        study: { study_pipeline: { version: "study_pipeline.v3", nodes: [{
          id: "stage", node_kind: "primitive", stage_kind: stage, enabled: true,
          payload: stage === "run" ? { duration_s: 2e-9 } : { field_retention: "spectrum_only" },
        }] } },
      },
    });
    try {
      resources.inspect.mockClear();
      resources.scene.mockReturnValue(scene("eigenmodes"));
      await render();
      expect(resources.results).toHaveBeenCalledWith({ limit: 100, sceneRevision: 7, enabled: true });
      expect(workspace.get().sources).toMatchObject([{ sessionId: "A", runId: "pending-study" }]);
      expect(workspace.get().solverResults).toMatchObject([{ stageKind: "eigenmodes", status: "pending" }]);
      resources.scene.mockReturnValue(scene("run"));
      await render();
      expect(workspace.get().solverResults).toMatchObject([{ stageKind: "run", status: "pending" }]);
      expect(workspace.get().selection.kind).toBe("none");
      expect(resources.inspect).not.toHaveBeenCalled();
      await act(async () => workspace.reset("analyze-tab:x"));
      expect(workspace.get().solverResults).toEqual([]);
      expect(workspace.get().sources).toEqual([]);
    } finally {
      await dispose();
    }
  });

  it("rebuilds the LLG tree when reloading a tab with an FFT inspector already open", async () => {
    const { workspace, render, dispose } = setup();
    workspace.reset("analyze-tab:x");
    workspace.registerSource({
      id: "data", kind: "standalone-file", label: "ringdown", path: "/test.zarr", format: "zarr_v2",
    }, { select: false });
    const instance = workspace.createDraftInstance({
      sourceId: "data", moduleId: "analysis.fft-spectrum", label: "FFT",
    });
    resources.inspect.mockClear().mockResolvedValueOnce({
      path: "/test.zarr", format: "zarr_v2", selected_array: "m_t", total_frames: 128,
      arrays: [{ name: "m_t", shape: [128, 1, 4, 8, 3], dtype: "<f8", size_bytes: 98304 }],
      dt_s: 2e-12, uniform_sampling: true, nyquist_hz: 250e9, k_max_rad_per_m: 1e9,
      cell_size_m: [2e-9, 2e-9, 1e-9], time_s_preview: [0], mean_m_preview: [[1], [0], [0.1]],
    });
    try {
      await render(true);
      expect(resources.inspect).toHaveBeenCalledTimes(1);
      expect(workspace.get().sourceInspections.data?.status).toBe("ready");
      expect(workspace.get().solverResults).toMatchObject([{ sourceId: "data", stageKind: "run" }]);
      expect(workspace.get().selection).toMatchObject({ instanceId: instance.instanceId });
    } finally {
      await dispose();
    }
  });

  it("rechecks a restored archive once without changing selection or reporting an unreadable file as ready", async () => {
    const { workspace, render, dispose } = setup();
    workspace.reset("analyze-tab:x");
    workspace.registerSource({
      id: "file", kind: "standalone-file", label: "missing", path: "/missing.zarr", format: "zarr_v2",
    }, { select: false });
    resources.inspect.mockClear();
    try {
      await render();
      expect(resources.inspect).toHaveBeenCalledTimes(1);
      expect(workspace.get().sourceInspections.file?.status).toBe("error");
      expect(workspace.get().solverResults).toEqual([]);
      expect(workspace.get().selection.kind).toBe("none");
    } finally {
      await dispose();
    }
  });
});

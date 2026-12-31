import { expect, it } from "vitest";

import { createAnalysisContextStore } from "./analysisContextStore";
import { openAnalyzeSource } from "./openAnalyzeForSource";
import { createAnalyzeWorkspaceStore } from "./workspace/analyzeWorkspaceStore";

it.each(["session", "api", "tab"] as const)("keeps a standalone read tied to its tab and API during a %s change", async (change) => {
  const analyzeWorkspace = createAnalyzeWorkspaceStore();
  analyzeWorkspace.reset("analyze-tab:1");
  const analysisContext = createAnalysisContextStore();
  const path = "/travel.zarr";
  let session: string | null = null;
  let instance = "one";
  const api = {
    getBaseUrl: () => "http://localhost",
    getExpectedApiInstance: () => instance,
    getActiveSessionId: () => session,
    getSessionScopeKey: () => session && "scope-1",
  };
  const pending = openAnalyzeSource({
    source: { kind: "standalone-file", id: path, label: path, format: "zarr_v2", path },
    inspectionOnly: true,
  }, {
    analyzeWorkspace, analysisContext, api,
    inspectTrajectory: async () => ({
      format: "zarr_v2", path, selected_array: "m_t",
      arrays: [{ name: "m_t", shape: [128, 1, 4, 8, 3], chunks: [128, 1, 4, 8, 3], dtype: "<f8", size_bytes: 98304 }],
      dt_s: 2e-12, uniform_sampling: true, nyquist_hz: 250e9, k_max_rad_per_m: 1e9,
      cell_size_m: [2e-9, 2e-9, 1e-9], time_s_preview: [0], mean_m_preview: [[1], [0], [0.1]],
    }),
  });
  if (change === "session") session = "background-simulation";
  if (change === "api") instance = "two";
  if (change === "tab") analyzeWorkspace.switchDocumentOwner("analyze-tab:2");
  const result = await pending;
  if (change === "session") {
    expect(result.inspection?.status).toBe("ready");
    expect(analyzeWorkspace.get().sourceInspections[path]?.status).toBe("ready");
  } else {
    expect(result.cancelled).toBe(true);
    expect(analyzeWorkspace.get().sourceInspections[path]?.status).not.toBe("ready");
  }
  expect(analysisContext.get().activeSource).toBeNull();
});

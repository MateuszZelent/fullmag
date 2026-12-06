import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { KernelContext } from "@/kernel/KernelContext";
import { createAnalysisContextStore } from "@/kernel/analysis";
import { API_INSTANCE_HEADER } from "@/kernel/api/apiInstancePin";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";

import runsAnalysisPlugin, {
  DirectoryBrowserDialog,
  RUNS_RIGHT_TOOL_PANELS,
  RunsCenterWorkspace,
} from "./public";

describe("analysis-runs plugin contract", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("exports default AnalyzeModulePlugin (id: analysis.runs) with 4 right tool panels and named DirectoryBrowserDialog", () => {
    expect(runsAnalysisPlugin.id).toBe("analysis.runs");
    expect(runsAnalysisPlugin.label).toBe("Runs & Sweeps");
    expect(runsAnalysisPlugin.supportsBatchFolder).toBe(true);
    expect(runsAnalysisPlugin.acceptsSources).toEqual([
      "active-study",
      "saved-run",
      "folder-batch",
      "standalone-file",
    ]);
    expect(typeof runsAnalysisPlugin.LeftPanel).toBe("function");
    expect(typeof runsAnalysisPlugin.CenterWorkspace).toBe("function");
    expect(typeof DirectoryBrowserDialog).toBe("function");

    expect(RUNS_RIGHT_TOOL_PANELS.map((panel) => panel.label)).toEqual([
      "Run Summary",
      "Compare & Refs",
      "Saved Recipes",
      "Export & Provenance",
    ]);
    expect(runsAnalysisPlugin.RightToolPanels.length).toBe(4);
  });

  it("routes active-study dataset discovery in RunsCenterWorkspace through workspace kernel.api session B and remote prefix, and keeps standalone-file routes sessionless", async () => {
    const dom = installSimulationPreparationTestDom();
    const globalFetchSpy = vi.fn(() => {
      throw new Error("Global default backend fetch must NOT be called when workspace kernel.api is bound");
    });
    vi.stubGlobal("fetch", globalFetchSpy);

    const remoteInstanceId = "33333333-3333-4333-8333-333333333333";
    const observedRequests: Array<{
      url: string;
      method: string;
      authorization: string | null;
      apiInstance: string | null;
    }> = [];

    const remoteFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url =
        typeof input === "string"
          ? input
          : input instanceof URL
            ? input.toString()
            : input.url;
      const headers = new Headers(
        init?.headers ?? (input instanceof Request ? input.headers : undefined),
      );
      const method = init?.method ?? (input instanceof Request ? input.method : "GET");
      observedRequests.push({
        url,
        method,
        authorization: headers.get("authorization"),
        apiInstance: headers.get(API_INSTANCE_HEADER),
      });

      if (url.endsWith("/v2/sessions/B/analysis/postprocessing/trajectories/list")) {
        return new Response(
          JSON.stringify({
            trajectories: [
              {
                path: "/remote/project/run-b/session_b_ringdown.zarr",
                name: "session_b_ringdown.zarr",
                format: "zarr_v3",
                size_bytes: 8192,
                source: "session",
                run_id: "run-b",
                session_id: "B",
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v2/sessions/current/analysis/postprocessing/trajectories/list")) {
        // Server's default "current" session is A, NOT B!
        return new Response(
          JSON.stringify({
            trajectories: [
              {
                path: "/remote/project/run-a/wrong_session_a.zarr",
                name: "wrong_session_a.zarr",
                format: "zarr_v3",
                size_bytes: 4096,
                source: "session",
                run_id: "run-a",
                session_id: "A",
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v2/analysis/runs/run-b/datasets")) {
        return new Response(
          JSON.stringify({
            items: [],
            revision: "1",
            run_id: "run-b",
            schema_version: "1",
            status: "ready",
            total_count: 0,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v2/analysis/postprocessing/trajectories/inspect")) {
        return new Response(
          JSON.stringify({
            format: "zarr_v3",
            path: "/remote/standalone/free_traj.zarr",
            selected_array: "m_t",
            arrays: [
              {
                name: "m_t",
                shape: [64, 16, 16, 1, 3],
                chunks: [32, 16, 16, 1, 3],
                dtype: "float32",
                size_bytes: 2048,
              },
            ],
            dt_s: 2e-12,
            uniform_sampling: true,
            nyquist_hz: 250e9,
            k_max_rad_per_m: 1e8,
            cell_size_m: [4e-9, 4e-9, 5e-9],
            time_s_preview: [0, 2e-12],
            mean_m_preview: [[1, 1], [0, 0], [0, 0]],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(JSON.stringify({ error: "not found" }), { status: 404 });
    }) as unknown as typeof fetch;

    const remoteApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      authToken: "remote-bearer-b",
      baseUrl: "https://proxy.example/team/backend",
      expectedApiInstance: remoteInstanceId,
      fetchImpl: remoteFetch,
      sessionId: "B",
    });

    const store = createAnalysisContextStore({
      activeSource: {
        kind: "active-study",
        id: "active-study:B:run-b",
        sessionId: "B",
        runId: "run-b",
        status: "ready",
        label: "Session B Study",
        discretization: "fdm",
      },
    });
    const fakeKernel = { api: remoteApi } as unknown as KernelApi;

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={fakeKernel}>
            <RunsCenterWorkspace store={store} />
          </KernelContext.Provider>,
        );
      });
      // Wait for async dataset inspection to resolve and render.
      for (let i = 0; i < 15; i++) {
        if ((container.textContent ?? "").includes("session_b_ringdown.zarr")) {
          break;
        }
        await act(async () => {
          await new Promise((resolve) => setTimeout(resolve, 10));
        });
      }

      expect(globalFetchSpy).not.toHaveBeenCalled();
      expect(container.textContent).toContain("session_b_ringdown.zarr");
      expect(container.textContent).not.toContain("wrong_session_a.zarr");

      const activeUrls = observedRequests.map((r) => `${r.method} ${r.url}`);
      expect(activeUrls).toContain(
        "GET https://proxy.example/team/backend/v2/sessions/B/analysis/postprocessing/trajectories/list",
      );
      expect(activeUrls).toContain(
        "GET https://proxy.example/team/backend/v2/analysis/runs/run-b/datasets",
      );
      expect(activeUrls.some((u) => u.includes("/sessions/current/"))).toBe(false);
      for (const req of observedRequests) {
        expect(req.authorization).toBe("Bearer remote-bearer-b");
        expect(req.apiInstance).toBe(remoteInstanceId);
      }

      // Switching to a standalone file uses the separate sessionless /v2/analysis/... route.
      const beforeStandalone = observedRequests.length;
      await act(async () => {
        store.setActiveSource({
          kind: "standalone-file",
          id: "standalone-file:/remote/standalone/free_traj.zarr",
          path: "/remote/standalone/free_traj.zarr",
          format: "zarr_v3",
          label: "free_traj.zarr",
        });
      });
      for (let i = 0; i < 15; i++) {
        if (observedRequests.length > beforeStandalone) {
          break;
        }
        await act(async () => {
          await new Promise((resolve) => setTimeout(resolve, 10));
        });
      }
      expect(observedRequests.slice(beforeStandalone).map((r) => `${r.method} ${r.url}`)).toEqual([
        "POST https://proxy.example/team/backend/v2/analysis/postprocessing/trajectories/inspect",
      ]);
      expect(globalFetchSpy).not.toHaveBeenCalled();
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });
});

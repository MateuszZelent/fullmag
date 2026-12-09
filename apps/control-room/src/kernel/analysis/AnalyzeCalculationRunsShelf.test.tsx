// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import {
  AnalysisContextStore,
  AnalysisRunCatalogStore,
  AnalyzeCalculationRunsShelf,
  buildModuleRunDisplayLabels,
  catalogItemToAnalysisSource,
  findDefaultRunForModule,
  isRunResultsAvailable,
  useAnalysisRunCatalogSync,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import type { AnalysisRunCatalogItem } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const MOCK_RUNS: readonly AnalysisRunCatalogItem[] = [
  {
    run_id: "run-live-newer",
    project_id: "proj-1",
    session_id: "sess-1",
    label: "CoFeB 4.8um",
    accepted_at: "2026-12-07T11:05:00Z",
    lifecycle: "succeeded",
    backend: "fem",
    device: "gpu",
    precision: "double",
    is_active_session_run: true,
    can_delete: true,
    capabilities: {
      has_fourier_spectrum: true,
      has_eigenmodes: true,
      has_response: false,
      has_hysteresis: false,
      has_tables: true,
    },
    mode_count: 180,
    saved_mode_count: 6,
    k_point_count: 481,
    parameter_summary: "FEM GPU · 180 modes · 481 k-pts · 6 3D",
    tasks: [{ task_id: "t2", lifecycle: "succeeded", artifact_count: 4 }],
  },
  {
    run_id: "run-live-older",
    project_id: "proj-1",
    session_id: "sess-0",
    label: "CoFeB 1.6um",
    accepted_at: "2026-12-07T08:00:00Z",
    lifecycle: "succeeded",
    backend: "fem",
    device: "gpu",
    precision: "double",
    is_active_session_run: false,
    can_delete: true,
    capabilities: {
      has_fourier_spectrum: true,
      has_eigenmodes: true,
      has_response: false,
      has_hysteresis: false,
      has_tables: true,
    },
    mode_count: 64,
    saved_mode_count: 4,
    k_point_count: 161,
    parameter_summary: "FEM GPU · 64 modes · 161 k-pts · 4 3D",
    tasks: [{ task_id: "t1", lifecycle: "succeeded", artifact_count: 4 }],
  },
  {
    run_id: "run-live-running",
    project_id: "proj-1",
    session_id: "sess-2",
    label: "Running",
    accepted_at: "2026-12-07T11:10:00Z",
    lifecycle: "running",
    backend: "fem",
    device: "gpu",
    precision: "double",
    is_active_session_run: false,
    can_delete: false,
    delete_blocked_reason: "Run is currently running; stop or wait before deleting.",
    capabilities: {
      has_fourier_spectrum: false,
      has_eigenmodes: false,
      has_response: false,
      has_hysteresis: false,
      has_tables: false,
    },
    tasks: [{ task_id: "t3", lifecycle: "running", artifact_count: 0 }],
  },
];

let container: HTMLDivElement | null = null;
let root: Root | null = null;

function mount(element: React.ReactNode): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(element);
  });
  return container;
}

afterEach(() => {
  if (root) {
    act(() => {
      root!.unmount();
    });
    root = null;
  }
  if (container) {
    container.remove();
    container = null;
  }
});

describe("AnalyzeCalculationRunsShelf", () => {
  it("refreshes the catalog on result invalidation with the shelf unmounted", async () => {
    const catalogStore = new AnalysisRunCatalogStore();
    catalogStore.setRunsForTesting(MOCK_RUNS, "run-live-newer");
    const refresh = vi.spyOn(catalogStore, "refresh").mockResolvedValue(MOCK_RUNS);
    const listeners = new Set<() => void>();
    const resources = {
      subscribe: (_key: string, callback: () => void) => {
        listeners.add(callback);
        return () => listeners.delete(callback);
      },
    };
    function Controller() {
      useAnalysisRunCatalogSync("analysis.eigensolve", catalogStore);
      return null;
    }
    const api = { getBaseUrl: () => "https://catalog.example" };
    mount(
      <KernelContext.Provider value={{ api, resources, analysisContext: new AnalysisContextStore() } as never}>
        <Controller />
      </KernelContext.Provider>,
    );

    const invalidate = listeners.values().next().value;
    expect(invalidate).toBeTypeOf("function");
    await act(async () => invalidate!());
    expect(refresh).toHaveBeenCalledWith(
      api, expect.objectContaining({ moduleId: "analysis.eigensolve" }),
    );
  });

  it("discards a late catalog response from a previous scope on the same backend", async () => {
    const catalogStore = new AnalysisRunCatalogStore();
    let scope = "A";
    const pending = new Map<string, (response: Response) => void>();
    const fetchImpl = vi.fn(async () => {
      const currentScope = scope;
      return new Promise<Response>((resolve) => pending.set(currentScope, resolve));
    });
    const api = {
      getBaseUrl: () => "https://catalog.example",
      getExpectedApiInstance: () => null,
      getSessionScopeKey: () => scope,
      getFetchImpl: () => fetchImpl,
    };
    const first = catalogStore.refresh(api);
    await vi.waitFor(() => expect(pending.has("A")).toBe(true));
    scope = "B";
    const second = catalogStore.refresh(api);
    await vi.waitFor(() => expect(pending.has("B")).toBe(true));
    const reply = (runId: string) => new Response(JSON.stringify({
      runs: [{ ...MOCK_RUNS[0], run_id: runId }], active_session_run_id: runId,
    }));
    pending.get("B")!(reply("run-B"));
    await second;
    pending.get("A")!(reply("run-A"));
    await first;

    expect(catalogStore.get().activeSessionRunId).toBe("run-B");
    expect(catalogStore.get().runs[0]?.run_id).toBe("run-B");
  });

  it("numbers compatible runs chronologically (#1 oldest, #2 newer) and switches active source on click", () => {
    const labels = buildModuleRunDisplayLabels(MOCK_RUNS, "analysis.dispersion");
    expect(labels.get("run-live-older")).toBe("Dispersion #1");
    expect(labels.get("run-live-newer")).toBe("Dispersion #2");

    const contextStore = new AnalysisContextStore();
    const catalogStore = new AnalysisRunCatalogStore();
    catalogStore.setRunsForTesting(MOCK_RUNS, "run-live-newer");

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <AnalyzeCalculationRunsShelf
          catalogStore={catalogStore}
          moduleId="analysis.dispersion"
          title="Dispersion Runs"
        />
      </KernelContext.Provider>,
    );

    expect(host.textContent).toContain("Dispersion #2");
    expect(host.textContent).toContain("Dispersion #1");

    const buttons = Array.from(host.querySelectorAll("button"));
    const disp1Btn = buttons.find((b) => b.textContent?.includes("Dispersion #1"));
    expect(disp1Btn).toBeTruthy();

    act(() => {
      disp1Btn!.click();
    });

    const active = contextStore.get().activeSource;
    expect(active?.kind).toBe("saved-run");
    if (active?.kind === "saved-run") {
      expect(active.runId).toBe("run-live-older");
      expect(active.label).toBe("Dispersion #1");
    }

    const pinBtn = host.querySelector<HTMLButtonElement>(
      'button[aria-label="Pin Dispersion #1 for comparison"]',
    );
    expect(pinBtn).toBeTruthy();
    act(() => {
      pinBtn!.click();
    });
    expect(contextStore.get().pinnedCompareSources).toHaveLength(1);
  });

  it("opens native <dialog> confirmation and deletes a terminal run via DELETE API", async () => {
    const contextStore = new AnalysisContextStore();
    const catalogStore = new AnalysisRunCatalogStore();
    catalogStore.setRunsForTesting(MOCK_RUNS, "run-live-newer");

    const deleteSpy = vi
      .spyOn(catalogStore, "deleteRun")
      .mockImplementation(async (_api, runId) => {
        catalogStore.setRunsForTesting(
          MOCK_RUNS.filter((r) => r.run_id !== runId),
          "run-live-newer",
        );
        return {
          schema_version: "deleted_analysis_run.v1",
          run_id: runId,
          deleted: true,
          deleted_solution_sets: 1,
          removed_bytes_estimate: 4096,
          cleared_active_session: false,
        };
      });

    const mockKernel = {
      analysisContext: contextStore,
      api: {
        getBaseUrl: () => "http://127.0.0.1:13005",
        getExpectedApiInstance: () => null,
      },
    } as never;

    const host = mount(
      <KernelContext.Provider value={mockKernel}>
        <AnalyzeCalculationRunsShelf
          catalogStore={catalogStore}
          moduleId="analysis.dispersion"
          title="Dispersion Runs"
        />
      </KernelContext.Provider>,
    );

    const deleteBtn = host.querySelector<HTMLButtonElement>(
      'button[aria-label="Delete Dispersion #1"]',
    );
    expect(deleteBtn).toBeTruthy();
    act(() => {
      deleteBtn!.click();
    });

    const dialog = host.querySelector("dialog");
    expect(dialog).toBeTruthy();
    expect(dialog?.textContent).toContain("Delete Dispersion #1?");

    const confirmBtn = Array.from(dialog!.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Delete run & modes"),
    );
    expect(confirmBtn).toBeTruthy();

    await act(async () => {
      confirmBtn!.click();
      await Promise.resolve();
    });

    expect(deleteSpy).toHaveBeenCalledWith(
      mockKernel.api,
      "run-live-older",
      contextStore,
      "analysis.dispersion",
    );
    expect(host.querySelector('[data-run-id="run-live-older"]')).toBeNull();
    expect(host.querySelector('[data-run-id="run-live-newer"]')).toBeTruthy();
  });

  it("renders distinct Recovered badge with tooltip, selects recovered runs as completed, and selects failed unrecovered runs with failure reason", async () => {
    const recoveredRun: AnalysisRunCatalogItem = {
      run_id: "run-cofeb-recovered",
      project_id: "proj-1",
      session_id: "sess-1",
      label: "CoFeB Open Airbox 160",
      accepted_at: "2026-12-08T01:00:00Z",
      lifecycle: "failed",
      recovery_status: "recovered",
      recovered_generation_id: "gen-cofeb-rec-160",
      failure_reason: "Post-solve timeout before UI manifest flush",
      backend: "fem",
      device: "gpu",
      precision: "double",
      is_active_session_run: true,
      can_delete: false,
      capabilities: {
        has_fourier_spectrum: true,
        has_eigenmodes: true,
        has_response: false,
        has_hysteresis: false,
        has_tables: false,
      },
      mode_count: 160,
      saved_mode_count: 160,
      k_point_count: 1,
      tasks: [],
    };
    const failedRun: AnalysisRunCatalogItem = {
      run_id: "run-failed-unrecovered",
      project_id: "proj-1",
      session_id: "sess-2",
      label: "Broken Eigen Solve",
      accepted_at: "2026-12-08T00:30:00Z",
      lifecycle: "failed",
      recovery_status: null,
      failure_reason: "Eigenvalue shift-invert factorization failed on singular block",
      backend: "fem",
      device: "gpu",
      precision: "double",
      is_active_session_run: false,
      can_delete: true,
      capabilities: {
        has_fourier_spectrum: false,
        has_eigenmodes: false,
        has_response: false,
        has_hysteresis: false,
        has_tables: false,
      },
      mode_count: 0,
      tasks: [],
    };

    expect(isRunResultsAvailable(recoveredRun)).toBe(true);
    expect(isRunResultsAvailable(failedRun)).toBe(false);
    expect(
      catalogItemToAnalysisSource(recoveredRun, "Eigensolve #1", "http://127.0.0.1:8765").status,
    ).toBe("completed");
    expect(
      findDefaultRunForModule([failedRun, recoveredRun], "analysis.eigensolve")?.run_id,
    ).toBe("run-cofeb-recovered");
    expect(
      findDefaultRunForModule([failedRun], "analysis.eigensolve")?.run_id,
    ).toBe("run-failed-unrecovered");

    const contextStore = new AnalysisContextStore();
    const catalogStore = new AnalysisRunCatalogStore();
    catalogStore.setRunsForTesting([recoveredRun, failedRun], "run-cofeb-recovered");

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore } as never}>
        <AnalyzeCalculationRunsShelf
          moduleId="analysis.eigensolve"
          catalogStore={catalogStore}
        />
      </KernelContext.Provider>,
    );

    const recoveredRow = host.querySelector('[data-run-id="run-cofeb-recovered"]');
    expect(recoveredRow).toBeTruthy();
    const badge = Array.from(recoveredRow!.querySelectorAll(".fm-badge")).find((el) =>
      el.textContent?.includes("Recovered"),
    );
    expect(badge).toBeTruthy();
    const tooltip = badge?.getAttribute("title") ?? badge?.getAttribute("aria-label") ?? "";
    expect(tooltip.toLowerCase()).toContain("failed");
    expect(tooltip).toContain("gen-cofeb-rec-160");

    // Clicking recovered run activates it with completed status so results load.
    const recoveredSelectBtn = recoveredRow!.querySelector<HTMLButtonElement>(".fm-runs-shelf__select-btn");
    await act(async () => {
      recoveredSelectBtn!.click();
    });
    const recoveredSource = contextStore.get().activeSource;
    expect(recoveredSource?.kind).toBe("active-study");
    if (recoveredSource?.kind === "active-study") {
      expect(recoveredSource.runId).toBe("run-cofeb-recovered");
      expect(recoveredSource.status).toBe("completed");
    }

    // Switching to All runs makes failed unrecovered runs visible & selectable cleanly.
    const toggleBtn = Array.from(host.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("All ("),
    );
    expect(toggleBtn).toBeTruthy();
    await act(async () => {
      toggleBtn!.click();
    });
    const failedRow = host.querySelector('[data-run-id="run-failed-unrecovered"]');
    expect(failedRow).toBeTruthy();
    expect(failedRow?.textContent).toContain("Eigenvalue shift-invert factorization failed");

    const failedSelectBtn = failedRow!.querySelector<HTMLButtonElement>(".fm-runs-shelf__select-btn");
    expect(failedSelectBtn).toBeTruthy();
    await act(async () => {
      failedSelectBtn!.click();
    });
    const failedSource = contextStore.get().activeSource;
    expect(failedSource?.kind).toBe("saved-run");
    if (failedSource?.kind === "saved-run") {
      expect(failedSource.runId).toBe("run-failed-unrecovered");
    }
    expect(
      catalogItemToAnalysisSource({ ...failedRun, is_active_session_run: true }, "Run #1"),
    ).toMatchObject({ kind: "active-study", status: "failed" });
  });

  it("forwards contextStore and moduleId when clicking the Refresh button", async () => {
    const contextStore = new AnalysisContextStore();
    const catalogStore = new AnalysisRunCatalogStore();
    catalogStore.setRunsForTesting(MOCK_RUNS, "run-live-newer");
    const refreshSpy = vi
      .spyOn(catalogStore, "refresh")
      .mockResolvedValue(MOCK_RUNS);

    const mockApi = {
      getBaseUrl: () => "http://127.0.0.1:8765",
    };

    const host = mount(
      <KernelContext.Provider
        value={{ analysisContext: contextStore, api: mockApi } as never}
      >
        <AnalyzeCalculationRunsShelf
          catalogStore={catalogStore}
          moduleId="analysis.eigensolve"
          title="Eigensolve Runs"
        />
      </KernelContext.Provider>,
    );

    const refreshBtn = host.querySelector<HTMLButtonElement>(
      'button[aria-label="Refresh calculation runs"]',
    );
    expect(refreshBtn).toBeTruthy();

    await act(async () => {
      refreshBtn!.click();
      await Promise.resolve();
    });

    expect(refreshSpy).toHaveBeenCalledWith(mockApi, {
      force: true,
      contextStore,
      moduleId: "analysis.eigensolve",
    });
  });

  it("automatically refreshes an already-loaded catalog when session status or run catalog resources are invalidated", async () => {
    const contextStore = new AnalysisContextStore();
    const catalogStore = new AnalysisRunCatalogStore();
    catalogStore.setRunsForTesting(MOCK_RUNS, "run-live-newer");
    const refreshSpy = vi
      .spyOn(catalogStore, "refresh")
      .mockResolvedValue(MOCK_RUNS);

    const listeners = new Map<string, Set<(rev: unknown) => void>>();
    const mockResources = {
      subscribe: (key: string, fn: (rev: unknown) => void) => {
        const set = listeners.get(key) ?? new Set();
        set.add(fn);
        listeners.set(key, set);
        return () => {
          set.delete(fn);
        };
      },
    };
    const mockApi = {
      getBaseUrl: () => "http://127.0.0.1:8765",
    };

    mount(
      <KernelContext.Provider
        value={{ analysisContext: contextStore, api: mockApi, resources: mockResources } as never}
      >
        <AnalyzeCalculationRunsShelf
          catalogStore={catalogStore}
          moduleId="analysis.eigensolve"
          title="Eigensolve Runs"
        />
      </KernelContext.Provider>,
    );

    expect(refreshSpy).not.toHaveBeenCalled();

    // Simulate a lifecycle / recovery invalidation on session:status while the shelf stays open.
    await act(async () => {
      for (const fn of listeners.get("session:status") ?? []) {
        fn("status:recovered:1");
      }
      await Promise.resolve();
    });

    expect(refreshSpy).toHaveBeenCalledTimes(1);
    expect(refreshSpy).toHaveBeenCalledWith(
      mockApi,
      expect.objectContaining({
        contextStore,
        moduleId: "analysis.eigensolve",
      }),
    );

    // Simulate a direct /v2/analysis/runs artifact invalidation.
    await act(async () => {
      for (const fn of listeners.get("/v2/analysis/runs") ?? []) {
        fn("artifacts:2");
      }
      await Promise.resolve();
    });

    expect(refreshSpy).toHaveBeenCalledTimes(2);
  });
});

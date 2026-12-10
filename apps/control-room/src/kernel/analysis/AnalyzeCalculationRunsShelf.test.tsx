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
  findCatalogRunForSource,
  findDefaultRunForModule,
  isExplicitNonLiveSourceForBackend,
  isRunResultsAvailable,
  isStaleSessionBoundSavedRunSource,
  useAnalysisRunCatalogSync,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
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
  it("binds catalog evidence and pins to the source with the same project and session", () => {
    const a = { ...MOCK_RUNS[0]!, is_active_session_run: false };
    const b = { ...a, project_id: "proj-2", session_id: "sess-2" };
    const sourceA = catalogItemToAnalysisSource(a, "A");
    const sourceB = catalogItemToAnalysisSource(b, "B");
    if (sourceB.kind !== "saved-run") throw new Error("expected saved catalog source");
    expect(sourceA.id).not.toBe(sourceB.id);
    expect(findCatalogRunForSource([a, b], sourceB)).toBe(b);
    expect(findCatalogRunForSource([a], sourceB)).toBeNull();
    expect(findCatalogRunForSource([a, b], { ...sourceB, projectId: undefined })).toBe(b);
    expect(findCatalogRunForSource([a, b], { ...sourceB, projectId: undefined, sessionId: undefined })).toBeNull();
    expect(findCatalogRunForSource([a, b], { ...sourceB, folderPath: "/external/run" })).toBeNull();

    const liveB = { ...b, is_active_session_run: true };
    const active = catalogItemToAnalysisSource(liveB, "Live B");
    if (active.kind !== "active-study") throw new Error("expected active catalog source");
    const alias = { ...active, runId: "current" };
    expect(findCatalogRunForSource([{ ...a, is_active_session_run: true }, liveB], alias)).toBe(liveB);
    expect(findCatalogRunForSource([liveB], alias, { activeSessionId: "other", activeSessionRunId: b.run_id })).toBeNull();
    expect(findCatalogRunForSource([liveB], { ...active, runId: "missing" })).toBeNull();
  });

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

  it("scopes runs to the active session by default, labels cross-session runs when All sessions is toggled, and isolates session-bound saved runs on tab switch", () => {
    const multiSessionRuns: readonly AnalysisRunCatalogItem[] = [
      {
        ...MOCK_RUNS[0]!,
        run_id: "run-live-9efb2bf3",
        session_id: "session-2holes",
        session_name: "cofeb_2300x700_2holes_h16",
        is_active_session_run: true,
      },
      {
        ...MOCK_RUNS[1]!,
        run_id: "run-live-10198a04",
        session_id: "session-1hole",
        session_name: "cofeb_2300x700_1hole_h16",
        is_active_session_run: false,
      },
    ];

    expect(
      findDefaultRunForModule(multiSessionRuns, "analysis.dispersion", "session-2holes")?.run_id,
    ).toBe("run-live-9efb2bf3");
    expect(
      findDefaultRunForModule(multiSessionRuns, "analysis.dispersion", "session-1hole")?.run_id,
    ).toBe("run-live-10198a04");
    expect(
      findDefaultRunForModule(multiSessionRuns, "analysis.dispersion", "session-empty"),
    ).toBeNull();

    const oneHoleSource = catalogItemToAnalysisSource(
      multiSessionRuns[1]!,
      "Dispersion #1",
      "http://127.0.0.1:13009",
    );
    expect(oneHoleSource.kind).toBe("saved-run");
    expect(isExplicitNonLiveSourceForBackend(oneHoleSource, "http://127.0.0.1:13009")).toBe(false);
    expect(
      isStaleSessionBoundSavedRunSource(oneHoleSource, {
        apiBaseUrl: "http://127.0.0.1:13009",
        sessionId: "session-2holes",
      }),
    ).toBe(true);
    expect(
      isStaleSessionBoundSavedRunSource(oneHoleSource, {
        apiBaseUrl: "http://127.0.0.1:13009",
        sessionId: "session-1hole",
      }),
    ).toBe(false);
    // Explicit external disk folders remain non-live and preserved across tab switches.
    expect(
      isExplicitNonLiveSourceForBackend(
        {
          kind: "saved-run",
          id: "saved-run:disk-1",
          runId: "disk-1",
          folderPath: "/tmp/external-run",
          label: "External disk run",
        },
        "http://127.0.0.1:13009",
      ),
    ).toBe(true);

    const contextStore = new AnalysisContextStore();
    const catalogStore = new AnalysisRunCatalogStore();
    catalogStore.setRunsForTesting(multiSessionRuns, "run-live-9efb2bf3", "session-2holes");
    const mockApi = {
      getBaseUrl: () => "http://127.0.0.1:13009",
      getActiveSessionId: () => "session-2holes",
      subscribeActiveSessionId: () => () => {},
    };

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore, api: mockApi } as never}>
        <AnalyzeCalculationRunsShelf
          catalogStore={catalogStore}
          moduleId="analysis.dispersion"
          title="Dispersion Runs"
        />
      </KernelContext.Provider>,
    );

    // By default in the 2-hole session tab, ONLY the 2-hole run is shown.
    expect(host.querySelector('[data-run-id="run-live-9efb2bf3"]')).toBeTruthy();
    expect(host.querySelector('[data-run-id="run-live-10198a04"]')).toBeNull();

    const allSessionsBtn = Array.from(host.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("All sessions (2)"),
    );
    expect(allSessionsBtn).toBeTruthy();

    act(() => {
      allSessionsBtn!.click();
    });

    // Once toggled, both runs appear and the 1-hole run is clearly tagged with its session name.
    expect(host.querySelector('[data-run-id="run-live-9efb2bf3"]')).toBeTruthy();
    const oneHoleRow = host.querySelector('[data-run-id="run-live-10198a04"]');
    expect(oneHoleRow).toBeTruthy();
    expect(oneHoleRow?.textContent).toContain("Other session · cofeb_2300x700_1hole_h16");
  });

  it("refreshes without self-aborting on session switch and discards stale responses from previous sessions", async () => {
    const runA: AnalysisRunCatalogItem = {
      ...MOCK_RUNS[0]!,
      run_id: "run-sess-a",
      session_id: "session-a",
      session_name: "cofeb_1hole",
      label: "cofeb_1hole",
      is_active_session_run: true,
    };
    const runB: AnalysisRunCatalogItem = {
      ...MOCK_RUNS[0]!,
      run_id: "run-sess-b",
      session_id: "session-b",
      session_name: "cofeb_2holes",
      label: "cofeb_2holes",
      is_active_session_run: true,
    };

    // Part 1 (Finding 1): switching session A -> B in AnalyzeCalculationRunsShelf MUST NOT
    // self-abort the B fetch before it resolves.
    const requestedUrls: string[] = [];
    const abortedSignals: boolean[] = [];
    const pendingFetches: Array<{
      readonly url: string;
      readonly signal?: AbortSignal;
      readonly resolve: (resp: Response) => void;
    }> = [];

    const mockFetchImpl: typeof fetch = (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      requestedUrls.push(url);
      const signal = init?.signal ?? undefined;
      return new Promise<Response>((resolve, reject) => {
        if (signal?.aborted) {
          abortedSignals.push(true);
          reject(new DOMException("Aborted", "AbortError"));
          return;
        }
        signal?.addEventListener(
          "abort",
          () => {
            abortedSignals.push(true);
            reject(new DOMException("Aborted", "AbortError"));
          },
          { once: true },
        );
        pendingFetches.push({ url, signal, resolve });
      });
    };

    const contextStore = new AnalysisContextStore();
    const catalogStore = new AnalysisRunCatalogStore();
    catalogStore.setRunsForTesting([runA], "run-sess-a", "session-a");

    const realApi = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:13009",
      sessionId: "session-a",
      fetchImpl: mockFetchImpl,
    });

    const host = mount(
      <KernelContext.Provider value={{ analysisContext: contextStore, api: realApi } as never}>
        <AnalyzeCalculationRunsShelf
          catalogStore={catalogStore}
          moduleId="analysis.dispersion"
          title="Dispersion Runs"
        />
      </KernelContext.Provider>,
    );

    expect(host.querySelector('[data-run-id="run-sess-a"]')).toBeTruthy();
    expect(requestedUrls).toHaveLength(0);

    // Switch session tab A -> B
    await act(async () => {
      realApi.setActiveSessionId("session-b");
      await new Promise((r) => setTimeout(r, 10));
    });

    expect(requestedUrls).toEqual([
      "http://127.0.0.1:13009/v2/analysis/runs?session_id=session-b",
    ]);
    expect(pendingFetches).toHaveLength(1);
    expect(pendingFetches[0]!.signal?.aborted).toBe(false);
    expect(abortedSignals).toHaveLength(0);

    // Resolve B response -> shelf updates cleanly to B's run.
    await act(async () => {
      pendingFetches[0]!.resolve(
        new Response(
          JSON.stringify({
            schema_version: "1",
            total_runs: 2,
            active_session_run_id: "run-sess-b",
            runs: [
              { ...runA, is_active_session_run: false },
              runB,
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
      );
      await new Promise((r) => setTimeout(r, 10));
    });

    expect(catalogStore.get().activeSessionId).toBe("session-b");
    expect(catalogStore.get().activeSessionRunId).toBe("run-sess-b");
    expect(host.querySelector('[data-run-id="run-sess-b"]')).toBeTruthy();

    // Part 2 (Finding 2): out-of-order delayed response from session A settling AFTER
    // switching to session B MUST NOT overwrite catalog or auto-select run A into B.
    const raceStore = new AnalysisRunCatalogStore();
    const raceContext = new AnalysisContextStore();
    pendingFetches.length = 0;

    const raceApi = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:13009",
      sessionId: "session-a",
      fetchImpl: mockFetchImpl,
    });

    const pA = raceStore.refresh(raceApi, {
      force: true,
      contextStore: raceContext,
      moduleId: "analysis.dispersion",
    });
    await new Promise((r) => setTimeout(r, 10));
    expect(pendingFetches).toHaveLength(1);
    const reqA = pendingFetches[0]!;

    // Switch to session B BEFORE A's response resolves.
    raceApi.setActiveSessionId("session-b");
    const pB = raceStore.refresh(raceApi, {
      force: true,
      contextStore: raceContext,
      moduleId: "analysis.dispersion",
    });
    await new Promise((r) => setTimeout(r, 10));
    expect(pendingFetches).toHaveLength(2);
    const reqB = pendingFetches[1]!;

    // Stale A response arrives first (or resolves despite abort race).
    reqA.resolve(
      new Response(
        JSON.stringify({
          schema_version: "1",
          total_runs: 1,
          active_session_run_id: "run-sess-a",
          runs: [runA],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    await pA;

    expect(raceContext.get().activeSource).toBeNull();
    expect(raceStore.get().activeSessionRunId).toBeNull();

    // Now B response arrives and commits cleanly.
    reqB.resolve(
      new Response(
        JSON.stringify({
          schema_version: "1",
          total_runs: 2,
          active_session_run_id: "run-sess-b",
          runs: [
            { ...runA, is_active_session_run: false },
            runB,
          ],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    await pB;

    expect(raceStore.get().activeSessionId).toBe("session-b");
    expect(raceStore.get().activeSessionRunId).toBe("run-sess-b");
    expect(raceContext.get().activeSource?.id).toBe("active-study:session-b:run-sess-b");
  });
});

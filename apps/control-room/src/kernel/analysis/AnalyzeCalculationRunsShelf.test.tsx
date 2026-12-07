// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  AnalysisContextStore,
  AnalysisRunCatalogStore,
  AnalyzeCalculationRunsShelf,
  buildModuleRunDisplayLabels,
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
});

import { act } from "react";
import type { ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { KernelContext } from "@/kernel/KernelContext";
import { sessionErrorStore } from "@/kernel/diagnostics/sessionErrorStore";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { LayoutController } from "@/kernel/layout/LayoutController";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";
import { quickChartWorkspaceStore } from "@/kernel/workspace/quickChartWorkspace";

import FooterModule from "./FooterModule";
import {
  resetFooterLogFilters,
  setFooterChannelFilter,
  setFooterLogsPaused,
} from "./footerUiStore";
import type { ProblemsProjectionModel } from "./operationsProblemsModel";

const EMPTY_PROBLEMS: ProblemsProjectionModel = {
  errorCount: 0,
  gaps: [],
  infoCount: 0,
  rows: [],
  warningCount: 0,
};

const problemsProjectionState = vi.hoisted(() => ({
  model: {
    errorCount: 0,
    gaps: [],
    infoCount: 0,
    rows: [],
    warningCount: 0,
  } as ProblemsProjectionModel,
}));

vi.mock("./useProblemsProjection", () => ({
  useProblemsProjection: () => problemsProjectionState.model,
}));

vi.mock("@/kernel/resources/useSessionStatus", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/kernel/resources/useSessionStatus")>(),
  useSessionStatusSelector: () => null,
}));
vi.mock("@/kernel/resources/studyRuntimeResources", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/kernel/resources/studyRuntimeResources")>(),
  useStageExecutionResource: () => ({ data: null, status: "idle" }),
}));

vi.mock("@/shared/analysis-charts/QuickChartResourceView", () => ({
  QuickChartResourceView: () => <div>Quick resource mounted</div>,
}));

vi.mock("@/shared/ui/Tabs", () => ({
  Tabs: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  TabsContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  TabsList: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  TabsTrigger: ({ children }: { children?: ReactNode }) => <button>{children}</button>,
}));

describe("Footer Quick Chart lifecycle", () => {
  it("keeps Quick Chart conditional and preserves the Logs toolbar state", async () => {
    setFooterChannelFilter("transport");
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.setBottomPanelTab("logs");
    const kernel = {
      bus,
      commandDiagnostics: {
        clear: vi.fn(),
        getVersion: () => 0,
        listNewestFirst: () => [],
        subscribe: () => () => undefined,
      },
      diagnostics: {
        clear: vi.fn(),
        getVersion: () => 0,
        listNewestFirst: () => [],
        subscribe: () => () => undefined,
      },
      layout,
    } as unknown as KernelApi;
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <FooterModule
              config={{}}
              kernel={kernel}
              moduleId="transport-footer"
              setConfig={vi.fn()}
              slotId="panel-bottom"
            />
          </KernelContext.Provider>,
        );
      });
      expect(container.textContent).not.toContain("Quick resource mounted");
      expect(container.querySelector(".fm-footer__clear")).not.toBeNull();
      const httpFilter = Array.from(
        container.querySelectorAll<HTMLButtonElement>("button[aria-pressed]"),
      ).find((button) => button.textContent?.trim() === "HTTP");
      expect(httpFilter?.getAttribute("aria-pressed")).toBe("false");
      expect(container.textContent).not.toContain("HTTP + WS + Perf");

      await act(async () => httpFilter?.click());
      const selectedHttpFilter = Array.from(
        container.querySelectorAll<HTMLButtonElement>("button[aria-pressed]"),
      ).find((button) => button.textContent?.trim() === "HTTP");
      expect(selectedHttpFilter?.getAttribute("aria-pressed")).toBe("true");

      await act(async () => {
        container.querySelector<HTMLButtonElement>(".fm-footer__clear")?.click();
      });
      expect(kernel.commandDiagnostics.clear).toHaveBeenCalledTimes(1);
      expect(kernel.diagnostics.clear).toHaveBeenCalledTimes(1);

      await act(async () => layout.openBottomPanel("quick-chart"));
      expect(container.textContent).toContain("Quick resource mounted");
      expect(container.querySelector(".fm-footer__clear")).toBeNull();
      expect(layout.get().activeViewportMainModuleId).toBe("viewport-3d");

      await act(async () => layout.setBottomPanelTab("logs"));
      expect(container.textContent).not.toContain("Quick resource mounted");
      const restoredHttpFilter = Array.from(
        container.querySelectorAll<HTMLButtonElement>("button[aria-pressed]"),
      ).find((button) => button.textContent?.trim() === "HTTP");
      expect(restoredHttpFilter?.getAttribute("aria-pressed")).toBe("true");
    } finally {
      await act(async () => root.unmount());
      resetFooterLogFilters();
      setFooterLogsPaused(false);
      setFooterChannelFilter("transport");
      dom.restore();
    }
  });

  it("supports Quick Chart jump/unpin actions and live footer tab badges", async () => {
    resetFooterLogFilters();
    setFooterLogsPaused(false);
    quickChartWorkspaceStore.clear();
    sessionErrorStore.clear();

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.openBottomPanel("quick-chart");

    const transportEntries = [
      {
        byteLength: 120,
        channel: "http" as const,
        contentType: "application/json",
        detail: "backend failure",
        direction: "rx" as const,
        durationMs: 14,
        id: "err-1",
        messageType: null,
        method: "POST",
        outcome: "error" as const,
        path: "/api/v2/simulation/commands",
        requestId: "req-err-1",
        status: 500,
        timestampMs: 1_700_000_000_000,
      },
    ];
    const kernel = {
      bus,
      commandDiagnostics: {
        clear: vi.fn(),
        getVersion: () => 0,
        listNewestFirst: () => [],
        subscribe: () => () => undefined,
      },
      diagnostics: {
        clear: vi.fn(),
        getVersion: () => 1,
        listNewestFirst: () => transportEntries,
        subscribe: () => () => undefined,
      },
      layout,
    } as unknown as KernelApi;

    problemsProjectionState.model = {
      errorCount: 1,
      gaps: [],
      infoCount: 0,
      rows: [
        {
          code: "MESH_BUILD_FAILED",
          detail: "Last good unavailable",
          id: "mesh:1",
          message: "Solver failed to converge",
          revision: "1",
          severity: "error",
          source: "Mesh",
        },
      ],
      warningCount: 0,
    };

    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <FooterModule
              config={{}}
              kernel={kernel}
              moduleId="transport-footer"
              setConfig={vi.fn()}
              slotId="panel-bottom"
            />
          </KernelContext.Provider>,
        );
      });

      // Live badges appear on Logs and Problems tabs from canonical projection.
      expect(container.querySelector('[aria-label="1 log errors"]')?.textContent).toBe("1");
      expect(container.querySelector('[aria-label="1 errors"]')?.textContent).toBe("1");

      // Stale sessionErrorStore entries MUST NOT trigger a Problems badge when projection has 0 rows.
      problemsProjectionState.model = EMPTY_PROBLEMS;
      await act(async () => {
        sessionErrorStore.record({
          category: "backend",
          message: "Stale historical error",
          severity: "error",
          source: "engine",
          title: "Stale error",
        });
        root.render(
          <KernelContext.Provider value={kernel}>
            <FooterModule
              config={{}}
              kernel={kernel}
              moduleId="transport-footer"
              setConfig={vi.fn()}
              slotId="panel-bottom"
            />
          </KernelContext.Provider>,
        );
      });
      expect(container.querySelector('[aria-label="1 errors"]')).toBeNull();
      expect(container.querySelector('[aria-label="2 errors"]')).toBeNull();

      // Unpinned Quick Chart provides direct navigation buttons to Live Charts and Analysis.
      expect(container.querySelector('[data-quick-chart-empty-actions="true"]')).not.toBeNull();
      const analysisButton = Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
        .find((button) => button.textContent?.includes("Analysis"));
      await act(async () => analysisButton?.click());
      expect(layout.get().activeViewportMainModuleId).toBe("analysis-plots");

      // Pinning a chart renders source badge, series summary, and Unpin control.
      await act(async () => {
        quickChartWorkspaceStore.pin({
          chartId: "live-charts:scalar-1",
          displayUnits: {},
          range: null,
          selectedSeriesIds: ["data.table:default:t:mx", "data.table:default:t:my"],
          tableId: "default",
          xAxisId: "t",
        });
      });

      expect(
        container.querySelector('[data-pinned-quick-chart-source="live-charts"]')?.textContent,
      ).toContain("⟨m_x⟩, ⟨m_y⟩ vs t");

      const unpinButton = container.querySelector<HTMLButtonElement>(
        'button[aria-label="Unpin Quick Chart"]',
      );
      await act(async () => unpinButton?.click());
      expect(quickChartWorkspaceStore.getSnapshot().pinned).toBeNull();
      expect(container.querySelector('[data-quick-chart-empty-actions="true"]')).not.toBeNull();
    } finally {
      await act(async () => root.unmount());
      problemsProjectionState.model = EMPTY_PROBLEMS;
      quickChartWorkspaceStore.clear();
      sessionErrorStore.clear();
      resetFooterLogFilters();
      setFooterLogsPaused(false);
      dom.restore();
    }
  });

  it("preserves the paused Logs frozen snapshot across tab switches", async () => {
    resetFooterLogFilters();
    setFooterLogsPaused(false);
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    layout.setBottomPanelTab("logs");

    const listeners = new Set<() => void>();
    let version = 1;
    let transportEntries = [
      {
        byteLength: 64,
        channel: "http" as const,
        contentType: "application/json",
        detail: null,
        direction: "rx" as const,
        durationMs: 10,
        id: "initial-entry",
        messageType: null,
        method: "GET",
        outcome: "ok" as const,
        path: "/api/v2/session/status",
        requestId: "req-1",
        status: 200,
        timestampMs: 1_700_000_000_000,
      },
    ];
    const kernel = {
      bus,
      commandDiagnostics: {
        clear: vi.fn(),
        getVersion: () => 0,
        listNewestFirst: () => [],
        subscribe: () => () => undefined,
      },
      diagnostics: {
        clear: vi.fn(),
        getVersion: () => version,
        listNewestFirst: () => transportEntries,
        subscribe: (listener: () => void) => {
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
      },
      layout,
    } as unknown as KernelApi;

    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <FooterModule
              config={{}}
              kernel={kernel}
              moduleId="transport-footer"
              setConfig={vi.fn()}
              slotId="panel-bottom"
            />
          </KernelContext.Provider>,
        );
      });

      const pauseButton = Array.from(container.querySelectorAll<HTMLButtonElement>("button"))
        .find((button) => button.textContent?.includes("Live"));
      expect(pauseButton).toBeDefined();
      await act(async () => pauseButton?.click());

      // Switch away to Quick Chart while new transport events arrive.
      await act(async () => layout.openBottomPanel("quick-chart"));
      transportEntries = [
        {
          ...transportEntries[0]!,
          id: "buffered-entry",
          path: "/api/v2/simulation/new-event",
          timestampMs: 1_700_000_005_000,
        },
        ...transportEntries,
      ];
      version += 1;
      await act(async () => {
        for (const listener of listeners) listener();
      });

      // Returning to Logs keeps the frozen snapshot and displays the +1 buffered count.
      await act(async () => layout.setBottomPanelTab("logs"));
      expect(container.textContent).toContain("Paused");
      expect(container.textContent).toContain("+1");
      expect(container.textContent).not.toContain("/api/v2/simulation/new-event");
    } finally {
      await act(async () => root.unmount());
      resetFooterLogFilters();
      setFooterLogsPaused(false);
      dom.restore();
    }
  });
});

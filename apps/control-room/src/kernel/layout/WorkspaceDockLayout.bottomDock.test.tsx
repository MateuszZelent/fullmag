import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, useLayoutEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ChartViewportHandoffController } from "@/kernel/visualization/ChartViewportHandoffController";
import { ControlRoomApi } from "../api/ControlRoomApi";
import { RequestDiagnosticsController } from "../api/RequestDiagnosticsController";
import { ObjectMoveToolController } from "../authoring/ObjectMoveToolController";
import { ObjectEditSessionController } from "../authoring/object-edit/ObjectEditSessionController";
import { CommandDiagnosticsController } from "../commands/CommandDiagnosticsController";
import { CommandRegistry } from "../commands/CommandRegistry";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { KernelContext } from "../KernelContext";
import { ModuleRegistry } from "../module/ModuleRegistry";
import { DiagnosticRecorderController } from "../performance/diagnostic-recorder/DiagnosticRecorderController";
import { RealtimeConnectionController } from "../realtime/RealtimeConnectionController";
import { RealtimeInvalidationBridge } from "../realtime/RealtimeInvalidationBridge";
import { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import { SelectionController } from "../selection/SelectionController";
import type { KernelApi } from "../types";
import { AnalysisFieldOverlayController } from "../visualization/AnalysisFieldOverlayController";
import { CameraRegistryController } from "../visualization/CameraRegistryController";
import { ModeCompositionController } from "../visualization/ModeCompositionController";
import { ObjectVisualizationController } from "../visualization/ObjectVisualizationController";
import { VisualizationDebugController } from "../visualization/VisualizationDebugController";
import { VisualizationRegistrySyncController } from "../visualization/VisualizationRegistrySyncController";

import { setBottomDockExpanded } from "./bottomDockPreference";
import { LayoutController } from "./LayoutController";
import { installSimulationPreparationTestDom } from "./simulationPreparationTestDom.test-support";

type MockLayout = Record<string, number>;

interface RecordedPanelProps {
  collapsible?: boolean;
  defaultSize?: number | string;
  id?: string;
  minSize?: number | string;
}

const mockPanelState = vi.hoisted(() => ({
  verticalLayout: { "workspace-main": 70, "panel-bottom": 30 } as MockLayout,
  verticalSetLayoutCalls: [] as MockLayout[],
  bottomPanelProps: null as RecordedPanelProps | null,
  bottomResizeCalls: [] as Array<number | string>,
  bottomCollapseCalls: 0,
}));

vi.mock("react-resizable-panels", () => ({
  Group: ({
    children,
    defaultLayout,
    groupRef,
    onLayoutChanged,
    orientation,
  }: {
    children?: ReactNode;
    defaultLayout?: MockLayout;
    groupRef?: {
      current: {
        getLayout: () => MockLayout;
        setLayout: (layout: MockLayout) => MockLayout;
      } | null;
    };
    onLayoutChanged?: (layout: MockLayout, meta: unknown) => void;
    orientation?: "horizontal" | "vertical";
  }) => {
    useLayoutEffect(() => {
      if (orientation !== "vertical") {
        if (groupRef) {
          const horizontal = {
            "panel-left": 20,
            "viewport-main": 54,
            "panel-right": 26,
          };
          groupRef.current = {
            getLayout: () => horizontal,
            setLayout: (layout: MockLayout) => layout,
          };
        }
        return;
      }

      if (groupRef) {
        groupRef.current = {
          getLayout: () => mockPanelState.verticalLayout,
          setLayout: (layout: MockLayout) => {
            mockPanelState.verticalSetLayoutCalls.push(layout);
            mockPanelState.verticalLayout = layout;
            onLayoutChanged?.(layout, { isUserInteraction: false });
            return layout;
          },
        };
      }
      onLayoutChanged?.(mockPanelState.verticalLayout, {
        isUserInteraction: false,
      });
    }, [groupRef, onLayoutChanged, orientation]);

    return (
      <div data-orientation={orientation} data-initial-right={defaultLayout?.["panel-right"]}>
        {children}
      </div>
    );
  },
  Panel: ({
    children,
    className,
    collapsible,
    defaultSize,
    id,
    minSize,
    panelRef,
    ...rest
  }: {
    children?: ReactNode;
    className?: string;
    collapsible?: boolean;
    defaultSize?: number | string;
    id?: string;
    minSize?: number | string;
    panelRef?: (
      handle: {
        collapse: () => void;
        expand: () => void;
        getSize: () => { asPercentage: number; inPixels: number };
        isCollapsed: () => boolean;
        resize: (size: number | string) => void;
      } | null,
    ) => void;
    [key: string]: unknown;
  }) => {
    if (id === "panel-bottom") {
      mockPanelState.bottomPanelProps = {
        collapsible,
        defaultSize,
        id,
        minSize,
      };
    }

    useLayoutEffect(() => {
      if (!panelRef) return;
      panelRef({
        collapse: () => {
          if (id === "panel-bottom") mockPanelState.bottomCollapseCalls += 1;
        },
        expand: () => {},
        getSize: () => ({ asPercentage: 30, inPixels: 270 }),
        isCollapsed: () => false,
        resize: (size: number | string) => {
          if (id === "panel-bottom") mockPanelState.bottomResizeCalls.push(size);
        },
      });
      return () => panelRef(null);
    }, [id, panelRef]);

    return (
      <div
        data-panel="true"
        data-folded={rest["data-folded"] as string | undefined}
        data-dock-hidden={rest["data-dock-hidden"] as string | undefined}
        id={id}
      >
        <div className={className}>{children}</div>
      </div>
    );
  },
  Separator: ({
    className,
    disabled,
  }: {
    className?: string;
    disabled?: boolean;
  }) => (
    <div
      className={className}
      data-separator={disabled ? "disabled" : "inactive"}
      role="separator"
    />
  ),
}));

vi.mock("./SlotHost", () => ({
  SlotHost: ({ slotId }: { slotId: string }) => (
    <section className="fm-slot" data-slot-id={slotId} />
  ),
}));

vi.mock("./ViewportTabHost", () => ({
  ViewportTabHost: () => <div data-testid="viewport-tab-host" />,
}));

vi.mock("./WorkspaceSideRail", () => ({
  WorkspaceSideRail: ({ side }: { side: string }) => (
    <aside className="fm-side-rail" data-side={side} />
  ),
}));

import { WorkspaceDockLayout } from "./WorkspaceDockLayout";

const BOTTOM_AUTO_SAVE_KEY = "fullmag-workspace-main:retained-v1";

function createMemoryStorage(): Storage {
  const entries = new Map<string, string>();
  return {
    get length() {
      return entries.size;
    },
    clear() {
      entries.clear();
    },
    getItem(key: string) {
      return entries.get(key) ?? null;
    },
    key(index: number) {
      return Array.from(entries.keys())[index] ?? null;
    },
    removeItem(key: string) {
      entries.delete(key);
    },
    setItem(key: string, value: string) {
      entries.set(key, String(value));
    },
  };
}

function makeKernel(): KernelApi {
  const bus = new EventBus<KernelEventMap>();
  const resources = new ResourceInvalidationController(bus);
  const api = new ControlRoomApi({ fetchImpl: async () => new Response("{}") });
  return {
    api,
    analysisFieldOverlay: new AnalysisFieldOverlayController(),
    chartViewportHandoff: new ChartViewportHandoffController(),
    bus,
    cameraRegistry: new CameraRegistryController({ api: api.visualization }),
    commandDiagnostics: new CommandDiagnosticsController(),
    commands: new CommandRegistry(),
    diagnostics: new RequestDiagnosticsController(),
    diagnosticRecorder: new DiagnosticRecorderController({
      config: { enabled: false },
    }),
    layout: new LayoutController(bus),
    modules: new ModuleRegistry(),
    objectEditSession: new ObjectEditSessionController(),
    objectMoveTool: new ObjectMoveToolController(),
    modeComposition: new ModeCompositionController({
      getActiveModeComposition: (options) =>
        api.visualization.modeComposition.active(options),
      patchActiveModeComposition: (patch, options) =>
        api.visualization.modeComposition.patch(patch, options),
    }),
    realtime: new RealtimeInvalidationBridge(resources),
    realtimeConnection: new RealtimeConnectionController(),
    resources,
    selection: new SelectionController(bus),
    visualization: new ObjectVisualizationController(),
    visualizationDebug: new VisualizationDebugController(),
    visualizationSync: new VisualizationRegistrySyncController({
      api: api.visualization,
      resources,
    }),
  };
}

describe("WorkspaceDockLayout bottom diagnostics dock folding", () => {
  let dom: ReturnType<typeof installSimulationPreparationTestDom>;

  beforeEach(() => {
    dom = installSimulationPreparationTestDom();
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      value: createMemoryStorage(),
    });
    mockPanelState.verticalLayout = { "workspace-main": 70, "panel-bottom": 30 };
    mockPanelState.verticalSetLayoutCalls = [];
    mockPanelState.bottomPanelProps = null;
    mockPanelState.bottomResizeCalls = [];
    mockPanelState.bottomCollapseCalls = 0;
    setBottomDockExpanded(true, { persist: false });
  });

  afterEach(() => {
    setBottomDockExpanded(true, { persist: false });
    dom.restore();
  });

  it("uses the saved Inspector width for the first layout before restoring scroll", async () => {
    const key = "fullmag-workspace-columns:retained-v1:panel-left|viewport-main|panel-right";
    const saved = JSON.stringify({ "panel-left": 19.369, "viewport-main": 58.979, "panel-right": 21.652 });
    window.localStorage.setItem(key, saved);
    setBottomDockExpanded(false, { persist: false });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={makeKernel()}>
            <WorkspaceDockLayout />
          </KernelContext.Provider>,
        );
      });
      const group = container.querySelector('[data-orientation="horizontal"]');
      expect(group?.getAttribute("data-initial-right")).toBe("21.652");
      expect(window.localStorage.getItem(key)).toBe(saved);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("toggles data-folded without mutating or overwriting the saved expanded split ratio", async () => {
    const savedExpanded = JSON.stringify({
      "workspace-main": 72,
      "panel-bottom": 28,
    });
    window.localStorage.setItem(BOTTOM_AUTO_SAVE_KEY, savedExpanded);
    setBottomDockExpanded(false, { persist: false });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={makeKernel()}>
            <WorkspaceDockLayout />
          </KernelContext.Provider>,
        );
      });

      const bottomPanel = container.querySelector('[id="panel-bottom"]');
      expect(bottomPanel?.getAttribute("data-folded")).toBe("true");
      expect(bottomPanel?.getAttribute("data-dock-hidden")).toBeNull();
      expect(
        container.querySelector('[data-separator="disabled"]'),
      ).not.toBeNull();

      // ResizablePanel keeps stable expanded constraints and restores 72/28 underneath.
      expect(mockPanelState.bottomPanelProps).toEqual({
        collapsible: false,
        defaultSize: "30%",
        id: "panel-bottom",
        minSize: "100px",
      });
      expect(mockPanelState.bottomCollapseCalls).toBe(0);
      expect(mockPanelState.bottomResizeCalls).toEqual([]);
      expect(mockPanelState.verticalSetLayoutCalls).toContainEqual({
        "workspace-main": 72,
        "panel-bottom": 28,
      });
      expect(window.localStorage.getItem(BOTTOM_AUTO_SAVE_KEY)).toBe(savedExpanded);

      // Unfolding simply clears data-folded so the preserved 72/28 split takes effect immediately.
      await act(async () => {
        setBottomDockExpanded(true, { persist: false });
      });

      expect(bottomPanel?.getAttribute("data-folded")).toBeNull();
      expect(
        container.querySelector('[data-separator="disabled"]'),
      ).toBeNull();
      expect(window.localStorage.getItem(BOTTOM_AUTO_SAVE_KEY)).toBe(savedExpanded);

      // Folding back re-applies data-folded while still preserving 72/28 in storage.
      await act(async () => {
        setBottomDockExpanded(false, { persist: false });
      });

      expect(bottomPanel?.getAttribute("data-folded")).toBe("true");
      expect(window.localStorage.getItem(BOTTOM_AUTO_SAVE_KEY)).toBe(savedExpanded);
      expect(mockPanelState.bottomResizeCalls).toEqual([]);
    } finally {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    }
  });

  it("drops a legacy poisoned folded ratio from localStorage before vertical layout restore", async () => {
    window.localStorage.setItem(
      BOTTOM_AUTO_SAVE_KEY,
      JSON.stringify({ "workspace-main": 95.3, "panel-bottom": 4.7 }),
    );
    setBottomDockExpanded(false, { persist: false });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={makeKernel()}>
            <WorkspaceDockLayout />
          </KernelContext.Provider>,
        );
      });

      // Poisoned 95.3/4.7 must never be passed to setLayout.
      expect(mockPanelState.verticalSetLayoutCalls).toEqual([]);
      expect(window.localStorage.getItem(BOTTOM_AUTO_SAVE_KEY)).toBeNull();
    } finally {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    }
  });

  it("marks panel-bottom with data-dock-hidden when hidden via layout visibility", async () => {
    const kernel = makeKernel();
    kernel.layout.setPanelVisible("bottom", false);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <WorkspaceDockLayout />
          </KernelContext.Provider>,
        );
      });

      const bottomPanel = container.querySelector('[id="panel-bottom"]');
      expect(bottomPanel?.getAttribute("data-dock-hidden")).toBe("true");
      expect(bottomPanel?.getAttribute("data-folded")).toBeNull();
      expect(
        container.querySelector('[data-separator="disabled"]'),
      ).not.toBeNull();
    } finally {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    }
  });

  it("locks folded and hidden bottom dock heights in layout.css and anchors .fm-footer__bar in footer.css", () => {
    const layoutCss = readFileSync(
      resolve(__dirname, "../../design/styles/layout.css"),
      "utf8",
    );
    const footerCss = readFileSync(
      resolve(__dirname, "../../design/styles/footer.css"),
      "utf8",
    );
    expect(layoutCss).toContain(
      '[data-panel][id="panel-bottom"][data-folded="true"]',
    );
    expect(layoutCss).toContain("flex: 0 0 42px !important;");
    expect(layoutCss).toContain(
      '[data-panel][id="panel-bottom"][data-dock-hidden="true"]',
    );
    expect(footerCss).toMatch(
      /\.fm-footer\[data-expanded="false"\]\s*\{[^}]*grid-template-rows:\s*max-content\s+0;[^}]*align-content:\s*start;/s,
    );
  });
});

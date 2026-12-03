import { readFileSync } from "node:fs";
import {
  act,
  createContext,
  useContext,
  useEffect,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
} from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ControlRoomApi } from "../api/ControlRoomApi";
import { RequestDiagnosticsController } from "../api/RequestDiagnosticsController";
import { ObjectEditSessionController } from "../authoring/object-edit/ObjectEditSessionController";
import { ObjectMoveToolController } from "../authoring/ObjectMoveToolController";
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
import type { KernelApi, ModuleManifest } from "../types";
import { AnalysisFieldOverlayController } from "../visualization/AnalysisFieldOverlayController";
import { CameraRegistryController } from "../visualization/CameraRegistryController";
import { ChartViewportHandoffController } from "@/kernel/visualization/ChartViewportHandoffController";
import { ModeCompositionController } from "../visualization/ModeCompositionController";
import { ObjectVisualizationController } from "../visualization/ObjectVisualizationController";
import { VisualizationDebugController } from "../visualization/VisualizationDebugController";
import { VisualizationRegistrySyncController } from "../visualization/VisualizationRegistrySyncController";

import { LayoutController } from "./LayoutController";
import {
  findElement,
  installSimulationPreparationTestDom,
  TestEvent,
} from "./simulationPreparationTestDom.test-support";
import { ViewportTabHost } from "./ViewportTabHost";
import { __viewportTabHostTestUtils } from "./ViewportTabHost.model";

const TabsCtx = createContext<{
  value?: string;
  onValueChange?: (next: string) => void;
}>({});

vi.mock("@/shared/ui/Resizable", () => {
  const ResizablePanelGroup = ({
    children,
    className,
    direction,
    panelCount,
    panelIds,
    ...props
  }: {
    children?: ReactNode;
    className?: string;
    direction?: "horizontal" | "vertical";
    panelCount?: number;
    panelIds?: readonly string[];
    autoSaveId?: string;
    [key: string]: unknown;
  }) => (
    <div
      className={className}
      data-direction={direction}
      data-panel-count={panelCount}
      data-panel-group="true"
      data-panel-ids={panelIds?.join(",")}
      data-placement={props["data-placement"] as string | undefined}
      data-reversed={props["data-reversed"] as string | undefined}
      data-split={props["data-split"] as string | undefined}
    >
      {children}
    </div>
  );
  const ResizablePanel = ({
    children,
    className,
    defaultSize,
    id,
    minSize,
  }: {
    children?: ReactNode;
    className?: string;
    defaultSize?: number | string;
    id?: string;
    minSize?: number | string;
  }) => (
    <div
      className={className}
      data-default-size={
        defaultSize !== undefined ? String(defaultSize) : undefined
      }
      data-min-size={minSize !== undefined ? String(minSize) : undefined}
      data-panel="true"
      id={id}
    >
      {children}
    </div>
  );
  const ResizableHandle = ({ className }: { className?: string }) => (
    <div
      aria-label="Resize split panes"
      className={className}
      data-testid="resize-handle"
      role="separator"
      tabIndex={0}
    />
  );
  return { ResizableHandle, ResizablePanel, ResizablePanelGroup };
});

vi.mock("@/shared/ui/Tooltip", () => {
  const PassThrough = ({ children }: { children?: ReactNode }) => (
    <>{children}</>
  );
  return {
    Tooltip: PassThrough,
    TooltipContent: () => null,
    TooltipProvider: PassThrough,
    TooltipTrigger: PassThrough,
  };
});

vi.mock("@/shared/ui/Tabs", () => ({
  Tabs: ({
    children,
    className,
    onValueChange,
    value,
  }: {
    children?: ReactNode;
    className?: string;
    onValueChange?: (next: string) => void;
    value?: string;
  }) => (
    <TabsCtx.Provider value={{ onValueChange, value }}>
      <div className={className}>{children}</div>
    </TabsCtx.Provider>
  ),
  TabsList: ({
    children,
    className,
    ...props
  }: {
    children?: ReactNode;
    className?: string;
    [key: string]: unknown;
  }) => (
    <div className={className} role="tablist" {...props}>
      {children}
    </div>
  ),
  TabsTrigger: ({
    children,
    onClick,
    value,
    ...props
  }: {
    children?: ReactNode;
    onClick?: (event: ReactMouseEvent<HTMLButtonElement>) => void;
    value: string;
    [key: string]: unknown;
  }) => {
    const ctx = useContext(TabsCtx);
    return (
      <button
        aria-selected={ctx.value === value}
        role="tab"
        type="button"
        {...props}
        onClick={(event) => {
          onClick?.(event);
          if (!event.defaultPrevented && !event.altKey && ctx.value !== value) {
            ctx.onValueChange?.(value);
          }
        }}
      >
        {children}
      </button>
    );
  },
}));

vi.mock("@/shared/ui/ContextMenu", () => ({
  ContextMenu: ({ children }: { children?: ReactNode }) => <>{children}</>,
  ContextMenuContent: ({ children }: { children?: ReactNode }) => (
    <div data-context-menu-content="true">{children}</div>
  ),
  ContextMenuItem: ({
    children,
    disabled,
    onSelect,
  }: {
    children?: ReactNode;
    disabled?: boolean;
    onSelect?: () => void;
  }) => (
    <button
      disabled={disabled}
      role="menuitem"
      type="button"
      onClick={() => onSelect?.()}
    >
      {children}
    </button>
  ),
  ContextMenuSeparator: () => null,
  ContextMenuTrigger: ({ children }: { children?: ReactNode }) => (
    <>{children}</>
  ),
}));

vi.mock("@/modules/analysis-plots/public", () => ({
  AnalyzeTopBarControls: () => <div data-mock-analyze-topbar="true" />,
}));

vi.mock("@/shared/ui/DropdownMenu", () => ({
  DropdownMenu: ({ children }: { children?: ReactNode }) => (
    <div data-dropdown-menu="true">{children}</div>
  ),
  DropdownMenuContent: ({
    children,
    onClick,
    onPointerDown,
  }: {
    children?: ReactNode;
    onClick?: (event: ReactMouseEvent<HTMLDivElement>) => void;
    onPointerDown?: (event: ReactMouseEvent<HTMLDivElement>) => void;
  }) => (
    <div
      data-dropdown-content="true"
      onClick={onClick}
      onPointerDown={onPointerDown}
    >
      {children}
    </div>
  ),
  DropdownMenuItem: ({
    children,
    onSelect,
    ...props
  }: {
    children?: ReactNode;
    onSelect?: () => void;
    [key: string]: unknown;
  }) => (
    <button
      role="menuitem"
      type="button"
      {...props}
      onClick={() => onSelect?.()}
    >
      {children}
    </button>
  ),
  DropdownMenuLabel: ({ children }: { children?: ReactNode }) => (
    <div>{children}</div>
  ),
  DropdownMenuSeparator: () => <hr />,
  DropdownMenuTrigger: ({ children }: { children?: ReactNode }) => (
    <>{children}</>
  ),
}));

function TestModule() {
  return <div>Mounted viewport module</div>;
}

const spyMountCounts: Record<string, number> = {};

function SpyViewportSurface({ surfaceId }: { surfaceId: string }) {
  useEffect(() => {
    spyMountCounts[surfaceId] = (spyMountCounts[surfaceId] ?? 0) + 1;
  }, [surfaceId]);
  return (
    <div data-spy-surface={surfaceId}>
      <button data-spy-focus={surfaceId} type="button">
        {surfaceId}
      </button>
    </div>
  );
}

function makeSpyComponent(surfaceId: string) {
  return function BoundSpyViewportSurface() {
    return <SpyViewportSurface surfaceId={surfaceId} />;
  };
}

const SPY_MODULES: Record<string, ModuleManifest> = {
  "viewport-3d": {
    id: "viewport-3d",
    title: "3D Viewport",
    version: "0.1.0",
    slots: ["viewport-main"],
    component: async () => ({ default: makeSpyComponent("viewport-3d") }),
  },
  "field-map": {
    id: "field-map",
    title: "2D View",
    version: "0.1.0",
    slots: ["viewport-main"],
    component: async () => ({ default: makeSpyComponent("field-map") }),
  },
  "live-charts": {
    id: "live-charts",
    title: "Live Charts",
    version: "0.1.0",
    slots: ["viewport-main"],
    component: async () => ({ default: makeSpyComponent("live-charts") }),
  },
  "analysis-plots": {
    id: "analysis-plots",
    title: "Analyze",
    version: "0.1.0",
    slots: ["viewport-main"],
    component: async () => ({ default: makeSpyComponent("analysis-plots") }),
  },
  "script-editor": {
    id: "script-editor",
    title: "Script",
    version: "0.1.0",
    slots: ["viewport-main"],
    component: async () => ({ default: makeSpyComponent("script-editor") }),
  },
};

function makeManifest(id: string, title: string): ModuleManifest {
  return {
    id,
    title,
    version: "0.1.0",
    slots: ["viewport-main"],
    component: async () => ({ default: TestModule }),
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

function makeSpyKernel(): KernelApi {
  const kernel = makeKernel();
  for (const manifest of Object.values(SPY_MODULES)) {
    kernel.modules.register(manifest);
  }
  return kernel;
}

beforeEach(() => {
  for (const key of Object.keys(spyMountCounts)) {
    delete spyMountCounts[key];
  }
});

describe("ViewportTabHost", () => {
  it("renders tab triggers for all center surfaces but mounts only the active module", () => {
    const kernel = makeKernel();
    kernel.modules.register(makeManifest("viewport-3d-test", "3D"));
    kernel.modules.register(makeManifest("cross-section-image-test", "Section"));
    kernel.modules.register(makeManifest("live-charts-test", "Live Charts"));
    kernel.modules.register(makeManifest("analysis-plots-test", "Plots"));

    for (const activeModuleId of [
      "viewport-3d-test",
      "live-charts-test",
      "analysis-plots-test",
      "viewport-3d-test",
    ]) {
      kernel.layout.setActiveViewportMainModule(activeModuleId);
      const html = renderToStaticMarkup(
        <KernelContext.Provider value={kernel}>
          <ViewportTabHost />
        </KernelContext.Provider>,
      );

      expect(html).toContain(`data-active-module-id="${activeModuleId}"`);
      expect(html).toContain("3D");
      expect(html).toContain("Live Charts");
      expect(html).toContain("Plots");
      expect(html.match(/Loading/g)).toHaveLength(1);
    }
  });

  it("mounts the companion surface once beside the active one with percentage panel bounds", () => {
    const kernel = makeKernel();
    kernel.modules.register(makeManifest("viewport-3d-test", "3D"));
    kernel.modules.register(makeManifest("analysis-plots-test", "Plots"));
    kernel.layout.setActiveViewportMainModule("analysis-plots-test");
    kernel.layout.setViewportCompanion({
      moduleId: "viewport-3d-test",
      placement: "beside",
    });

    const html = renderToStaticMarkup(
      <KernelContext.Provider value={kernel}>
        <ViewportTabHost />
      </KernelContext.Provider>,
    );

    expect(html).toContain('data-active-module-id="analysis-plots-test"');
    expect(html).toContain('data-companion-module-id="viewport-3d-test"');
    expect(html).toContain('data-companion="true"');
    expect(html).toContain('aria-label="Close 3D split view"');
    // react-resizable-panels v4 uses string percentages ("25%", "50%"), not bare pixel numbers.
    expect(html).toContain('id="viewport-main:slot-0"');
    expect(html).toContain('data-min-size="25%"');
    expect(html).toContain('id="viewport-main:slot-1"');
    expect(html).toContain('data-default-size="50%"');
    // Sentence-case context menu labels.
    expect(html).toContain("Open in split right");
    expect(html).toContain("Open in split down");
    expect(html).toContain("Close split");
  });

  it("omits split controls and context menus in savedOnly mode", () => {
    const kernel = makeKernel();
    kernel.modules.register(SPY_MODULES["viewport-3d"]);
    kernel.modules.register(SPY_MODULES["field-map"]);
    kernel.layout.setActiveViewportMainModule("viewport-3d");

    const html = renderToStaticMarkup(
      <KernelContext.Provider value={kernel}>
        <ViewportTabHost savedOnly />
      </KernelContext.Provider>,
    );

    expect(html).not.toContain("data-context-menu-content");
    expect(html).not.toContain("Split view controls");
  });

  it("falls back to the first registered center surface when persisted active id is stale", () => {
    const modules = [
      makeManifest("viewport-3d-test", "3D"),
      makeManifest("analysis-plots-test", "Plots"),
    ];

    expect(
      __viewportTabHostTestUtils.selectActiveViewportModule(modules, "deleted")
        ?.id,
    ).toBe("viewport-3d-test");
  });

  it("toggling split beside, below, swap, and closing split keeps primary viewport-3d mountCount === 1", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeSpyKernel();

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ViewportTabHost />
          </KernelContext.Provider>,
        );
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(spyMountCounts["viewport-3d"]).toBe(1);
      const group = findElement(
        container,
        (el) => el.getAttribute("data-panel-group") === "true",
        "resizable panel group",
      );
      expect(group.getAttribute("data-panel-count")).toBe("1");

      // Open Split Right (beside)
      const splitRightBtn = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Split right",
        "Split right button",
      );
      await act(async () => {
        splitRightBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(spyMountCounts["viewport-3d"]).toBe(1);
      expect(spyMountCounts["script-editor"]).toBe(1);
      expect(group.getAttribute("data-panel-count")).toBe("2");
      expect(group.getAttribute("data-direction")).toBe("horizontal");
      expect(group.getAttribute("data-placement")).toBe("beside");

      // Switch to Split Down (below)
      const splitDownBtn = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Split down",
        "Split down button",
      );
      await act(async () => {
        splitDownBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      expect(spyMountCounts["viewport-3d"]).toBe(1);
      expect(spyMountCounts["script-editor"]).toBe(1);
      expect(group.getAttribute("data-direction")).toBe("vertical");
      expect(group.getAttribute("data-placement")).toBe("below");

      // Swap sides: BOTH modules preserve mountCount === 1 and move between slot 0 & slot 1.
      const swapBtn = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Swap split panes",
        "Swap split panes button",
      );
      await act(async () => {
        swapBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      expect(spyMountCounts["viewport-3d"]).toBe(1);
      expect(spyMountCounts["script-editor"]).toBe(1);
      expect(group.getAttribute("data-reversed")).toBe("true");
      const slot0AfterSwap = findElement(
        container,
        (el) => el.getAttribute("data-slot-index") === "0",
        "slot 0 pane after swap",
      );
      const slot1AfterSwap = findElement(
        container,
        (el) => el.getAttribute("data-slot-index") === "1",
        "slot 1 pane after swap",
      );
      expect(slot0AfterSwap.getAttribute("data-slot-module-id")).toBe(
        "script-editor",
      );
      expect(slot1AfterSwap.getAttribute("data-slot-module-id")).toBe(
        "viewport-3d",
      );

      // Close split back to single view
      const singleBtn = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Single view",
        "Single view button",
      );
      await act(async () => {
        singleBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      expect(spyMountCounts["viewport-3d"]).toBe(1);
      expect(group.getAttribute("data-panel-count")).toBe("1");
      expect(group.getAttribute("data-split")).toBeNull();
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("closing primary pane in Script | 3D promotes 3D into slot 0 without remounting WebGL", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeSpyKernel();
    kernel.layout.setActiveViewportMainModule("script-editor");
    kernel.layout.openCenterSplit("beside", "viewport-3d");

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ViewportTabHost />
          </KernelContext.Provider>,
        );
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(spyMountCounts["script-editor"]).toBe(1);
      expect(spyMountCounts["viewport-3d"]).toBe(1);

      const slot0BodyBefore = findElement(
        container,
        (el) => el.getAttribute("data-slot-body") === "0",
        "slot 0 body before close",
      );
      const slot1BodyBefore = findElement(
        container,
        (el) => el.getAttribute("data-slot-body") === "1",
        "slot 1 body before close",
      );
      expect(
        findElement(
          slot0BodyBefore,
          (el) => el.getAttribute("data-spy-surface") === "script-editor",
          "script surface in slot 0",
        ),
      ).toBeTruthy();
      expect(
        findElement(
          slot1BodyBefore,
          (el) => el.getAttribute("data-spy-surface") === "viewport-3d",
          "3D surface in slot 1",
        ),
      ).toBeTruthy();

      // Close primary (Script) pane: 3D moves to slot 0 with mountCount === 1.
      const closePrimaryBtn = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Close Script pane",
        "Close Script pane button",
      );
      await act(async () => {
        closePrimaryBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(kernel.layout.get().activeViewportMainModuleId).toBe("viewport-3d");
      expect(kernel.layout.get().viewportCompanion).toBeNull();
      expect(spyMountCounts["viewport-3d"]).toBe(1);

      const slot0BodyAfter = findElement(
        container,
        (el) => el.getAttribute("data-slot-body") === "0",
        "slot 0 body after close",
      );
      expect(
        findElement(
          slot0BodyAfter,
          (el) => el.getAttribute("data-spy-surface") === "viewport-3d",
          "3D surface promoted to slot 0",
        ),
      ).toBeTruthy();
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("Alt+Click on an inactive Live center tab opens it directly as split companion without unmounting primary", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeSpyKernel();

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ViewportTabHost />
          </KernelContext.Provider>,
        );
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(spyMountCounts["viewport-3d"]).toBe(1);

      // Alt+Click on active tab never duplicates primary
      const activeTab = findElement(
        container,
        (el) =>
          el.getAttribute("role") === "tab" &&
          el.getAttribute("aria-label") === "3D View",
        "3D View tab",
      );
      const altClickActive = Object.assign(
        new TestEvent("click", { bubbles: true }),
        { altKey: true, button: 0 },
      );
      await act(async () => {
        activeTab.dispatchEvent(altClickActive);
      });
      expect(kernel.layout.get().viewportCompanion ?? null).toBeNull();

      // Alt+Click on inactive Script tab opens it directly as split companion
      const scriptTab = findElement(
        container,
        (el) =>
          el.getAttribute("role") === "tab" &&
          el.getAttribute("aria-label") === "Script",
        "Script tab",
      );
      const altClickScript = Object.assign(
        new TestEvent("click", { bubbles: true }),
        { altKey: true, button: 0 },
      );
      await act(async () => {
        scriptTab.dispatchEvent(altClickScript);
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(kernel.layout.get().activeViewportMainModuleId).toBe(
        "viewport-3d",
      );
      expect(kernel.layout.get().viewportCompanion).toEqual({
        moduleId: "script-editor",
        placement: "beside",
      });
      expect(spyMountCounts["viewport-3d"]).toBe(1);
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("swap reorders visual slots natively without CSS row-reverse/column-reverse while keeping both surfaces mounted", async () => {
    const css = readFileSync(
      new URL("../../design/styles/viewport-tabs.css", import.meta.url),
      "utf8",
    );
    expect(css).not.toContain("row-reverse");
    expect(css).not.toContain("column-reverse");
    expect(css).toContain("pointer-events: auto");

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeSpyKernel();
    kernel.layout.openCenterSplit("beside", "script-editor");

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ViewportTabHost />
          </KernelContext.Provider>,
        );
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(spyMountCounts["viewport-3d"]).toBe(1);
      expect(spyMountCounts["script-editor"]).toBe(1);

      const slot0Body = findElement(
        container,
        (el) => el.getAttribute("data-slot-body") === "0",
        "slot 0 body",
      );
      const slot1Body = findElement(
        container,
        (el) => el.getAttribute("data-slot-body") === "1",
        "slot 1 body",
      );
      expect(
        findElement(
          slot0Body,
          (el) => el.getAttribute("data-spy-surface") === "viewport-3d",
          "3D surface initially in slot 0",
        ),
      ).toBeTruthy();
      expect(
        findElement(
          slot1Body,
          (el) => el.getAttribute("data-spy-surface") === "script-editor",
          "Script surface initially in slot 1",
        ),
      ).toBeTruthy();

      // Swap panes: slot 0 receives Script, slot 1 receives 3D, zero remounts.
      await act(async () => {
        kernel.layout.swapViewportSplit();
      });

      const group = findElement(
        container,
        (el) => el.getAttribute("data-panel-group") === "true",
        "swapped resizable panel group",
      );
      const handle = findElement(
        container,
        (el) => el.getAttribute("data-testid") === "resize-handle",
        "resize handle",
      );

      expect(group.getAttribute("data-reversed")).toBe("true");
      expect(group.getAttribute("data-placement")).toBe("beside");
      expect(handle.getAttribute("role")).toBe("separator");
      expect(handle.getAttribute("aria-hidden")).toBeNull();
      expect(handle.getAttribute("disabled")).toBeNull();
      expect(spyMountCounts["viewport-3d"]).toBe(1);
      expect(spyMountCounts["script-editor"]).toBe(1);
      expect(
        findElement(
          slot0Body,
          (el) => el.getAttribute("data-spy-surface") === "script-editor",
          "Script surface swapped into slot 0",
        ),
      ).toBeTruthy();
      expect(
        findElement(
          slot1Body,
          (el) => el.getAttribute("data-spy-surface") === "viewport-3d",
          "3D surface swapped into slot 1",
        ),
      ).toBeTruthy();
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("pane header selector and keyboard focus updates focusedCenterPane cleanly without remount", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeSpyKernel();
    kernel.layout.openCenterSplit("beside", "script-editor");

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ViewportTabHost />
          </KernelContext.Provider>,
        );
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(spyMountCounts["viewport-3d"]).toBe(1);

      const primaryPane = findElement(
        container,
        (el) => el.getAttribute("data-pane") === "primary",
        "primary pane",
      );
      const companionPane = findElement(
        container,
        (el) => el.getAttribute("data-pane") === "companion",
        "companion pane",
      );
      expect(primaryPane.getAttribute("data-pane-focused")).toBe("true");
      expect(companionPane.getAttribute("data-pane-focused")).toBeNull();

      // Keyboard Tab focus inside companion pane updates focusedCenterPane via onFocusCapture.
      const companionFocusTarget = findElement(
        container,
        (el) => el.getAttribute("data-spy-focus") === "script-editor",
        "companion focus target button",
      );
      await act(async () => {
        companionFocusTarget.dispatchEvent(
          new TestEvent("focusin", { bubbles: true }),
        );
      });

      expect(kernel.layout.get().focusedCenterPane).toBe("companion");
      expect(companionPane.getAttribute("data-pane-focused")).toBe("true");
      expect(primaryPane.getAttribute("data-pane-focused")).toBeNull();

      // Keyboard Tab focus back into primary pane header restores focusedCenterPane to primary.
      const primarySwitcher = findElement(
        container,
        (el) => el.getAttribute("data-pane-switcher") === "primary",
        "primary pane switcher button",
      );
      await act(async () => {
        primarySwitcher.dispatchEvent(
          new TestEvent("focusin", { bubbles: true }),
        );
      });
      expect(kernel.layout.get().focusedCenterPane).toBe("primary");

      // Focusing the companion pane header via pointer interaction updates focusedCenterPane.
      const companionHeader = findElement(
        container,
        (el) => el.getAttribute("data-pane-header") === "companion",
        "companion pane header",
      );
      await act(async () => {
        companionHeader.dispatchEvent(
          new TestEvent("pointerdown", { bubbles: true }),
        );
      });
      expect(kernel.layout.get().focusedCenterPane).toBe("companion");

      // Selecting Live Charts from companion pane header updates only companion.
      const liveChartsOption = findElement(
        companionHeader,
        (el) => el.getAttribute("data-pane-option") === "live-charts",
        "Live Charts pane option",
      );
      await act(async () => {
        liveChartsOption.dispatchEvent(
          new TestEvent("click", { bubbles: true }),
        );
      });

      expect(kernel.layout.get().activeViewportMainModuleId).toBe(
        "viewport-3d",
      );
      expect(kernel.layout.get().viewportCompanion).toEqual({
        moduleId: "live-charts",
        placement: "beside",
      });
      expect(spyMountCounts["viewport-3d"]).toBe(1);

      // Selecting the existing primary from companion header swaps via reversed without remount.
      const primaryOption = findElement(
        companionHeader,
        (el) => el.getAttribute("data-pane-option") === "viewport-3d",
        "3D Viewport pane option",
      );
      await act(async () => {
        primaryOption.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      expect(kernel.layout.get().activeViewportMainModuleId).toBe(
        "viewport-3d",
      );
      expect(kernel.layout.get().viewportCompanion).toEqual({
        moduleId: "live-charts",
        placement: "beside",
        reversed: true,
      });
      expect(kernel.layout.get().focusedCenterPane).toBe("primary");
      expect(spyMountCounts["viewport-3d"]).toBe(1);
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("hides clipped tabs via ResizeObserver rect checks and exposes them in the overflow menu", async () => {
    const css = readFileSync(
      new URL("../../design/styles/viewport-tabs.css", import.meta.url),
      "utf8",
    );
    expect(css).toContain("@container workspace-topbar (max-width: 780px)");

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeSpyKernel();

    const resizeCallbacks: Array<() => void> = [];
    class FakeResizeObserver {
      constructor(cb: () => void) {
        resizeCallbacks.push(cb);
      }
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    }
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);

    let tabListRight = 500;
    const rectFor = (left: number, right: number) => ({
      left,
      right,
      top: 0,
      bottom: 32,
      width: Math.max(0, right - left),
      height: 32,
    });

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ViewportTabHost />
          </KernelContext.Provider>,
        );
      });
      await act(async () => {
        await Promise.resolve();
      });

      const tabList = findElement(
        container,
        (el) => el.getAttribute("role") === "tablist",
        "viewport tablist",
      ) as unknown as {
        querySelectorAll?: (selector: string) => unknown[];
        getBoundingClientRect?: () => ReturnType<typeof rectFor>;
      };
      const tabs = [
        "viewport-3d",
        "field-map",
        "live-charts",
        "analysis-plots",
        "script-editor",
      ].map((id, idx) => {
        const el = findElement(
          container,
          (node) => node.getAttribute("data-viewport-tab-id") === id,
          `${id} tab trigger`,
        ) as unknown as {
          getAttribute: (name: string) => string | null;
          getBoundingClientRect?: () => ReturnType<typeof rectFor>;
        };
        el.getBoundingClientRect = () => rectFor(idx * 80, (idx + 1) * 80);
        return el;
      });
      tabList.querySelectorAll = () => tabs;
      tabList.getBoundingClientRect = () => rectFor(0, tabListRight);

      // Re-run effect via layout split change so ResizeObserver attaches to the measured tablist.
      await act(async () => {
        kernel.layout.openCenterSplit("beside", "script-editor");
      });

      // All 5 tabs fit within 500px (rightmost = 400 <= 500).
      expect(tabs[4]?.getAttribute("data-overflowed")).toBeNull();

      // Shrink tablist to 350px so Script (320..400) clips past rootRect.right + 1.
      tabListRight = 350;
      await act(async () => {
        for (const cb of resizeCallbacks) cb();
      });

      expect(tabs[4]?.getAttribute("data-overflowed")).toBe("true");
      expect(tabs[0]?.getAttribute("data-overflowed")).toBeNull();
      const overflowBtn = findElement(
        container,
        (el) => el.getAttribute("data-viewport-overflow-menu") === "true",
        "viewport overflow menu trigger",
      );
      expect(overflowBtn).toBeTruthy();
    } finally {
      vi.unstubAllGlobals();
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });
});

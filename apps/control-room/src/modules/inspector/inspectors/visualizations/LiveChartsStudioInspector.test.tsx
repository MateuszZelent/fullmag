import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import { readWorkspaceLocation } from "@/kernel/layout/workspaceLocation";
import { LayoutController } from "@/kernel/layout/LayoutController";
import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
  type TestElement,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { ModuleRegistry } from "@/kernel/module/ModuleRegistry";
import { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import { SelectionController } from "@/kernel/selection/SelectionController";
import type { KernelApi } from "@/kernel/types";
import {
  liveChartsWorkspaceStore,
  resetLiveChartsWorkspaceForTests,
} from "@/kernel/workspace/liveChartsWorkspace";
import {
  getPaneUiState,
  liveChartsUiStore,
  type LiveChartsPublishedSnapshot,
} from "@/modules/live-charts/public";

vi.mock("@radix-ui/react-tooltip", () => ({
  Provider: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

vi.mock("@radix-ui/react-popover", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Anchor: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("@radix-ui/react-dropdown-menu", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Sub: ({ children }: { children?: ReactNode }) => <>{children}</>,
  SubTrigger: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  SubContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({
    children,
    disabled,
    onSelect,
  }: {
    children?: ReactNode;
    disabled?: boolean;
    onSelect?: (event: Event) => void;
  }) => (
    <button
      disabled={disabled}
      role="menuitem"
      type="button"
      onClick={() => onSelect?.(new Event("select"))}
    >
      {children}
    </button>
  ),
  CheckboxItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
  RadioGroup: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

vi.mock("@radix-ui/react-context-menu", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Sub: ({ children }: { children?: ReactNode }) => <>{children}</>,
  SubTrigger: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  SubContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Content: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Item: ({ children }: { children?: ReactNode }) => <>{children}</>,
  CheckboxItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioGroup: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Separator: () => null,
}));

vi.mock("@radix-ui/react-dialog", () => ({
  Root: ({ children, open }: { children?: ReactNode; open?: boolean }) =>
    open ? <div>{children}</div> : null,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Overlay: () => <div />,
  Content: ({ children, role = "dialog" }: { children?: ReactNode; role?: string }) => (
    <div role={role}>{children}</div>
  ),
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

vi.mock("@/kernel/resources/useSessionStatus", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/kernel/resources/useSessionStatus")>()),
  useSessionResourceIdentity: () => ({
    requestScopeEpoch: "api:1",
    sessionEpoch: "1",
    sessionId: "session-a",
  }),
}));

vi.mock("@radix-ui/react-tabs", async () => {
  const React = await import("react");
  const TabsCtx = React.createContext<{ value?: string; onValueChange?: (next: string) => void }>({});
  return {
    Root: ({
      children,
      value,
      onValueChange,
    }: {
      children?: ReactNode;
      value?: string;
      onValueChange?: (next: string) => void;
    }) => (
      <TabsCtx.Provider value={{ value, onValueChange }}>
        <div>{children}</div>
      </TabsCtx.Provider>
    ),
    List: ({ children }: { children?: ReactNode }) => <div role="tablist">{children}</div>,
    Trigger: ({ children, value }: { children?: ReactNode; value: string }) => {
      const ctx = React.useContext(TabsCtx);
      return (
        <button
          aria-selected={ctx.value === value}
          role="tab"
          type="button"
          onClick={() => ctx.onValueChange?.(value)}
        >
          {children}
        </button>
      );
    },
    Content: ({
      children,
      value,
      hidden,
      inert,
    }: {
      children?: ReactNode;
      value: string;
      hidden?: boolean;
      inert?: boolean;
    }) => {
      const ctx = React.useContext(TabsCtx);
      const active = ctx.value === value;
      return (
        <div
          data-state={active ? "active" : "inactive"}
          data-tab-value={value}
          hidden={hidden ?? !active}
          inert={inert}
          role="tabpanel"
        >
          {children}
        </div>
      );
    },
  };
});

vi.mock("@radix-ui/react-collapsible", async () => {
  const React = await import("react");
  const Ctx = React.createContext<{ open?: boolean; onOpenChange?: (next: boolean) => void }>({});
  return {
    Root: ({
      children,
      open = true,
      onOpenChange,
      ...rest
    }: {
      children?: ReactNode;
      open?: boolean;
      onOpenChange?: (next: boolean) => void;
    }) => (
      <Ctx.Provider value={{ open, onOpenChange }}>
        <div data-open={String(open)} {...rest}>
          {children}
        </div>
      </Ctx.Provider>
    ),
    Trigger: ({ children, ...rest }: { children?: ReactNode }) => {
      const ctx = React.useContext(Ctx);
      return (
        <button type="button" onClick={() => ctx.onOpenChange?.(!ctx.open)} {...rest}>
          {children}
        </button>
      );
    },
    Content: ({ children }: { children?: ReactNode }) => {
      const ctx = React.useContext(Ctx);
      return ctx.open ? <div>{children}</div> : null;
    },
  };
});

vi.mock("@radix-ui/react-select", async () => {
  const React = await import("react");
  const Ctx = React.createContext<{ value?: string; onValueChange?: (next: string) => void }>({});
  return {
    Root: ({
      children,
      value,
      onValueChange,
    }: {
      children?: ReactNode;
      value?: string;
      onValueChange?: (next: string) => void;
    }) => (
      <Ctx.Provider value={{ value, onValueChange }}>
        <div>{children}</div>
      </Ctx.Provider>
    ),
    Group: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    Value: ({ placeholder }: { placeholder?: string }) => {
      const ctx = React.useContext(Ctx);
      return <span>{ctx.value || placeholder || ""}</span>;
    },
    Trigger: ({ children, ...rest }: { children?: ReactNode }) => (
      <button type="button" {...rest}>
        {children}
      </button>
    ),
    Icon: ({ children }: { children?: ReactNode }) => <>{children}</>,
    Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
    Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    Viewport: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    Item: ({
      children,
      value,
      disabled,
    }: {
      children?: ReactNode;
      value: string;
      disabled?: boolean;
    }) => {
      const ctx = React.useContext(Ctx);
      return (
        <button
          aria-selected={ctx.value === value}
          data-select-option={value}
          disabled={disabled}
          role="option"
          type="button"
          onClick={() => ctx.onValueChange?.(value)}
        >
          {children}
        </button>
      );
    },
    ItemText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
    ItemIndicator: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
    ScrollUpButton: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    ScrollDownButton: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    Separator: () => <hr />,
  };
});

vi.mock("@radix-ui/react-switch", () => ({
  Root: ({
    checked,
    onCheckedChange,
    id,
    "aria-label": ariaLabel,
    "aria-labelledby": ariaLabelledBy,
    disabled,
  }: {
    checked?: boolean;
    onCheckedChange?: (next: boolean) => void;
    id?: string;
    "aria-label"?: string;
    "aria-labelledby"?: string;
    disabled?: boolean;
  }) => (
    <button
      aria-checked={Boolean(checked)}
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      disabled={disabled}
      id={id}
      role="switch"
      type="button"
      onClick={() => onCheckedChange?.(!checked)}
    />
  ),
  Thumb: () => <span />,
}));

vi.mock("@radix-ui/react-radio-group", async () => {
  const React = await import("react");
  const Ctx = React.createContext<{ value?: string; onValueChange?: (next: string) => void }>({});
  return {
    Root: ({
      children,
      value,
      onValueChange,
      ...rest
    }: {
      children?: ReactNode;
      value?: string;
      onValueChange?: (next: string) => void;
    }) => (
      <Ctx.Provider value={{ value, onValueChange }}>
        <div role="radiogroup" {...rest}>
          {children}
        </div>
      </Ctx.Provider>
    ),
    Item: ({
      children,
      value,
      disabled,
      ...rest
    }: {
      children?: ReactNode;
      value: string;
      disabled?: boolean;
    }) => {
      const ctx = React.useContext(Ctx);
      return (
        <button
          aria-checked={ctx.value === value}
          data-value={value}
          disabled={disabled}
          role="radio"
          type="button"
          onClick={() => ctx.onValueChange?.(value)}
          {...rest}
        >
          {children}
        </button>
      );
    },
  };
});

vi.mock("@radix-ui/react-slider", () => ({
  Root: ({
    value,
    onValueChange,
    "aria-label": ariaLabel,
  }: {
    value?: number[];
    onValueChange?: (next: number[]) => void;
    "aria-label"?: string;
  }) => (
    <input
      aria-label={ariaLabel}
      type="range"
      value={value?.[0] ?? 0}
      onChange={(e) => onValueChange?.([Number(e.currentTarget.value)])}
    />
  ),
  Track: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Range: () => <div />,
  Thumb: () => <div />,
}));

import { InspectorContexts } from "../../InspectorContexts";
import InspectorModule from "../../InspectorModule";
import { LiveChartsStudioInspector } from "./LiveChartsStudioInspector";

function createSamplePublished(
  overrides: Partial<LiveChartsPublishedSnapshot> = {},
): LiveChartsPublishedSnapshot {
  return {
    mounted: true,
    descriptorId: "magnetization",
    xAxisId: "t",
    isFollowing: true,
    pausedNewCount: 0,
    items: [
      {
        id: "data.table:default:t:mz",
        columnKey: "mz",
        label: "Magnetization z",
        latestValue: "-0.84",
        unit: "1",
        colorIndex: 0,
        colorName: "blue",
        group: "Magnetization",
        paneKey: "mag",
      },
      {
        id: "data.table:default:t:mx",
        columnKey: "mx",
        label: "Magnetization x",
        latestValue: "0.18",
        unit: "1",
        colorIndex: 5,
        colorName: "peach",
        group: "Magnetization",
        paneKey: "mag",
      },
      {
        id: "data.table:default:t:e_total",
        columnKey: "e_total",
        label: "Total energy",
        latestValue: "-14.2",
        unit: "J",
        colorIndex: 0,
        colorName: "blue",
        group: "Energies",
        paneKey: "energy",
      },
    ],
    selectedSeriesIds: ["data.table:default:t:mz", "data.table:default:t:mx"],
    stages: [],
    onSeriesChange: vi.fn(),
    onResetSeries: vi.fn(),
    onSelectStageRange: vi.fn(),
    onResetStageRange: vi.fn(),
    totalRows: 14820,
    tableId: "default",
    tableRevision: 412,
    decimation: "minmax_lttb",
    tMaxSI: 10e-9,
    sparklinesBySeriesId: {
      "data.table:default:t:mz": [1.0, 0.8, 0.4, 0.0, -0.5, -0.9],
      "data.table:default:t:mx": [0.0, 0.2, 0.5, 0.3, 0.1, 0.0],
    },
    recentRows: [
      {
        step: 14820,
        tSI: 10e-9,
        values: { "data.table:default:t:mz": -0.9, "data.table:default:t:mx": 0.0 },
      },
    ],
    xAxisOptions: [
      { id: "t", label: "Time (s)" },
      { id: "step", label: "Step" },
    ],
    rangeMode: "follow",
    onXAxisChange: vi.fn(),
    onRangeChange: vi.fn(),
    onExport: vi.fn(),
    onFit: vi.fn(),
    onToggleFollow: vi.fn(),
    onSendWindowToFft: vi.fn(),
    ...overrides,
  };
}

function makeKernel(activeViewportId: string): KernelApi {
  const bus = new EventBus<KernelEventMap>();
  const layout = new LayoutController(bus);
  layout.setActiveViewportMainModule(activeViewportId);
  return {
    authoringHistory: {
      getGeneration: () => 1,
      record: vi.fn(),
      subscribe: () => () => undefined,
    },
    bus,
    commands: new CommandRegistry(),
    layout,
    modules: new ModuleRegistry(),
    pendingForms: {
      register: vi.fn(),
      unregister: vi.fn(),
      update: vi.fn(() => true),
    },
    resources: new ResourceInvalidationController(bus),
    selection: new SelectionController(bus),
  } as unknown as KernelApi;
}

type TestInputCompat = TestElement & {
  _valueTracker?: { setValue: (value: string) => void };
  _onPropertyChange?: (event: { propertyName: string; target: TestElement; srcElement: TestElement }) => void;
  attachEvent?: (name: string, listener: (event: { propertyName: string; target: TestElement; srcElement: TestElement }) => void) => void;
  detachEvent?: () => void;
};

function setInputText(input: TestElement, value: string): void {
  const compat = input as TestInputCompat;
  if (!compat.attachEvent) {
    compat.attachEvent = (_name, listener) => {
      compat._onPropertyChange = listener;
    };
    compat.detachEvent = () => {
      compat._onPropertyChange = undefined;
    };
  }
  input.focus();
  input.dispatchEvent(new TestEvent("focusin", { bubbles: true }));
  const previous = input.value;
  input.value = value;
  compat._valueTracker?.setValue(previous);
  if (compat._onPropertyChange) {
    compat._onPropertyChange({ propertyName: "value", target: input, srcElement: input });
    return;
  }
  input.dispatchEvent(new TestEvent("input", { bubbles: true }));
  input.dispatchEvent(new TestEvent("change", { bubbles: true }));
}

describe("LiveChartsStudioInspector & InspectorContexts integration", () => {
  beforeEach(() => {
    liveChartsUiStore.reset();
    resetLiveChartsWorkspaceForTests();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    liveChartsUiStore.reset();
    resetLiveChartsWorkspaceForTests();
  });

  it("keeps SelectionInspectorOutlet mounted with hidden + inert while live-chart-tool is active", () => {
    const html = renderToStaticMarkup(
      <InspectorContexts
        context="live-chart-tool"
        dirtyFieldCount={3}
        liveChartToolPanel={<div data-testid="lc-panel">Studio Panel</div>}
        view={null}
        onContextChange={() => undefined}
      >
        <input defaultValue="Unsaved material edit" />
      </InspectorContexts>,
    );
    expect(html).toContain('value="Unsaved material edit"');
    expect(html).toContain("Studio Panel");
    expect(html).toContain("3 unapplied changes");
    expect(html).toMatch(/data-tab-value="selection"[^>]*hidden=""[^>]*inert=""/);
    expect(html).toMatch(/data-tab-value="live-chart-tool"[^>]*>[\s\S]*Studio Panel/);
  });

  it("mounts LiveChartsStudioInspector inside InspectorModule when live-charts viewport is active and exits cleanly on dirty click", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    liveChartsUiStore.publishSnapshot(createSamplePublished());
    liveChartsUiStore.setRightTool("inspector");

    const kernel = makeKernel("live-charts");
    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <InspectorModule />
          </KernelContext.Provider>,
        );
      });
      const outlet = findElement(
        container,
        (el) => el.getAttribute("data-live-charts-right-tool") === "inspector",
      );
      expect(outlet).not.toBeNull();
      expect(container.textContent).toContain("Live Chart Pane");
      expect(container.textContent).toContain("pane:mag");

      const nav = workspaceNavigation(kernel);
      const target = readWorkspaceLocation("/session/A~disk/live-charts",
        "?right=live-chart-tool&tool=inspector&chartTab=python");
      await act(async () => {
        nav.restore("A", target);
        nav.finishExplorer(nav.getSnapshot().restore!.id, target.explorer);
      });
      expect(container.textContent).toContain("pane_settings = {");
      const series = findElement(container,
        (el) => el.getAttribute("role") === "tab" && Boolean(el.textContent?.includes("Series")),
        "Series tab in the linked Live Charts inspector");
      await act(async () => { series.click(); });
      expect(nav.getSnapshot().panels.chartInspector?.tab).toBe("series");
      expect(nav.getSnapshot().inspector.tab).toBeNull();

      await act(async () => {
        liveChartsUiStore.setRightToolActive(false);
      });
      const lcTab = findElement(
        container,
        (el) => el.getAttribute("data-tab-value") === "live-chart-tool",
      );
      expect(lcTab?.getAttribute("data-state")).toBe("inactive");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("renders Mode A InspectorTemplate with all 8 slots, Axes/Series/Analyze/Python tabs, and live store mutations", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const onFit = vi.fn();
    const onRangeChange = vi.fn();
    const onXAxisChange = vi.fn();
    liveChartsUiStore.publishSnapshot(createSamplePublished({ onFit, onRangeChange, onXAxisChange }));
    liveChartsUiStore.setRightTool("inspector");

    try {
      await act(async () => {
        root.render(<LiveChartsStudioInspector />);
      });

      // Slot 1, 2, 3: Header, Identity, 4 Key Facts
      expect(container.textContent).toContain("Live Charts");
      expect(container.textContent).toContain("Live Chart Pane");
      expect(container.textContent).toContain("pane:mag");
      expect(container.textContent).toContain("Live");
      expect(container.textContent).toContain("14.8k");
      expect(container.textContent).toContain("Linear");

      // Fit view button invokes published.onFit
      const fitBtn = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Fit view to selection",
      );
      expect(fitBtn).not.toBeNull();
      await act(async () => {
        fitBtn!.click();
      });
      expect(onFit).toHaveBeenCalledOnce();

      // Inline rename updates pane title
      const renameInput = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Name",
      );
      expect(renameInput).not.toBeNull();
      await act(async () => {
        setInputText(renameInput!, "FreeLayer Magnetization");
      });
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").title).toBe(
        "FreeLayer Magnetization",
      );

      // Axes tab: switch X coordinate t -> step calls onXAxisChange, then X-Y
      const stepRadio = findElement(
        container,
        (el) => el.getAttribute("role") === "radio" && el.getAttribute("data-value") === "step",
      );
      await act(async () => {
        stepRadio!.click();
      });
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").xAxisMode).toBe("step");
      expect(onXAxisChange).toHaveBeenCalledWith("step");

      const xyRadio = findElement(
        container,
        (el) => el.getAttribute("role") === "radio" && el.getAttribute("data-value") === "param",
      );
      await act(async () => {
        xyRadio!.click();
      });
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").xAxisMode).toBe("param");
      expect(container.textContent).toContain("Parametric X channel");

      const switches = findElements(container, (el) => el.getAttribute("role") === "switch");
      // Toggle Twin X and Twin Y
      await act(async () => {
        switches[0]?.click();
        switches[1]?.click();
      });
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").twinX).toBe(true);
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").twinY).toBe(true);
      expect(container.textContent).toContain("Y1+Y2");
      expect(container.textContent).toContain("X1+X2");

      // ±1 Lock writes [-1.08, 1.08] for pane-header parity, and Manual shows scrubbable min/max inputs
      const lock1Radio = findElement(
        container,
        (el) => el.getAttribute("role") === "radio" && el.getAttribute("data-value") === "lock1",
      );
      await act(async () => {
        lock1Radio!.click();
      });
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").y1Domain).toEqual([-1.08, 1.08]);

      const manualRadio = findElement(
        container,
        (el) => el.getAttribute("role") === "radio" && el.getAttribute("data-value") === "manual",
      );
      await act(async () => {
        manualRadio!.click();
      });
      const scrubSymbols = findElements(
        container,
        (el) => el.getAttribute("data-scrubbable") === "true",
      );
      expect(scrubSymbols.length).toBeGreaterThanOrEqual(2);

      // Sample window calls published.onRangeChange
      const tailRowsOpt = findElement(
        container,
        (el) => el.getAttribute("data-select-option") === "tailRows",
      );
      await act(async () => {
        tailRowsOpt!.click();
      });
      expect(onRangeChange).toHaveBeenCalledWith({ mode: "tailRows", rows: 120 });

      // Switch to Series tab: cycle swatch color & toggle Y2 axis
      const seriesTab = findElement(
        container,
        (el) => el.getAttribute("role") === "tab" && Boolean(el.textContent?.includes("Series")),
      );
      await act(async () => {
        seriesTab!.click();
      });
      const cycleBtn = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Cycle color for Magnetization z",
      );
      expect(cycleBtn).not.toBeNull();
      await act(async () => {
        cycleBtn!.click();
      });
      expect(
        getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").seriesStyles?.mz?.colorName,
      ).toBe("teal");

      const removeBtn = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Remove Magnetization z",
      );
      expect(removeBtn).not.toBeNull();
      const removeIcon = findElement(
        removeBtn!,
        (el) => el.getAttribute("data-icon") === "",
      );
      expect(removeIcon).not.toBeNull();

      const axisToggleBtn = findElement(
        container,
        (el) => Boolean(el.getAttribute("aria-label")?.includes("Assign Magnetization z")),
      );
      expect(axisToggleBtn).not.toBeNull();
      await act(async () => {
        axisToggleBtn!.click();
      });
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").rightSeriesIds).toContain("mz");

      // Switch to Analyze tab: toggle Baseline Δ and EMA 15
      const analyzeTab = findElement(
        container,
        (el) => el.getAttribute("role") === "tab" && Boolean(el.textContent?.includes("Analyze")),
      );
      await act(async () => {
        analyzeTab!.click();
      });
      const analyzeSwitches = findElements(container, (el) => el.getAttribute("role") === "switch");
      await act(async () => {
        analyzeSwitches[0]?.click(); // baselineDelta
      });
      const ema15 = findElement(
        container,
        (el) => el.getAttribute("role") === "radio" && el.getAttribute("data-value") === "15",
      );
      await act(async () => {
        ema15!.click();
      });
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").transforms?.baselineDelta).toBe(true);
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").transforms?.emaWindow).toBe(15);

      // The Python tab copies standalone display settings.
      const pythonTab = findElement(
        container,
        (el) => el.getAttribute("role") === "tab" && Boolean(el.textContent?.includes("Python")),
      );
      await act(async () => {
        pythonTab!.click();
      });
      expect(container.textContent).toContain('pane_settings = {');
      expect(container.textContent).toContain('"id": "mag"');
      expect(container.textContent).toContain('"baseline_delta": True');
      expect(container.textContent).toContain('"ema_window": 15');

      // Slot 8 CommitBar: Reset display restores defaults
      const resetBtn = findElement(
        container,
        (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Reset display")),
      );
      expect(resetBtn).not.toBeNull();
      await act(async () => {
        resetBtn!.click();
      });
      const resetPane = getPaneUiState(liveChartsUiStore.getSnapshot(), "mag");
      expect(resetPane.twinY).toBe(false);
      expect(resetPane.twinX).toBe(false);
      expect(resetPane.transforms?.baselineDelta).toBe(false);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("syncs undefined xAxisMode from published.xAxisId === step and recognizes [-1.08, 1.08] as ±1 Lock", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const onXAxisChange = vi.fn();
    liveChartsUiStore.publishSnapshot(createSamplePublished({ xAxisId: "step", onXAxisChange }));
    liveChartsUiStore.updatePaneById("mag", () => ({ y1Auto: false, y1Domain: [-1.08, 1.08] }));
    liveChartsUiStore.setRightTool("inspector");

    try {
      await act(async () => {
        root.render(<LiveChartsStudioInspector />);
      });

      const stepRadio = findElement(
        container,
        (el) => el.getAttribute("role") === "radio" && el.getAttribute("data-value") === "step",
      );
      expect(stepRadio?.getAttribute("aria-checked")).toBe("true");

      const lock1Radio = findElement(
        container,
        (el) => el.getAttribute("role") === "radio" && el.getAttribute("data-value") === "lock1",
      );
      expect(lock1Radio?.getAttribute("aria-checked")).toBe("true");

      const tRadio = findElement(
        container,
        (el) => el.getAttribute("role") === "radio" && el.getAttribute("data-value") === "t",
      );
      await act(async () => {
        tRadio!.click();
      });
      expect(getPaneUiState(liveChartsUiStore.getSnapshot(), "mag").xAxisMode).toBe("t");
      expect(onXAxisChange).toHaveBeenCalledWith("t");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("omits Entries fact when totalRows is null and exposes Delete Window for custom panes", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    liveChartsUiStore.publishSnapshot(createSamplePublished({ totalRows: null }));
    const customId = liveChartsUiStore.addCustomPane(["data.table:default:t:mz"], "My Custom Plot");
    liveChartsUiStore.setRightTool("inspector");

    try {
      await act(async () => {
        root.render(<LiveChartsStudioInspector />);
      });
      expect(container.textContent).toContain(`pane:${customId}`);
      expect(container.textContent).not.toContain("Entries");
      const deleteMenuItem = findElement(
        container,
        (el) => el.getAttribute("role") === "menuitem" && Boolean(el.textContent?.includes("Delete Window")),
      );
      expect(deleteMenuItem).not.toBeNull();
      await act(async () => {
        deleteMenuItem!.click();
      });
      const confirmBtn = findElement(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.getAttribute("role") !== "menuitem" &&
          el.textContent?.trim() === "Delete Window",
      );
      expect(confirmBtn).not.toBeNull();
      await act(async () => {
        confirmBtn!.click();
      });
      expect(liveChartsUiStore.getSnapshot().customPanes[customId]).toBeUndefined();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("renders Mode B Measure panel with Point Probe, delta A/B table, and Send to FFT handoff", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const onSendWindowToFft = vi.fn();
    liveChartsUiStore.publishSnapshot(createSamplePublished({ onSendWindowToFft }));
    liveChartsUiStore.setRightTool("measure");
    liveChartsUiStore.setDeltaCursors(0.2, 0.8);
    liveChartsWorkspaceStore.setSelectedPoint({
      pointIndex: 42,
      revision: 412,
      seriesId: "data.table:default:t:mz",
      x: 3.5e-9,
      y: -0.425,
    });

    try {
      await act(async () => {
        root.render(<LiveChartsStudioInspector />);
      });
      expect(container.textContent).toContain("Measure Δ A/B & Probe");
      expect(container.textContent).toContain("Point #42");
      expect(container.textContent).toContain("3.5 ns");
      expect(container.textContent).not.toContain("8 ns");

      const deltaSwitch = findElement(
        container,
        (el) => el.getAttribute("aria-label") === "Enable synchronized delta A/B cursors",
      );
      await act(async () => {
        deltaSwitch!.click();
      });
      expect(liveChartsUiStore.getSnapshot().deltaEnabled).toBe(true);

      await act(async () => {
        liveChartsUiStore.publishPaneMeasurement({
          paneId: "mag", xAxisId: "t", xUnit: "s", a: 2e-9, b: 8e-9,
          bySeriesId: { "data.table:default:t:mz": { unit: "1", dy: -0.5, min: -0.4, max: 0.1 } },
        });
      });
      expect(container.textContent).toContain("2 ns");
      expect(container.textContent).toContain("8 ns");
      expect(container.textContent).toContain("6 ns");

      const fftBtn = findElement(
        container,
        (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Send [A, B] to FFT")),
      );
      expect(fftBtn).not.toBeNull();
      await act(async () => {
        fftBtn!.click();
      });
      expect(onSendWindowToFft).toHaveBeenCalledOnce();
      const [fromArg, toArg] = onSendWindowToFft.mock.calls[0] as [number, number];
      expect(fromArg).toBeCloseTo(2e-9, 15);
      expect(toArg).toBeCloseTo(8e-9, 15);
      await act(async () => {
        liveChartsWorkspaceStore.setSelectedPoint({
          pointIndex: 43, revision: 412, seriesId: "data.table:default:t:mz",
          x: 1.5, xUnit: "T", y: 1.2, unit: "J/s",
        });
      });
      expect(container.textContent).toContain("1.5\u2009T");
      expect(container.textContent).toContain("J/s");
      for (const [xAxisId, xUnit, a, b] of [["step", "1", 2, 8], ["t", "s", 8e-9, 2e-9]] as const) {
        await act(async () => {
          liveChartsUiStore.publishPaneMeasurement({ paneId: "mag", xAxisId, xUnit, a, b, bySeriesId: {} });
        });
        const current = findElement(container, (el) => el.tagName === "BUTTON" && el.textContent?.includes("Send [A, B] to FFT") === true, "FFT handoff");
        expect(current).not.toBeNull();
        await act(async () => { current!.click(); });
        expect(onSendWindowToFft).toHaveBeenCalledTimes(1);
      }
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("renders Mode C Export panel with CSV/TSV/PNG actions and API v2 Provenance metadata", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const onExport = vi.fn();
    liveChartsUiStore.publishSnapshot(createSamplePublished({ onExport }));
    liveChartsUiStore.setRightTool("export");

    try {
      await act(async () => {
        root.render(<LiveChartsStudioInspector />);
      });
      expect(container.textContent).toContain("Export & Provenance");
      expect(container.textContent).toContain("API v2 Provenance");
      expect(container.textContent).toContain("default");
      expect(container.textContent).toContain("14,820");
      expect(container.textContent).toContain("minmax_lttb");
      expect(container.textContent).toContain("#412");

      for (const [label, expectedFormat] of [
        ["CSV data", "csv"],
        ["TSV data", "tsv"],
        ["PNG visible charts", "png"],
      ] as const) {
        const btn = findElement(
          container,
          (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes(label)),
        );
        expect(btn).not.toBeNull();
        await act(async () => {
          btn!.click();
        });
        expect(onExport).toHaveBeenCalledWith(expectedFormat);
      }
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});

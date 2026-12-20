// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Selection } from "@/kernel/selection/selectionTypes";
import { runScopedViewTransition } from "@/shared/utils/scopedViewTransition";

import {
  SweepLoopStageInspectorPanel,
  type SweepLoopStageTestSnapshot,
} from "./SweepLoopStageSpec";
import { SweepCasePreviewTable } from "./SweepCasePreviewTable";

vi.mock("@radix-ui/react-tooltip", () => ({
  Provider: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => (
    <span data-slot="mock-tooltip-content">{children}</span>
  ),
}));

vi.mock("@radix-ui/react-hover-card", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => (
    <div data-slot="mock-hover-card">{children}</div>
  ),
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
  RadioGroup: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
}));

vi.mock("@radix-ui/react-context-menu", () => ({
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Group: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Sub: ({ children }: { children?: ReactNode }) => <>{children}</>,
  SubTrigger: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  SubContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Item: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  CheckboxItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioGroup: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  RadioItem: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ItemIndicator: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Label: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Separator: () => <hr />,
}));

vi.mock("@radix-ui/react-dialog", () => ({
  Root: ({ children, open }: { children?: ReactNode; open?: boolean }) =>
    open ? <div data-slot="mock-dialog-root">{children}</div> : null,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Overlay: () => <div data-slot="mock-dialog-overlay" />,
  Content: ({ children, role }: { children?: ReactNode; role?: string }) => (
    <div data-slot="mock-dialog-content" role={role ?? "dialog"}>
      {children}
    </div>
  ),
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

vi.mock("@radix-ui/react-tabs", async () => {
  const React = await import("react");
  const TabsCtx = React.createContext<{
    value?: string;
    onValueChange?: (next: string) => void;
  }>({});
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
    List: ({ children, ...props }: { children?: ReactNode; [key: string]: unknown }) => (
      <div role="tablist" {...props}>
        {children}
      </div>
    ),
    Trigger: ({
      children,
      value,
      ...props
    }: {
      children?: ReactNode;
      value: string;
      [key: string]: unknown;
    }) => {
      const ctx = React.useContext(TabsCtx);
      return (
        <button
          aria-selected={ctx.value === value}
          data-tab-value={value}
          role="tab"
          type="button"
          onClick={() => ctx.onValueChange?.(value)}
          {...props}
        >
          {children}
        </button>
      );
    },
    Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  };
});

const MU0 = 4 * Math.PI * 1e-7;
const apm = (mT: number) => (mT * 1e-3) / MU0;

function makeCoerciveSweepSnapshot(
  overrides: Partial<SweepLoopStageTestSnapshot> = {},
): SweepLoopStageTestSnapshot {
  const startSi = apm(300);
  const stopSi = apm(-300);
  return {
    id: "sweep_coercive_bx",
    label: "Coercive Bias Scan B_x",
    enabled: true,
    axes: [
      {
        name: "B_x",
        target_path: "interactions.zeeman.field_a_per_m[0]",
        generator: {
          kind: "linspace",
          start_si: startSi,
          stop_si: stopSi,
          count: 5,
        },
        si_unit: "A/m",
        display_unit: "mT",
        values_si: [apm(300), apm(150), 0, apm(-150), apm(-300)],
      },
    ],
    combinator: "product",
    state_policy: {
      kind: "pipelined_continuation",
      carry_ports: [
        {
          from_stage_id: "relax_1",
          from_port: "final_state",
          to_stage_id: "relax_1",
          to_port: "initial_state",
        },
      ],
      sequential_prefix_until_stage_id: "relax_1",
    },
    invalidation_scope: "equilibrium_fixed_mesh",
    field_retention: {
      policy: "top_modes",
      top_k: 6,
      store_equilibrium_m: true,
    },
    compute_routing: {
      default: "microlab_pool",
      max_workers: 12,
    },
    childStageIds: ["set_field_1", "relax_1", "eigen_1"],
    hasStatelessDownstreamStage: true,
    ...overrides,
  };
}

const SWEEP_SELECTION: Selection = {
  kind: "study.stage.sweep_loop",
  label: "Coercive Bias Scan B_x",
  moduleSource: "explorer",
  nodeId: "model:study:stages:sweep:sweep_coercive_bx",
  objectId: null,
  ref: {
    kind: "study.stage.sweep_loop",
    nodeId: "model:study:stages:sweep:sweep_coercive_bx",
    stageId: "sweep_coercive_bx",
    stageIndex: 0,
    type: "study-stage",
  },
};

describe("SweepLoopStageSpec (8-slot Inspector) and SweepCasePreviewTable", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  });

  it("renders all 8 InspectorTemplate slots, 4 mode tabs, and at most 4 facts", () => {
    const onRunPilot = vi.fn();
    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot()}
          onRunPilotCase={onRunPilot}
        />,
      );
    });

    const text = host.textContent ?? "";
    expect(text).toContain("Parametric sweep loop");
    expect(text).toContain("Coercive Bias Scan B_x");
    expect(text).toContain("Pipelined · 5");

    const tabs = Array.from(host.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    expect(tabs.map((t) => t.textContent?.trim())).toEqual([
      "Axes & Range",
      "State & Retention",
      "Case Table",
      "PCSS Sizing",
    ]);

    const factTiles = host.querySelectorAll(".fm-inspector__fact");
    expect(factTiles).toHaveLength(4);
    expect(host.querySelector('[data-slot="inspector-header"]')).not.toBeNull();
    expect(host.querySelector('[data-slot="inspector-identity"]')).not.toBeNull();
    expect(host.querySelector('[data-slot="inspector-facts"]')).not.toBeNull();
    expect(host.querySelector('[data-slot="inspector-mode-tabs"]')).not.toBeNull();

    const pilotButton = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find(
      (btn) => btn.textContent?.includes("Run Pilot Case (#0)"),
    );
    expect(pilotButton).toBeDefined();
    act(() => {
      pilotButton!.click();
    });
    expect(onRunPilot).toHaveBeenCalledTimes(1);
    expect(onRunPilot).toHaveBeenCalledWith(
      expect.objectContaining({ sweepId: "sweep_coercive_bx", caseIndex: 0 }),
    );
  });

  it("shows validation error notices for zip axis length mismatch and empty axes", () => {
    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot({
            combinator: "zip",
            axes: [
              {
                name: "B_x",
                target_path: "interactions.zeeman.field_a_per_m[0]",
                generator: { kind: "linspace", start_si: 0, stop_si: 1000, count: 5 },
                si_unit: "A/m",
                display_unit: "mT",
                values_si: [0, 250, 500, 750, 1000],
              },
              {
                name: "B_y",
                target_path: "interactions.zeeman.field_a_per_m[1]",
                generator: { kind: "linspace", start_si: 0, stop_si: 1000, count: 3 },
                si_unit: "A/m",
                display_unit: "mT",
                values_si: [0, 500, 1000],
              },
            ],
          })}
        />,
      );
    });

    expect(host.textContent ?? "").toContain("Zip combinator requires equal axis lengths");

    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot({ axes: [] })}
        />,
      );
    });
    expect(host.textContent ?? "").toContain("At least one sweep axis must be declared");
  });

  it("paginates large sweeps (> 64 rows) safely with a Show all toggle", () => {
    const values = Array.from({ length: 80 }, (_, idx) => apm(10 + idx));
    act(() => {
      root.render(
        <SweepCasePreviewTable
          axes={[
            {
              name: "B_x",
              target_path: "interactions.zeeman.field_a_per_m[0]",
              generator: {
                kind: "linspace",
                start_si: apm(10),
                stop_si: apm(89),
                count: 80,
              },
              si_unit: "A/m",
              display_unit: "mT",
              values_si: values,
            },
          ]}
          combinator="product"
          fieldRetention={{ policy: "all", store_equilibrium_m: true }}
          statePolicy={{
            kind: "independent",
            seed: { kind: "authored_initial_state" },
          }}
          sweepLabel="Large Sweep"
        />,
      );
    });

    expect(host.querySelectorAll("tbody tr")).toHaveLength(50);
    const showAllBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
      b.textContent?.includes("Show all 80 cases"),
    );
    expect(showAllBtn).toBeDefined();
    act(() => {
      showAllBtn!.click();
    });
    expect(host.querySelectorAll("tbody tr")).toHaveLength(80);
  });

  it("shows a physics warning when a coercive descending scan uses independent state policy", () => {
    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot({
            state_policy: {
              kind: "independent",
              seed: { kind: "authored_initial_state" },
            },
          })}
        />,
      );
    });

    const noticeText = host.textContent ?? "";
    expect(noticeText.toLowerCase()).toContain("hysteresis");
    expect(noticeText.toLowerCase()).toContain("independent");
    expect(noticeText.toLowerCase()).toContain("continuation");
  });

  it("shows a pure continuation clamping notice when max_workers > 1", () => {
    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot({
            state_policy: {
              kind: "continuation",
              carry_ports: [],
            },
            compute_routing: {
              default: "microlab_pool",
              max_workers: 16,
            },
          })}
        />,
      );
    });

    const text = host.textContent ?? "";
    expect(text).toContain("effective_max_workers = 1");
  });

  it("renders SweepCasePreviewTable with responsive-table semantics, descending order preserved, and Preview Case in 3D callback", () => {
    const onPreviewCase = vi.fn();
    const snapshot = makeCoerciveSweepSnapshot();

    act(() => {
      root.render(
        <SweepCasePreviewTable
          axes={snapshot.axes}
          combinator={snapshot.combinator}
          fieldRetention={snapshot.field_retention}
          statePolicy={snapshot.state_policy}
          sweepLabel={snapshot.label}
          onPreviewCaseIn3D={onPreviewCase}
        />,
      );
    });

    const wrap = host.querySelector<HTMLDivElement>(".fm-sweep-table-wrap");
    expect(wrap).not.toBeNull();
    expect(wrap?.getAttribute("role")).toBe("region");
    expect(wrap?.tabIndex).toBe(0);

    const captionId = wrap?.getAttribute("aria-labelledby");
    expect(captionId).toBeTruthy();

    const table = wrap?.querySelector("table");
    expect(table).not.toBeNull();
    const caption = table?.querySelector("caption");
    expect(caption?.id).toBe(captionId);

    const colHeaders = Array.from(table!.querySelectorAll("thead th"));
    expect(colHeaders.length).toBeGreaterThanOrEqual(5);
    for (const th of colHeaders) {
      expect(th.getAttribute("scope")).toBe("col");
    }

    const bodyRows = Array.from(table!.querySelectorAll("tbody tr"));
    expect(bodyRows).toHaveLength(5);

    const rowHeaders = bodyRows.map((tr) => tr.querySelector("th"));
    for (const th of rowHeaders) {
      expect(th?.getAttribute("scope")).toBe("row");
    }
    expect(rowHeaders[0]?.textContent?.trim()).toBe("#0");
    expect(rowHeaders[4]?.textContent?.trim()).toBe("#4");

    // Descending scan order MUST be preserved (+300 mT first, -300 mT last)
    const firstRowAxisCell = bodyRows[0]!.querySelectorAll("td")[0]?.textContent ?? "";
    const lastRowAxisCell = bodyRows[4]!.querySelectorAll("td")[0]?.textContent ?? "";
    expect(firstRowAxisCell).toContain("300");
    expect(firstRowAxisCell).not.toContain("-300");
    expect(lastRowAxisCell).toContain("-300");

    // CSS custom property labels injected on <table> for narrow @container stacked cards
    expect(table!.style.getPropertyValue("--fm-col-label-2")).toContain("B_x");

    // Preview Case in 3D button triggers callback with the clicked row
    const previewBtn = Array.from(bodyRows[0]!.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Preview Case in 3D"),
    );
    expect(previewBtn).toBeDefined();
    act(() => {
      previewBtn!.click();
    });
    expect(onPreviewCase).toHaveBeenCalledTimes(1);
    expect(onPreviewCase).toHaveBeenCalledWith(
      expect.objectContaining({
        caseIndex: 0,
        caseId: "case_0000",
      }),
    );
  });

  it("uses element.startViewTransition (never document.startViewTransition), catches rejected ready, and honors reduced motion", async () => {
    const scopeEl = document.createElement("div");
    const docStart = vi.fn();
    Object.defineProperty(document, "startViewTransition", {
      configurable: true,
      value: docStart,
    });

    // 1. Supported element-scoped transition + rejected ready promise is safely caught
    const readyReject = Promise.reject(new Error("Skipped transition"));
    const elStart = vi.fn((cb: () => void) => {
      cb();
      return { ready: readyReject };
    });
    Object.defineProperty(Element.prototype, "startViewTransition", {
      configurable: true,
      value: elStart,
    });

    const matchMediaOriginal = window.matchMedia;
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: vi.fn(() => ({ matches: false })),
    });

    const update1 = vi.fn();
    runScopedViewTransition(scopeEl, update1);
    expect(elStart).toHaveBeenCalledTimes(1);
    expect(docStart).not.toHaveBeenCalled();
    expect(update1).toHaveBeenCalledTimes(1);
    await Promise.resolve();

    // 2. Reduced motion skips animation and runs updateDOM immediately
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: vi.fn(() => ({ matches: true })),
    });
    const update2 = vi.fn();
    runScopedViewTransition(scopeEl, update2);
    expect(elStart).toHaveBeenCalledTimes(1); // NOT called again
    expect(update2).toHaveBeenCalledTimes(1);

    // 3. Unsupported Element.prototype falls back immediately without touching document.startViewTransition
    delete (Element.prototype as unknown as Record<string, unknown>).startViewTransition;
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: vi.fn(() => ({ matches: false })),
    });
    const update3 = vi.fn();
    runScopedViewTransition(scopeEl, update3);
    expect(docStart).not.toHaveBeenCalled();
    expect(update3).toHaveBeenCalledTimes(1);

    // Restore matchMedia & document
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: matchMediaOriginal,
    });
    delete (document as unknown as Record<string, unknown>).startViewTransition;
  });
});

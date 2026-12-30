// @vitest-environment jsdom
import { act, type ComponentProps, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Selection } from "@/kernel/selection/selectionTypes";
import { expandSweepCases } from "@/shared/domain/study/sweepLoopModel";
import { runScopedViewTransition } from "@/shared/utils/scopedViewTransition";

import {
  buildSweepPythonSnippet,
  draftFromSweepSnapshot,
  SweepLoopStageInspectorPanel,
  type SweepLoopStageTestSnapshot,
} from "./SweepLoopStageSpec";
import { SweepCasePreviewTable } from "./SweepCasePreviewTable";

vi.mock("@/shared/ui/Select", async () => {
  const React = await import("react");
  const SelectContext = React.createContext<{
    value?: string;
    onValueChange?: (next: string) => void;
  }>({});
  return {
    Select: ({
      children,
      value,
      onValueChange,
    }: {
      children?: ReactNode;
      value?: string;
      onValueChange?: (next: string) => void;
    }) => (
      <SelectContext.Provider value={{ value, onValueChange }}>
        <div>{children}</div>
      </SelectContext.Provider>
    ),
    SelectContent: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    SelectItem: ({
      children,
      value,
      disabled,
    }: {
      children?: ReactNode;
      value: string;
      disabled?: boolean;
    }) => {
      const ctx = React.useContext(SelectContext);
      return (
        <button
          aria-selected={ctx.value === value}
          data-select-value={value}
          disabled={disabled}
          role="option"
          type="button"
          onClick={() => ctx.onValueChange?.(value)}
        >
          {children}
        </button>
      );
    },
    SelectTrigger: ({ children, ...props }: ComponentProps<"button">) => (
      <button type="button" {...props}>
        {children}
      </button>
    ),
    SelectValue: () => {
      const ctx = React.useContext(SelectContext);
      return <span>{ctx.value ?? ""}</span>;
    },
  };
});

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
      default: "pcss_per_compute",
      max_workers: 12,
    },
    childStages: [
      { id: "set_field_1", kind: "set_field" },
      { id: "relax_1", kind: "relax" },
      { id: "eigen_1", kind: "eigenmodes" },
    ],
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

function setNativeInputValue(input: HTMLInputElement, value: string): void {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
    input,
    value,
  );
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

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
      "Compute",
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
      expect.objectContaining({
        sweepId: "sweep_coercive_bx",
        caseIndex: 0,
        partition: "proxima",
        pilotFirst: true,
      }),
    );
  });

  it("blocks Apply and shows errors for invalid logspace, invalid pinned_artifact SHA-256, zip mismatch, and empty axes", () => {
    // 1. Invalid logspace (start_si <= 0)
    const onCommit = vi.fn(() => true);
    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot({
            axes: [
              {
                name: "B_x",
                target_path: "interactions.zeeman.field_a_per_m[0]",
                generator: { kind: "logspace", start_si: -10, stop_si: 1000, count: 5 },
                si_unit: "A/m",
                display_unit: "mT",
                values_si: [1, 2, 3, 4, 5],
              },
            ],
          })}
          onCommitSweep={onCommit}
        />,
      );
    });
    expect(host.textContent ?? "").toContain("logspace start_si and stop_si must be strictly positive");
    const applyBtnLog = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.includes("Apply"),
    );
    expect(applyBtnLog).toBeDefined();
    expect(applyBtnLog!.disabled).toBe(true);

    // 2. Invalid pinned_artifact (short SHA-256)
    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot({
            state_policy: {
              kind: "independent",
              seed: {
                kind: "pinned_artifact",
                artifact_id: "eq_snap_1",
                content_sha256: "not-64-hex",
              },
            },
          })}
        />,
      );
    });
    expect(host.textContent ?? "").toContain("64-character");

    // 3. Zip length mismatch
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

    // 4. Empty axes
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

  it("keeps the case table usable without claiming a pilot or 3D preview is connected", () => {
    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot()}
        />,
      );
    });
    function openTab(label: string) {
      const tab = Array.from(host.querySelectorAll<HTMLButtonElement>('[role="tab"]'))
        .find((button) => button.textContent?.trim() === label);
      expect(tab).toBeDefined();
      act(() => tab!.click());
    }
    const pilot = () => Array.from(host.querySelectorAll<HTMLButtonElement>("button"))
      .filter((button) => button.textContent?.includes("Run Pilot Case (#0)"));
    expect(pilot().length).toBeGreaterThan(0);
    expect(pilot().every((button) => button.disabled)).toBe(true);
    openTab("Case Table");
    const rows = host.querySelectorAll("tbody tr");
    expect(rows).toHaveLength(5);
    for (const row of rows) {
      const preview = row.querySelector<HTMLButtonElement>(".fm-sweep-table__actions button");
      expect(preview?.disabled).toBe(true);
      const reason = preview?.closest<HTMLElement>("[aria-describedby]");
      expect(reason?.tabIndex).toBe(0);
      const descriptionId = reason?.getAttribute("aria-describedby");
      expect(document.getElementById(descriptionId ?? "")?.textContent)
        .toContain("3D case preview is unavailable in this Inspector");
    }
    openTab("Compute");
    expect(host.textContent).toContain("Pilot runs are unavailable in this Inspector");
    expect(pilot().every((button) => button.disabled)).toBe(true);
    expect(host.querySelector('input[aria-label="Slurm partition"]')).toBeNull();
    expect(host.textContent).not.toContain("PCSS");
  });

  it("keeps session-local runtime options outside staged CommitBar dirty state", () => {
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

    const computeTab = host.querySelector<HTMLButtonElement>('[role="tab"][data-tab-value="compute"]')!;
    act(() => computeTab.click());

    const partitionInput = host.querySelector<HTMLInputElement>('input[aria-label="Slurm partition"]')!;
    expect(partitionInput).not.toBeNull();
    act(() => setNativeInputValue(partitionInput, "gpu-a100"));

    // CommitBar must remain clean (staged actions hidden) after session-local partition edit
    const stagedActions = host.querySelector('[data-slot="commit-bar-staged-actions"]');
    expect(stagedActions?.getAttribute("data-visible")).toBe("false");

    const pilotBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
      b.textContent?.includes("Run Pilot Case (#0)"),
    )!;
    act(() => pilotBtn.click());
    expect(onRunPilot).toHaveBeenCalledWith(
      expect.objectContaining({ partition: "gpu-a100" }),
    );
  });

  it("preserves intermediate negative typing '-' and generates unique axis names in SweepAxesEditor, and locks dirty Apply on unrecognized target_path", () => {
    act(() => {
      root.render(
        <SweepLoopStageInspectorPanel
          selection={SWEEP_SELECTION}
          testSnapshot={makeCoerciveSweepSnapshot()}
        />,
      );
    });

    const axesTab = host.querySelector<HTMLButtonElement>('[role="tab"][data-tab-value="axes"]')!;
    act(() => axesTab.click());

    const startInput = host.querySelector<HTMLInputElement>('input[aria-label="Axis 1 start"]')!;
    expect(startInput).not.toBeNull();
    act(() => setNativeInputValue(startInput, "-"));
    expect(startInput.value).toBe("-");
    act(() => setNativeInputValue(startInput, "-250"));
    expect(startInput.value).toBe("-250");

    // Add two axes and ensure no duplicate names
    const addBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
      b.textContent?.includes("Add sweep axis"),
    )!;
    act(() => addBtn.click());
    act(() => addBtn.click());

    const idInputs = Array.from(
      host.querySelectorAll<HTMLInputElement>('input[aria-label$=" ID"]'),
    );
    const names = idInputs.map((i) => i.value);
    expect(names).toHaveLength(3);
    expect(new Set(names).size).toBe(3);

    // Entering an unrecognized target_path on a dirty draft MUST lock Apply via commitBar.lockReason
    const targetPathInput = host.querySelector<HTMLInputElement>(
      'input[aria-label="Axis 1 target path"]',
    )!;
    act(() => setNativeInputValue(targetPathInput, "unrecognized.custom.path"));
    expect(host.textContent ?? "").toContain("unrecognized sweep target_path");
    const stagedActions = host.querySelector('[data-slot="commit-bar-staged-actions"]');
    expect(stagedActions?.getAttribute("data-visible")).toBe("true");
    const applyBtn = Array.from(
      stagedActions?.querySelectorAll<HTMLButtonElement>("button") ?? [],
    ).find((b) => b.textContent?.includes("Apply"));
    expect(applyBtn).toBeDefined();
    expect(applyBtn!.disabled).toBe(true);
  });

  it("generates canonical Task 3 Python DSL snippets and skips set_field for default sequentialPrefixStageId", () => {
    const draft = draftFromSweepSnapshot(
      makeCoerciveSweepSnapshot({
        state_policy: { kind: "independent", seed: { kind: "authored_initial_state" } },
        childStages: [
          { id: "set_field_1", kind: "set_field" },
          { id: "relax_eq", kind: "relax" },
          { id: "eigen_1", kind: "eigenmodes" },
        ],
      }),
    );
    expect(draft.sequentialPrefixStageId).toBe("relax_eq");

    const pipedSnippet = buildSweepPythonSnippet(
      draftFromSweepSnapshot(makeCoerciveSweepSnapshot()),
    );
    expect(pipedSnippet).toContain('fm.SweepAxis("B_x", fm.linspace(300.0, -300.0, 5), unit="mT"');
    expect(pipedSnippet).not.toContain('fm.linspace(300.0, -300.0, 5, unit=');
    expect(pipedSnippet).toContain('fm.SweepStatePolicy.pipelined_continuation(sequential_prefix_until_stage_id="relax_1")');
    expect(pipedSnippet).toContain("fm.FieldRetention.top_modes(6, store_equilibrium_m=True)");
    expect(pipedSnippet).toContain('fm.SweepComputeRouting(default="pcss_per_compute", max_workers=12)');
    expect(pipedSnippet).toContain("study.b_ext(sw.B_x, 0.0, 0.0)");
    expect(pipedSnippet).toContain("study.stages.add_relax(tolT=1e-4)");
    expect(pipedSnippet).not.toContain("torque_tolerance=");

    const tenExplicitValues = Array.from({ length: 10 }, (_, idx) => apm((idx + 1) * 10));
    const explicitSnippet = buildSweepPythonSnippet(
      draftFromSweepSnapshot(
        makeCoerciveSweepSnapshot({
          axes: [
            {
              name: "B_x",
              target_path: "interactions.zeeman.field_a_per_m[0]",
              generator: { kind: "explicit_list", values_si: tenExplicitValues },
              si_unit: "A/m",
              display_unit: "mT",
              values_si: tenExplicitValues,
            },
          ],
        }),
      ),
    );
    expect(explicitSnippet).not.toContain("fm.explicit(");
    expect(explicitSnippet).not.toContain("...");
    expect(explicitSnippet).toContain(
      'fm.SweepAxis("B_x", [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0], unit="mT"',
    );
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
              default: "pcss_per_compute",
              max_workers: 16,
            },
          })}
        />,
      );
    });

    const text = host.textContent ?? "";
    expect(text).toContain("effective_max_workers = 1");
  });

  it("renders SweepCasePreviewTable with responsive-table semantics, descending order preserved, dynamic --fm-cell-label for 5+ axes, and Preview Case in 3D callback", () => {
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
    const firstRowCells = Array.from(bodyRows[0]!.querySelectorAll<HTMLTableCellElement>("td"));
    const lastRowCells = Array.from(bodyRows[4]!.querySelectorAll<HTMLTableCellElement>("td"));
    expect(firstRowCells[0]?.textContent ?? "").toContain("300");
    expect(firstRowCells[0]?.textContent ?? "").not.toContain("-300");
    expect(lastRowCells[0]?.textContent ?? "").toContain("-300");

    // Dynamic per-cell --fm-cell-label injected directly on <td>
    expect(firstRowCells[0]?.style.getPropertyValue("--fm-cell-label")).toContain("B_x");
    expect(firstRowCells[1]?.style.getPropertyValue("--fm-cell-label")).toContain("State");
    expect(firstRowCells[2]?.style.getPropertyValue("--fm-cell-label")).toContain("3D Field");
    expect(firstRowCells[3]?.style.getPropertyValue("--fm-cell-label")).toContain("Actions");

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

    // 5+ axes all receive dynamic --fm-cell-label on every <td>
    const fiveAxes = ["B_x", "B_y", "B_z", "theta", "phi"].map((name, idx) => ({
      name,
      target_path: `interactions.zeeman.field_a_per_m[${idx % 3}]`,
      generator: { kind: "linspace" as const, start_si: 0, stop_si: 100, count: 2 },
      si_unit: "A/m",
      display_unit: "mT",
      values_si: [0, 100],
    }));
    act(() => {
      root.render(
        <SweepCasePreviewTable
          axes={fiveAxes}
          combinator="zip"
          fieldRetention={{ policy: "all", store_equilibrium_m: true }}
          statePolicy={{ kind: "independent", seed: { kind: "authored_initial_state" } }}
          sweepLabel="Five Axis Zip"
        />,
      );
    });
    const fiveAxisRowTds = Array.from(
      host.querySelectorAll<HTMLTableCellElement>("tbody tr:first-child td"),
    );
    expect(fiveAxisRowTds).toHaveLength(8); // 5 axes + State + 3D Field + Actions
    expect(fiveAxisRowTds[4]?.style.getPropertyValue("--fm-cell-label")).toContain("phi");
    expect(fiveAxisRowTds[7]?.style.getPropertyValue("--fm-cell-label")).toContain("Actions");
  });

  it("paginates a 200-case sweep safely without unbounded DOM rows and disables match-element via data-large-sweep", () => {
    const values = Array.from({ length: 200 }, (_, idx) => apm(10 + idx));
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
                stop_si: apm(209),
                count: 200,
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
          sweepLabel="Large 200-Case Sweep"
        />,
      );
    });

    const table = host.querySelector("table")!;
    expect(table.getAttribute("data-large-sweep")).toBe("true");
    expect(host.querySelectorAll("tbody tr")).toHaveLength(50);
    expect(host.textContent ?? "").toContain("Showing 1–50 of 200 cases");

    const nextBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.trim() === "Next",
    )!;
    expect(nextBtn).toBeDefined();
    act(() => nextBtn.click());
    expect(host.querySelectorAll("tbody tr")).toHaveLength(50);
    expect(host.textContent ?? "").toContain("Showing 51–100 of 200 cases");
    expect(host.querySelector("tbody tr:first-child th")?.textContent?.trim()).toBe("#50");

    const prevBtn = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.trim() === "Previous",
    )!;
    act(() => prevBtn.click());
    expect(host.textContent ?? "").toContain("Showing 1–50 of 200 cases");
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
    expect(elStart).toHaveBeenCalledTimes(1);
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

  it("matches ADR 0093 §4 outer-axis stride retention with mandatory endpoints in 1D and 2D product sweeps", () => {
    // 1D: 11 points, stride 3 -> indices 0, 3, 6, 9 AND final endpoint 10 retained (5 retained)
    const rows1d = expandSweepCases(
      [
        {
          name: "H_ext",
          generator: {
            kind: "linspace",
            start_si: 0,
            stop_si: 1000,
            count: 11,
          },
          si_unit: "A/m",
          display_unit: "mT",
          values_si: [],
        },
      ],
      "product",
      { kind: "independent" },
      { policy: "stride", stride: 3, store_equilibrium_m: true },
      50,
    );
    expect(rows1d).toHaveLength(11);
    const retained1d = rows1d
      .filter((r) => r.retain3DField)
      .map((r) => r.caseIndex);
    expect(retained1d).toEqual([0, 3, 6, 9, 10]);

    // 2D product: 4 outer × 3 inner = 12 cases, stride 2 -> outer rows 0, 2, AND endpoint 3
    // retained across ALL 3 inner slices (9 of 12 cases retained; outer row 1 omitted).
    const rows2d = expandSweepCases(
      [
        {
          name: "B_ext",
          generator: { kind: "linspace", start_si: 0, stop_si: 300, count: 4 },
          si_unit: "A/m",
          display_unit: "mT",
          values_si: [],
        },
        {
          name: "angle",
          generator: { kind: "explicit_list", values_si: [0, 0.5, 1.0] },
          si_unit: "rad",
          display_unit: "deg",
          values_si: [0, 0.5, 1.0],
        },
      ],
      "product",
      { kind: "independent" },
      { policy: "stride", stride: 2, store_equilibrium_m: true },
      50,
    );
    expect(rows2d).toHaveLength(12);
    const retainedOuterIndices = rows2d
      .filter((r) => r.retain3DField)
      .map((r) => r.tupleIndices[0]);
    expect(retainedOuterIndices).toEqual([0, 0, 0, 2, 2, 2, 3, 3, 3]);
    expect(rows2d.filter((r) => !r.retain3DField).map((r) => r.tupleIndices[0])).toEqual([
      1, 1, 1,
    ]);
  });
});

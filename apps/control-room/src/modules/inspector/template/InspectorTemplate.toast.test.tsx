import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";

import { Atom, SlidersHorizontal } from "lucide-react";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  findElement,
  installSimulationPreparationTestDom,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { Selection } from "@/kernel/selection/selectionTypes";
import { toastStore } from "@/shared/ui/toastStore";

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
  Content: ({ children }: { children?: ReactNode }) => (
    <div data-slot="mock-dropdown-menu-content">{children}</div>
  ),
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
  Content: ({
    children,
    role,
  }: {
    children?: ReactNode;
    role?: string;
  }) => (
    <div data-slot="mock-dialog-content" role={role ?? "dialog"}>
      {children}
    </div>
  ),
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

vi.mock("@radix-ui/react-tabs", () => ({
  Root: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  List: ({ children }: { children?: ReactNode }) => <div role="tablist">{children}</div>,
  Trigger: ({ children }: { children?: ReactNode }) => (
    <button role="tab" type="button">
      {children}
    </button>
  ),
  Content: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

import {
  inferInspectorToastVariant,
  InspectorTemplate,
  type InspectorNotifyOptions,
} from "./InspectorTemplate";
import type { InspectorActionContext, InspectorSpec } from "./types";
import { resetPersistedInspectorModeTabs } from "./useInspectorSpecController";

interface ToastTestDraft {
  name: string;
}

const BASE_DRAFT: ToastTestDraft = { name: "Permalloy film" };

const BASE_SELECTION: Selection = {
  kind: "object.magnetic-parameters",
  label: "Permalloy film",
  moduleSource: "explorer",
  nodeId: "model:objects:film:material",
  objectId: "film",
  ref: {
    kind: "object.magnetic-parameters",
    nodeId: "model:objects:film:material",
    objectId: "film",
    type: "scene-object",
    visualizationTargetId: "object:film",
  },
};

function walkNonTestSourceFiles(rootDir: string): string[] {
  const results: string[] = [];
  for (const entry of readdirSync(rootDir, { withFileTypes: true })) {
    const fullPath = join(rootDir, entry.name);
    if (entry.isDirectory()) {
      results.push(...walkNonTestSourceFiles(fullPath));
      continue;
    }
    if (!/\.(?:ts|tsx)$/.test(entry.name)) continue;
    if (/\.(?:test|spec|test-support)\.(?:ts|tsx)$/.test(entry.name)) continue;
    results.push(fullPath);
  }
  return results;
}

function createToastTestSpec(
  onCaptureContext: (ctx: InspectorActionContext<ToastTestDraft>) => void,
): InspectorSpec<ToastTestDraft> {
  return {
    id: "test.inspector.toast",
    header: {
      breadcrumbs: [
        { id: "model", label: "Model" },
        { id: "film", label: "film" },
      ],
      canFitView: false,
      searchable: false,
    },
    identity: {
      domain: "material",
      icon: Atom,
      title: (draft) => draft.name,
      kindLabel: "Material",
      entityId: "mat:py_film",
      statePill: () => ({ tone: "ok", label: "Ready" }),
    },
    facts: () => [{ id: "kind", label: "Kind", value: "Ferromagnet" }],
    details: () => [
      { label: "Revision", value: "rev-42", mono: true },
    ],
    sections: [
      {
        id: "actions",
        title: "Toast triggers",
        icon: SlidersHorizontal,
        defaultOpen: true,
        rows: [
          {
            type: "custom",
            wide: true,
            render: (ctx) => {
              onCaptureContext(ctx);
              return (
                <button
                  data-testid="notify-trigger"
                  type="button"
                  onClick={() => ctx.notify("Copied value", "800 kA/m")}
                >
                  Trigger notify
                </button>
              );
            },
          },
        ],
      },
    ],
    commitBar: { mode: "immediate", statusMessage: () => "Ready" },
  };
}

let restoreDom: (() => void) | null = null;
let activeRoot: ReturnType<typeof createRoot> | null = null;

function mountTemplate(
  onCaptureContext: (ctx: InspectorActionContext<ToastTestDraft>) => void,
  onNotify?: (title: string, description?: string, options?: InspectorNotifyOptions) => void,
) {
  const env = installSimulationPreparationTestDom();
  (
    env.document as unknown as {
      querySelector?: () => null;
    }
  ).querySelector = () => null;
  (
    env.document.defaultView as unknown as {
      getSelection?: () => {
        anchorNode: null;
        anchorOffset: number;
        focusNode: null;
        focusOffset: number;
        rangeCount: number;
      };
    }
  ).getSelection = () => ({
    anchorNode: null,
    anchorOffset: 0,
    focusNode: null,
    focusOffset: 0,
    rangeCount: 0,
  });
  restoreDom = env.restore;

  const container = env.document.createElement("div");
  env.document.body.appendChild(container);
  activeRoot = createRoot(container as unknown as Element);

  act(() => {
    activeRoot!.render(
      <InspectorTemplate
        baseline={BASE_DRAFT}
        dirtyFields={new Set()}
        draft={BASE_DRAFT}
        invalidFields={new Map()}
        selection={BASE_SELECTION}
        spec={createToastTestSpec(onCaptureContext)}
        touchedFields={new Set()}
        onFieldChange={() => undefined}
        onFieldTouch={() => undefined}
        onNotify={onNotify}
        onRevertField={() => undefined}
      />,
    );
  });

  return { container };
}

beforeEach(() => {
  toastStore.dismissAll();
});

afterEach(() => {
  if (activeRoot) {
    act(() => {
      activeRoot?.unmount();
    });
    activeRoot = null;
  }
  restoreDom?.();
  restoreDom = null;
  toastStore.dismissAll();
  resetPersistedInspectorModeTabs();
});

describe("inferInspectorToastVariant", () => {
  it("calibrates all production Inspector notify copy to the expected semantic variant", () => {
    const cases: ReadonlyArray<readonly [string, string | undefined, "info" | "success" | "warning" | "error"]> = [
      // Clipboard & completed mutations -> success
      ["Copied node ID", "model:objects:film", "success"],
      ["Copied ID", "mat:py_film", "success"],
      ["Copied Revision", "rev-42", "success"],
      ["Copied to clipboard", "1.2e-3", "success"],
      ["Copied value", "800 kA/m", "success"],
      ["Copied as Python", "node.ms = 800000", "success"],
      ["Copied visualization debug evidence JSON", undefined, "success"],
      ["Copied point coordinates", "(1.0, 2.0)", "success"],
      ["Universe bounds fitted to scene objects", undefined, "success"],
      ["Material assignment completed", "Permalloy", "success"],
      ["Material duplicated & unlinked", "Permalloy (copy)", "success"],
      // Additional general success verbs
      ["Checkpoint saved", "ckpt-1", "success"],
      ["Checkpoint restored", "ckpt-1", "success"],
      ["Material assigned", "CoFeB", "success"],
      ["Changes applied", undefined, "success"],
      ["Region created", "reg-1", "success"],
      ["Geometry updated", undefined, "success"],
      ["Region deleted", "reg-1", "success"],
      ["Paused state discarded", undefined, "success"],
      ["Display reset", undefined, "success"],
      // Blocked prerequisites & warnings -> warning
      ["Delete Coupling first", "Active coupling(s) [cpl-1] reference this region.", "warning"],
      [
        "At least one source cut required",
        "Use Delete Structured Closure in the header menu to remove the entire closure.",
        "warning",
      ],
      ["Warning: coarse mesh", undefined, "warning"],
      ["Export format unsupported", undefined, "warning"],
      ["Stage skipped", "stage-2", "warning"],
      ["Quantity unavailable", "mz", "warning"],
      // Queued / requested / in-flight actions -> info
      ["Relaxation queued", "stage-relax", "info"],
      ["Time evolution run queued", "stage-run", "info"],
      ["Eigenmodes solve queued", "stage-eigen", "info"],
      ["Frequency response solve queued", "stage-freq", "info"],
      ["Checkpoint requested", "/v2/sessions/current/persistence/checkpoints", "info"],
      ["Resuming study run", undefined, "info"],
      ["Restoring checkpoint", "ckpt-1", "info"],
      ["Discarding checkpoint", "ckpt-1", "info"],
      ["Saving checkpoint", undefined, "info"],
      ["Discarding paused state", undefined, "info"],
      ["Field state import inspection ready", undefined, "info"],
      ["Exporting .fms snapshot", undefined, "info"],
      ["Study stop requested", "/v2/sessions/current/simulation/commands", "info"],
      ["Study compute requested", "/v2/sessions/current/simulation/commands", "info"],
      ["Skip stage requested", undefined, "info"],
      ["Build + Study queued", undefined, "info"],
      ["Cancel Build + Study requested", undefined, "info"],
      ["Observable postprocessing queued", undefined, "info"],
      ["Energy postprocessing queued", undefined, "info"],
      // Failures / errors -> error
      ["Failed to copy", "Clipboard permission denied", "error"],
      ["Save error", "Backend rejected payload", "error"],
      ["Unable to restore checkpoint", "ckpt-missing", "error"],
      ["Cannot delete region", "Active dependencies", "error"],
      ["Invalid parameter value", "alpha must be > 0", "error"],
      ["Missing material assignment", undefined, "error"],
    ];

    for (const [title, description, expected] of cases) {
      expect(inferInspectorToastVariant(title, description), `${title} (${description ?? ""})`).toBe(
        expected,
      );
    }
  });

  it("evaluates title first so copied payloads containing error/warning words stay success, while falling back to description for neutral titles", () => {
    expect(inferInspectorToastVariant("Copied ID", "error-region-missing")).toBe("success");
    expect(inferInspectorToastVariant("Copied value", "unavailable")).toBe("success");
    expect(inferInspectorToastVariant("Copied Error tolerance", "1e-6")).toBe("success");
    expect(inferInspectorToastVariant("Material action", "Failed to persist draft")).toBe("error");
    expect(inferInspectorToastVariant("Export snapshot", "Format unsupported by solver")).toBe(
      "warning",
    );
  });
});

describe("InspectorTemplate unified toastStore integration", () => {
  it("pushes ctx.notify() calls to toastStore with source='inspector', inferred variants, and explicit option overrides when onNotify is omitted", () => {
    let capturedCtx: InspectorActionContext<ToastTestDraft> | null = null;
    mountTemplate((ctx) => {
      capturedCtx = ctx;
    });

    expect(capturedCtx).not.toBeNull();

    act(() => {
      capturedCtx!.notify("Copied value", "800 kA/m");
      capturedCtx!.notify("Relaxation queued", "stage-1");
      capturedCtx!.notify("Delete Coupling first", "Active coupling(s) [cpl-1] reference this region.");
      capturedCtx!.notify("Failed to apply draft", "Solver busy");
      capturedCtx!.notify("Custom notice", "Explicit override", {
        variant: "warning",
        technical: "POST /v2/sessions/current/model -> 409",
        durationMs: null,
      });
    });

    const items = toastStore.getSnapshot().items;
    expect(items).toHaveLength(5);

    expect(items[0]).toMatchObject({
      source: "inspector",
      variant: "success",
      title: "Copied value",
      description: "800 kA/m",
    });
    expect(items[1]).toMatchObject({
      source: "inspector",
      variant: "info",
      title: "Relaxation queued",
      description: "stage-1",
    });
    expect(items[2]).toMatchObject({
      source: "inspector",
      variant: "warning",
      title: "Delete Coupling first",
      description: "Active coupling(s) [cpl-1] reference this region.",
    });
    expect(items[3]).toMatchObject({
      source: "inspector",
      variant: "error",
      title: "Failed to apply draft",
      description: "Solver busy",
    });
    expect(items[4]).toMatchObject({
      source: "inspector",
      variant: "warning",
      title: "Custom notice",
      description: "Explicit override",
      technical: "POST /v2/sessions/current/model -> 409",
      durationMs: null,
    });
  });

  it("routes built-in InspectorTemplate copy buttons (ID chip, node menu, Details section) to toastStore by default", () => {
    const { container } = mountTemplate(() => undefined);

    // 1. Identity entity ID chip
    const idChipBtn = findElement(
      container,
      (el) => el.tagName === "BUTTON" && el.getAttribute("aria-label") === "Copy ID mat:py_film",
    );
    expect(idChipBtn).not.toBeNull();
    act(() => {
      idChipBtn!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    // 2. Node menu "Copy node ID"
    const copyNodeIdMenuItem = findElement(
      container,
      (el) =>
        el.getAttribute("role") === "menuitem" &&
        (el.textContent ?? "").includes("Copy node ID"),
    );
    expect(copyNodeIdMenuItem).not.toBeNull();
    act(() => {
      copyNodeIdMenuItem!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    // 3. Details section copy button (open section, then click Copy Revision)
    const detailsTrigger = findElement(
      container,
      (el) =>
        el.tagName === "BUTTON" && (el.className ?? "").includes("fm-inspector-details__trigger"),
    );
    expect(detailsTrigger).not.toBeNull();
    act(() => {
      detailsTrigger!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });
    const copyRevisionBtn = findElement(
      container,
      (el) => el.tagName === "BUTTON" && el.getAttribute("aria-label") === "Copy Revision",
    );
    expect(copyRevisionBtn).not.toBeNull();
    act(() => {
      copyRevisionBtn!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    const items = toastStore.getSnapshot().items;
    expect(items).toHaveLength(3);
    expect(items.map((item) => [item.source, item.variant, item.title, item.description])).toEqual([
      ["inspector", "success", "Copied ID", "mat:py_film"],
      ["inspector", "success", "Copied node ID", "mat:py_film"],
      ["inspector", "success", "Copied Revision", "rev-42"],
    ]);
  });

  it("honors explicit onNotify prop overrides without pushing to toastStore", () => {
    const customNotify = vi.fn();
    let capturedCtx: InspectorActionContext<ToastTestDraft> | null = null;
    const { container } = mountTemplate((ctx) => {
      capturedCtx = ctx;
    }, customNotify);

    act(() => {
      capturedCtx!.notify("Relaxation queued", "stage-1", {
        variant: "info",
        durationMs: 3000,
      });
    });

    const idChipBtn = findElement(
      container,
      (el) => el.tagName === "BUTTON" && el.getAttribute("aria-label") === "Copy ID mat:py_film",
    );
    act(() => {
      idChipBtn!.dispatchEvent(new TestEvent("click", { bubbles: true }));
    });

    expect(customNotify).toHaveBeenCalledTimes(2);
    expect(customNotify).toHaveBeenNthCalledWith(1, "Relaxation queued", "stage-1", {
      variant: "info",
      durationMs: 3000,
    });
    expect(customNotify).toHaveBeenNthCalledWith(2, "Copied ID", "mat:py_film", undefined);
    expect(toastStore.getSnapshot().items).toHaveLength(0);
  });

  it("enforces zero dead statusToast workarounds or no-op notify overrides across src/modules/inspector", () => {
    const inspectorDir = fileURLToPath(new URL("..", import.meta.url));
    const files = walkNonTestSourceFiles(inspectorDir);

    const statusToastViolations: string[] = [];
    const noopOnNotifyViolations: string[] = [];
    const noopCtxNotifyViolations: string[] = [];
    const hostOnNotifyViolations: string[] = [];
    const templateHostFiles: string[] = [];

    for (const filePath of files) {
      const rel = relative(inspectorDir, filePath);
      const source = readFileSync(filePath, "utf8");

      if (/\bstatusToast\b/.test(source)) {
        statusToastViolations.push(rel);
      }
      if (/onNotify=\{\s*\(\)\s*=>\s*(?:undefined|\{\s*\})\s*\}/.test(source)) {
        noopOnNotifyViolations.push(rel);
      }
      if (/\bnotify:\s*\(\)\s*=>\s*(?:undefined|\{\s*\})/.test(source)) {
        noopCtxNotifyViolations.push(rel);
      }
      if (/<InspectorTemplate\b/.test(source)) {
        templateHostFiles.push(rel);
        if (/<InspectorTemplate\b[\s\S]*?\bonNotify=/.test(source)) {
          hostOnNotifyViolations.push(rel);
        }
      }
    }

    expect(statusToastViolations).toEqual([]);
    expect(noopOnNotifyViolations).toEqual([]);
    expect(noopCtxNotifyViolations).toEqual([]);
    expect(hostOnNotifyViolations).toEqual([]);
    expect(templateHostFiles.length).toBeGreaterThanOrEqual(18);
  });
});

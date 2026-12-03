// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import {
  DeleteScriptImpactDialog,
  type DeleteImpactPreview,
} from "./DeleteScriptImpactDialog";

vi.mock("@radix-ui/react-dialog", () => ({
  Root: ({ open, children }: { open?: boolean; children?: ReactNode }) =>
    open ? <div data-slot="mock-dialog-root">{children}</div> : null,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Overlay: () => <div data-slot="mock-dialog-overlay" />,
  Content: ({ children, ...rest }: { children?: ReactNode } & Record<string, unknown>) => (
    <div {...rest}>{children}</div>
  ),
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

vi.mock("@radix-ui/react-tooltip", () => ({
  Provider: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => (
    <span data-slot="mock-tooltip-content">{children}</span>
  ),
}));

const activeRoots: Array<{ root: Root; host: HTMLDivElement }> = [];

function mountDialog(props: {
  open: boolean;
  preview: DeleteImpactPreview | null;
  onConfirmDelete: (preview: DeleteImpactPreview) => void;
  onKeepForManualEdit: (preview: DeleteImpactPreview) => void;
}) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(createElement(DeleteScriptImpactDialog, props));
  });
  activeRoots.push({ root, host });
  return host;
}

beforeAll(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
});

afterEach(() => {
  while (activeRoots.length > 0) {
    const entry = activeRoots.pop()!;
    act(() => {
      entry.root.unmount();
    });
    entry.host.remove();
  }
});

describe("DeleteScriptImpactDialog (Review Focus #4)", () => {
  it("lists impacted line numbers & categories and allows deleting object + N dependent statements when safe", () => {
    const onConfirmDelete = vi.fn();
    const onKeepForManualEdit = vi.fn();
    const preview: DeleteImpactPreview = {
      entityId: "ring_1",
      entityLabel: "Top Ring",
      handleVar: "ring_1",
      primaryLine: 8,
      references: [
        {
          line: 14,
          category: "couplings",
          snippet: "study.couplings.add_rkky(ring_1, ring_2, J=-1e-3)",
          removable: true,
        },
        {
          line: 22,
          category: "stage_assignments",
          snippet: "stage.freeze(ring_1)",
          removable: true,
        },
      ],
    };

    const host = mountDialog({
      open: true,
      preview,
      onConfirmDelete,
      onKeepForManualEdit,
    });

    expect(host.textContent).toContain("L14");
    expect(host.textContent).toContain("Couplings");
    expect(host.textContent).toContain("L22");
    expect(host.textContent).toContain("Stage assignments");
    expect(host.querySelector('[data-slot="delete-impact-blocking-warning"]')).toBeNull();

    const deleteBtn = host.querySelector(
      'button[data-delete-impact-action="confirm_delete"]',
    ) as HTMLButtonElement | null;
    const keepBtn = host.querySelector(
      'button[data-delete-impact-action="keep_manual"]',
    ) as HTMLButtonElement | null;

    expect(deleteBtn?.disabled).toBe(false);
    expect(deleteBtn?.textContent).toContain("Delete object + 2 dependent statements");
    expect(keepBtn?.textContent).toContain("Keep for manual edit");

    act(() => {
      deleteBtn!.click();
    });
    expect(onConfirmDelete).toHaveBeenCalledWith(preview);

    act(() => {
      keepBtn!.click();
    });
    expect(onKeepForManualEdit).toHaveBeenCalledWith(preview);
  });

  it("blocks automatic deletion when unresolved dynamic loop references exist and preserves Keep for manual edit", () => {
    const onConfirmDelete = vi.fn();
    const onKeepForManualEdit = vi.fn();
    const preview: DeleteImpactPreview = {
      entityId: "ring_1",
      entityLabel: "Top Ring",
      handleVar: "ring_1",
      primaryLine: 8,
      hasBlockingReferences: true,
      references: [
        {
          line: 14,
          category: "couplings",
          snippet: "study.couplings.add_rkky(ring_1, ring_2, J=-1e-3)",
          removable: true,
        },
        {
          line: 28,
          category: "loops",
          snippet: "for ring in [ring_1, ring_2]: ring.Ms = 800e3",
          removable: false,
          blockingReason: "Referenced inside a for-loop iterable; edit manually.",
        },
      ],
    };

    const host = mountDialog({
      open: true,
      preview,
      onConfirmDelete,
      onKeepForManualEdit,
    });

    expect(
      host.querySelector('[data-slot="delete-impact-blocking-warning"]'),
    ).not.toBeNull();
    expect(host.textContent).toContain("L28");
    expect(host.textContent).toContain("For loop");
    expect(host.textContent).toContain(
      "Referenced inside a for-loop iterable; edit manually.",
    );

    const deleteBtn = host.querySelector(
      'button[data-delete-impact-action="confirm_delete"]',
    ) as HTMLButtonElement | null;
    const keepBtn = host.querySelector(
      'button[data-delete-impact-action="keep_manual"]',
    ) as HTMLButtonElement | null;

    expect(deleteBtn?.disabled).toBe(true);
    expect(keepBtn?.disabled).toBe(false);

    act(() => {
      deleteBtn!.click();
    });
    expect(onConfirmDelete).not.toHaveBeenCalled();

    act(() => {
      keepBtn!.click();
    });
    expect(onKeepForManualEdit).toHaveBeenCalledWith(preview);
  });
});

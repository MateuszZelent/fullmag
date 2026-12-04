// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import {
  NoDivergenceFenceDialog,
  type NoDivergenceFenceDialogProps,
} from "./NoDivergenceFenceDialog";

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

function mountDialog(props: NoDivergenceFenceDialogProps) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(createElement(NoDivergenceFenceDialog, props));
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

describe("NoDivergenceFenceDialog", () => {
  it("enables all 3 choices when rebaseSafe === true and dispatches chosen action", () => {
    const onChoose = vi.fn();
    const host = mountDialog({
      open: true,
      pendingActionLabel: "Update Permalloy Ms",
      editedLines: [
        { line: 4, summary: "film.alpha = 0.015" },
        { line: 7, summary: "study.b_ext((0, 0, 20e-3))" },
      ],
      rebaseSafe: true,
      onChoose,
    });

    expect(host.textContent).toContain("BUFFER_AHEAD");
    expect(host.textContent).toContain("Update Permalloy Ms");
    expect(host.textContent).toContain("2 edited script lines pending apply");
    expect(host.textContent).toContain("L4:");

    const applyBtn = host.querySelector(
      'button[data-fence-choice="apply_script_first"]',
    ) as HTMLButtonElement | null;
    const rebaseBtn = host.querySelector(
      'button[data-fence-choice="disjoint_span_rebase"]',
    ) as HTMLButtonElement | null;
    const discardBtn = host.querySelector(
      'button[data-fence-choice="discard_script_edits"]',
    ) as HTMLButtonElement | null;

    expect(applyBtn?.disabled).toBe(false);
    expect(rebaseBtn?.disabled).toBe(false);
    expect(discardBtn?.disabled).toBe(false);

    act(() => {
      rebaseBtn!.click();
    });
    expect(onChoose).toHaveBeenCalledWith("disjoint_span_rebase");

    act(() => {
      applyBtn!.click();
    });
    expect(onChoose).toHaveBeenCalledWith("apply_script_first");

    act(() => {
      discardBtn!.click();
    });
    expect(onChoose).toHaveBeenCalledWith("discard_script_edits");
  });

  it("disables Disjoint-Span Rebase with explicit reason when rebaseSafe === false", () => {
    const onChoose = vi.fn();
    const host = mountDialog({
      open: true,
      pendingActionLabel: "Update Permalloy thickness",
      editedLineCount: 1,
      rebaseSafe: false,
      rebaseDisabledReason: "Line 4 edits thickness=25 * NM in the same span.",
      onChoose,
    });

    const rebaseBtn = host.querySelector(
      'button[data-fence-choice="disjoint_span_rebase"]',
    ) as HTMLButtonElement | null;
    expect(rebaseBtn?.disabled).toBe(true);
    expect(host.textContent).toContain("Line 4 edits thickness=25 * NM in the same span.");

    act(() => {
      rebaseBtn!.click();
    });
    expect(onChoose).not.toHaveBeenCalled();
  });
});

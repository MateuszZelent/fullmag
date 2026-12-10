// @vitest-environment jsdom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  LimitApprovalDialog,
  type LimitApprovalDecision,
  type LimitApprovalDialogProps,
  type LimitApprovalResource,
} from "./LimitApprovalDialog";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeApproval(overrides: Partial<LimitApprovalResource> = {}): LimitApprovalResource {
  return {
    id: "approval-12",
    revision: 8,
    policy_revision: 5,
    result_preserved: null,
    phase: "preflight",
    status: "awaiting_limit_confirmation",
    warnings: [
      {
        limit_id: "modal_artifact_bytes",
        label: "Modal result size",
        unit: "bytes",
        enforcement_mode: "warn_and_ask",
        required_value: 3 * 1024 ** 3,
        threshold_value: 2 * 1024 ** 3,
        available_value: 5 * 1024 ** 3,
        setting_value: 2 * 1024 ** 3,
      },
    ],
    ...overrides,
  };
}

function makeProps(overrides: Partial<LimitApprovalDialogProps> = {}): LimitApprovalDialogProps {
  return {
    approval: makeApproval(),
    open: true,
    onOpenChange: () => undefined,
    onDecision: async () => undefined,
    ...overrides,
  };
}

async function mountDialog(props: LimitApprovalDialogProps) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => root.render(<LimitApprovalDialog {...props} />));
  return {
    container,
    async unmount() {
      await act(async () => root.unmount());
      container.remove();
    },
  };
}

async function click(element: HTMLElement) {
  await act(async () => {
    element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    await Promise.resolve();
    await Promise.resolve();
  });
}

function button(container: HTMLElement, label: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll("button")).find((item) =>
    item.textContent?.includes(label),
  );
  if (!found) throw new Error(`Could not find button: ${label}`);
  return found;
}

let mounted: Awaited<ReturnType<typeof mountDialog>> | undefined;

afterEach(async () => {
  await mounted?.unmount();
  mounted = undefined;
  document.body.replaceChildren();
});

describe("LimitApprovalDialog", () => {
  it("shows values needed to make a preflight decision", async () => {
    mounted = await mountDialog(makeProps());

    expect(document.body.textContent).toContain("Continue once applies only to this operation.");
    expect(document.body.textContent).toContain("Modal result size");
    expect(document.body.textContent).toContain("Required");
    expect(document.body.textContent).toContain("Current threshold");
    expect(document.body.textContent).toContain("Recommended setting");
    expect(document.body.textContent).toContain("3 GiB");
    expect(document.body.textContent).toContain("2 GiB");
    expect(document.body.textContent).toContain("5 GiB");
    expect(document.body.textContent).toContain("Continue once");
    expect(document.body.textContent).toContain("Raise limit & continue");
  });

  it("lets Escape close the view without deciding the operation", async () => {
    const onOpenChange = vi.fn();
    const onDecision = vi.fn(async () => undefined);
    mounted = await mountDialog(makeProps({ onOpenChange, onDecision }));
    const dialog = document.body.querySelector<HTMLElement>('[role="alertdialog"]');
    expect(dialog).not.toBeNull();

    await act(async () => {
      dialog!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });

    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(onDecision).not.toHaveBeenCalled();
  });

  it.each([
    ["Continue once", "continue_once"],
    ["Raise limit & continue", "raise_and_continue"],
    ["Cancel request", "cancel"],
  ] as const)("submits the explicit %s decision", async (label, decision) => {
    const onOpenChange = vi.fn();
    const onDecision = vi.fn(async (_choice: LimitApprovalDecision) => undefined);
    mounted = await mountDialog(makeProps({ onOpenChange, onDecision }));

    await click(button(document.body, label));

    expect(onDecision).toHaveBeenCalledTimes(1);
    expect(onDecision).toHaveBeenCalledWith(decision);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("keeps completed results when the user dismisses the publication warning", async () => {
    const onDecision = vi.fn(async () => undefined);
    mounted = await mountDialog(makeProps({
      approval: makeApproval({ phase: "publication" }),
      onDecision,
    }));

    expect(document.body.textContent).toContain("The solved results are available.");
    expect(document.body.textContent).toContain("Acknowledge for this run");
    expect(document.body.textContent).toContain("Update limit");
    await click(button(document.body, "Dismiss warning"));

    expect(onDecision).toHaveBeenCalledWith("cancel");
  });

  it("shows decision failures and allows retry", async () => {
    const onDecision = vi.fn()
      .mockRejectedValueOnce(new Error("The approval revision changed; refresh the operation."))
      .mockResolvedValueOnce(undefined);
    mounted = await mountDialog(makeProps({ onDecision }));

    await click(button(document.body, "Continue once"));
    expect(document.body.textContent).toContain("The approval revision changed; refresh the operation.");
    expect(document.body.querySelector('[role="alertdialog"]')).not.toBeNull();

    await click(button(document.body, "Continue once"));
    expect(onDecision).toHaveBeenCalledTimes(2);
  });

  it("does not offer decisions for an approval that is no longer waiting", async () => {
    mounted = await mountDialog(makeProps({
      approval: makeApproval({ status: "completed" }),
    }));

    expect(document.body.textContent).toContain("no longer waiting for a limit decision");
    expect(document.body.textContent).not.toContain("Continue once");
    expect(document.body.textContent).not.toContain("Cancel request");
  });

  it("blocks one-time continuation for a hard limit and disables updates without a recommendation", async () => {
    mounted = await mountDialog(makeProps({
      approval: makeApproval({
        warnings: [{
          limit_id: "physical_gpu_capacity",
          label: "Physical GPU capacity",
          unit: "bytes",
          enforcement_mode: "hard_block",
          required_value: 4 * 1024 ** 3,
          threshold_value: 3 * 1024 ** 3,
          available_value: 3 * 1024 ** 3,
          setting_value: null,
        }],
      }),
    }));

    expect(button(document.body, "Continue once").disabled).toBe(true);
    expect(button(document.body, "Raise limit & continue").disabled).toBe(true);
  });
});

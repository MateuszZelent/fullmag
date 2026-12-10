// @vitest-environment jsdom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  LimitsBudgetPanel,
  type LimitsBudgetPanelProps,
  type WorkspaceLimit,
  type WorkspaceLimitsResource,
} from "./LimitsBudgetPanel";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const GiB = 1024 ** 3;

function makeLimit(overrides: Partial<WorkspaceLimit> = {}): WorkspaceLimit {
  return {
    id: "modal_artifact_bytes",
    category: "storage_artifacts",
    label: "Modal result size",
    description: "Maximum logical bytes in one modal result.",
    unit: "bytes",
    default_value: 2 * GiB,
    current_value: 2 * GiB,
    min_value: GiB,
    max_value: 8 * GiB,
    default_enforcement_mode: "allow_with_warning",
    allowed_enforcement_modes: ["allow_with_warning", "warn_and_ask", "hard_block"],
    enforcement_mode: "allow_with_warning",
    editable: true,
    allows_unlimited: true,
    requires_restart: false,
    scope: "workspace",
    ...overrides,
  };
}

function makePolicy(limits = [makeLimit()], revision = 4): WorkspaceLimitsResource {
  return { revision, limits, storage_free_bytes: 16 * GiB };
}

function makeProps(overrides: Partial<LimitsBudgetPanelProps> = {}): LimitsBudgetPanelProps {
  return {
    policy: makePolicy(),
    capacity: {
      storageFreeBytes: 16 * GiB,
      ramFreeBytes: null,
      gpus: [{ deviceIndex: 0, name: "GPU 0", freeBytes: 3 * GiB }],
    },
    onChange: async () => undefined,
    ...overrides,
  };
}

async function mountPanel(props: LimitsBudgetPanelProps) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => root.render(<LimitsBudgetPanel {...props} />));

  return {
    container,
    async rerender(nextProps: LimitsBudgetPanelProps) {
      await act(async () => root.render(<LimitsBudgetPanel {...nextProps} />));
    },
    async unmount() {
      await act(async () => root.unmount());
      container.remove();
    },
  };
}

async function click(element: HTMLElement) {
  await act(async () => {
    element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
  });
}

function setValue(element: HTMLInputElement | HTMLSelectElement, value: string) {
  const prototype = Object.getPrototypeOf(element) as object;
  const setter = Object.getOwnPropertyDescriptor(prototype, "value")?.set;
  setter?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
}

let mounted: Awaited<ReturnType<typeof mountPanel>> | undefined;

afterEach(async () => {
  await mounted?.unmount();
  mounted = undefined;
  document.body.replaceChildren();
});

describe("LimitsBudgetPanel", () => {
  it("groups settings and keeps unavailable capacity unknown", async () => {
    mounted = await mountPanel(makeProps({
      policy: makePolicy([
        makeLimit(),
        makeLimit({
          id: "physical_gpu_capacity",
          category: "gpu_memory",
          label: "Solver memory ceiling",
          unit: "bytes",
          current_value: null,
          default_value: null,
          enforcement_mode: "hard_block",
          default_enforcement_mode: "hard_block",
          editable: false,
          allows_unlimited: false,
          description: "The device allocator enforces this physical boundary.",
        }),
      ]),
    }));

    expect(mounted.container.textContent).toContain("Storage & artifacts");
    expect(mounted.container.textContent).toContain("GPU & memory");
    expect(mounted.container.textContent).toContain("Capacity unavailable");
    expect(mounted.container.textContent).not.toContain("0 B free");
    expect(mounted.container.textContent).toContain("Measured at runtime");
    expect(mounted.container.textContent).toContain("device allocator enforces this physical boundary");
    expect(mounted.container.querySelector("input[type=number]" )).not.toBeNull();
    expect(mounted.container.querySelectorAll("input[type=number]")).toHaveLength(1);
  });

  it("keeps an edited byte threshold through a revision and telemetry refresh, then saves bytes", async () => {
    const onChange = vi.fn(async () => undefined);
    const initial = makeProps({ onChange });
    mounted = await mountPanel(initial);
    const input = mounted.container.querySelector<HTMLInputElement>("input[type=number]");
    const save = Array.from(mounted.container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("Save changes"),
    );
    expect(input?.value).toBe("2");
    expect(save).toBeDefined();

    await act(async () => setValue(input!, "3"));
    await mounted.rerender({
      ...initial,
      policy: makePolicy([makeLimit()], 5),
      capacity: { storageFreeBytes: 15 * GiB, ramFreeBytes: 8 * GiB, gpus: [] },
    });

    expect(input?.value).toBe("3");
    const latestSave = Array.from(mounted.container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("Save changes"),
    );
    await click(latestSave!);

    expect(onChange).toHaveBeenCalledWith({
      kind: "set",
      id: "modal_artifact_bytes",
      value: 3 * GiB,
      enforcement_mode: "allow_with_warning",
    });

    await mounted.rerender({
      ...initial,
      policy: makePolicy([makeLimit({ current_value: 4 * GiB })], 7),
    });
    expect(input?.value).toBe("4");
  });

  it("keeps the exact RAM budget in bytes when changing only its enforcement", async () => {
    const onChange = vi.fn(async () => undefined);
    const bytes = 4 * GiB + 750;
    mounted = await mountPanel(makeProps({
      onChange,
      policy: makePolicy([makeLimit({
        id: "modal_host_ram_bytes",
        category: "gpu_memory",
        label: "Eigensolve RAM budget",
        current_value: bytes,
      })]),
    }));

    const input = mounted.container.querySelector<HTMLInputElement>("input[type=number]")!;
    expect(Number(input.value) * GiB).toBe(bytes);
    const mode = mounted.container.querySelector<HTMLSelectElement>("select")!;
    await act(async () => setValue(mode, "warn_and_ask"));
    const save = mounted.container.querySelector<HTMLButtonElement>("button[type=submit]")!;
    await click(save);

    expect(onChange).toHaveBeenCalledWith({
      kind: "set",
      id: "modal_host_ram_bytes",
      value: bytes,
      enforcement_mode: "warn_and_ask",
    });
  });

  it("shows range feedback only after interaction and retains the draft", async () => {
    mounted = await mountPanel(makeProps());
    const input = mounted.container.querySelector<HTMLInputElement>("input[type=number]")!;
    expect(mounted.container.textContent).not.toContain("Enter at least");

    await act(async () => {
      setValue(input, "0.5");
      input.focus();
      input.blur();
    });

    expect(mounted.container.textContent).toContain("Enter at least 1 GiB.");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(input.value).toBe("0.5");
  });

  it("keeps an editable hard-block policy editable and exposes the hard-block mode", async () => {
    mounted = await mountPanel(makeProps({
      policy: makePolicy([
        makeLimit({
          enforcement_mode: "hard_block",
          default_enforcement_mode: "allow_with_warning",
          editable: true,
          current_value: 3 * GiB,
          default_value: 2 * GiB,
        }),
      ]),
    }));

    expect(mounted.container.querySelector("input[type=number]")).not.toBeNull();
    expect(mounted.container.querySelector('option[value="hard_block"]')).not.toBeNull();
    expect(mounted.container.textContent).not.toContain("Hard limit rationale");
  });

  it("uses the allowed modes from the workspace policy", async () => {
    mounted = await mountPanel(makeProps({
      policy: makePolicy([makeLimit({
        id: "cudss_peak_vram_bytes",
        allowed_enforcement_modes: ["allow_with_warning", "warn_and_ask"],
        current_value: GiB,
      })]),
    }));

    expect(Array.from(mounted.container.querySelectorAll("select option"), (option) =>
      (option as HTMLOptionElement).value,
    )).toEqual(["allow_with_warning", "warn_and_ask"]);
  });

  it("dispatches per-row and global resets and suppresses duplicate requests", async () => {
    let resolveChange: (() => void) | undefined;
    const onChange = vi.fn(() => new Promise<void>((resolve) => { resolveChange = resolve; }));
    const second = makeLimit({
      id: "operation_elapsed_seconds",
      category: "timeouts",
      label: "Solve timeout",
      unit: "seconds",
      default_value: 60,
      current_value: 90,
      min_value: 1,
      max_value: 600,
    });
    mounted = await mountPanel(makeProps({
      policy: makePolicy([makeLimit({ current_value: 3 * GiB }), second]),
      onChange,
    }));

    const reset = Array.from(mounted.container.querySelectorAll("button")).find((button) =>
      button.textContent?.trim() === "Reset",
    );
    await click(reset!);
    await click(reset!);
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith({ kind: "reset", id: "modal_artifact_bytes" });

    await act(async () => resolveChange?.());
    const resetAll = Array.from(mounted.container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("Reset all"),
    );
    await click(resetAll!);
    expect(onChange).toHaveBeenLastCalledWith({ kind: "reset_all" });
    await act(async () => resolveChange?.());
  });
});

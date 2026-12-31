import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { DesktopWindowFrame } from "./DesktopWindowFrame";
import {
  notifyDesktopStartupStage,
  resetDesktopStartupHandoffForTests,
  revealDesktopWindow,
} from "../runtime/useDesktopWindow";
import {
  installSimulationPreparationTestDom,
  TestEvent,
  type TestElement,
} from "./simulationPreparationTestDom.test-support";

function Example() {
  return <DesktopWindowFrame><span>Original actions</span></DesktopWindowFrame>;
}

describe("desktop window frame", () => {
  let root: Root;
  let container: TestElement;
  let restore: () => void;
  let maximized: boolean;
  const invoke = vi.fn();
  const focusEvent = new Map<string, () => void>();
  const mount = () => act(async () => root.render(<Example />));
  const buttons = () => container.querySelectorAll("button");
  const names = () => buttons().map((button) => button.getAttribute("aria-label"));

  beforeEach(() => {
    resetDesktopStartupHandoffForTests();
    const dom = installSimulationPreparationTestDom();
    restore = dom.restore;
    container = dom.document.createElement("div");
    root = createRoot(container as unknown as HTMLDivElement);
    maximized = true;
    focusEvent.clear();
    invoke.mockReset().mockImplementation(async (_command, { action }) => {
      if (action === "toggle-maximize") maximized = !maximized;
      return { maximized };
    });
    Object.assign(window, {
      top: window,
      __TAURI__: { core: { invoke } },
      addEventListener: (name: string, handler: () => void) => focusEvent.set(name, handler),
      removeEventListener: (name: string) => focusEvent.delete(name),
    });
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    resetDesktopStartupHandoffForTests();
    restore();
  });

  it("preserves the server and browser tab strip without calling native code", async () => {
    expect(renderToStaticMarkup(<Example />)).toBe("<span>Original actions</span>");
    delete window.__TAURI__;
    await mount();
    expect(names()).toEqual([]);
    expect(container.textContent).toBe("Original actions");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("does not allow an embedded tab to attach controls", async () => {
    Object.assign(window, { top: {} });
    await mount();
    expect(invoke).not.toHaveBeenCalled();
    expect(names()).toEqual([]);
  });

  it("keeps the normal shell when an external or older host declines the command", async () => {
    invoke.mockRejectedValue(new Error("not permitted"));
    await mount();
    expect(invoke).toHaveBeenCalledOnce();
    expect(names()).toEqual([]);
    expect(container.textContent).toBe("Original actions");
  });

  it("provides named controls that can target only their own window", async () => {
    await mount();
    expect(names()).toEqual(["Minimize window", "Restore window", "Close window"]);
    const bar = container.querySelector('[role="toolbar"]');
    expect(bar?.getAttribute("focusgroup")).toBe("toolbar wrap");
    expect(bar?.getAttribute("aria-label")).toBe("Window controls");
    for (const button of buttons()) {
      expect(button.getAttribute("type")).toBe("button");
      expect(button.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    }
    await act(async () => buttons()[1]!.click());
    expect(names()[1]).toBe("Maximize window");
    await act(async () => buttons()[0]!.click());
    await act(async () => buttons()[2]!.click());
    expect(invoke.mock.calls).toEqual(["attach", "toggle-maximize", "minimize", "close"]
      .map((action) => ["desktop_window", { action }]));
  });

  it("moves only from the empty region and uses a double click for maximize or restore", async () => {
    await mount();
    const drag = container.querySelector("[data-desktop-window-drag]")!;
    const press = (target: TestElement, detail: number, button = 0) => {
      target.dispatchEvent(Object.assign(new TestEvent("mousedown", { bubbles: true }), { button, detail }));
    };
    await act(async () => {
      press(buttons()[2]!, 1);
      press(drag, 1, 2);
    });
    expect(invoke).toHaveBeenCalledOnce();
    await act(async () => press(drag, 2));
    expect(names()[1]).toBe("Maximize window");
    await act(async () => press(drag, 1));
    expect(invoke.mock.calls.slice(1)).toEqual([
      ["desktop_window", { action: "toggle-maximize" }],
      ["desktop_window", { action: "start-dragging" }],
    ]);
  });

  it("does not subscribe to the window if attach finishes after unmount", async () => {
    let finish!: (state: { maximized: boolean }) => void;
    invoke.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    await mount();
    expect(invoke).toHaveBeenCalledOnce();
    await act(async () => root.render(null));
    await act(async () => finish({ maximized: true }));
    expect(focusEvent.has("focus")).toBe(false);
    expect(focusEvent.has("resize")).toBe(false);
  });

  it("tracks window manager changes and removes listeners on unmount", async () => {
    await mount();
    maximized = false;
    await act(async () => focusEvent.get("focus")?.());
    expect(names()[1]).toBe("Maximize window");
    await act(async () => root.render(null));
    expect(focusEvent.has("focus")).toBe(false);
    expect(focusEvent.has("resize")).toBe(false);
  });

  it("keeps a single subscription during resize and cancels pending work on unmount", async () => {
    await mount();
    const resize = focusEvent.get("resize")!;
    const scheduled = vi.spyOn(window, "setTimeout");
    const cancelled = vi.spyOn(window, "clearTimeout");
    try {
      resize();
      const first = scheduled.mock.results.at(-1)?.value;
      expect(first).toBeDefined();
      resize();
      expect(cancelled).toHaveBeenCalledWith(first);
      const last = scheduled.mock.results.at(-1)?.value;
      await act(async () => buttons()[1]!.click());
      expect(focusEvent.get("resize")).toBe(resize);
      await act(async () => root.render(null));
      expect(cancelled).toHaveBeenCalledWith(last);
    } finally {
      scheduled.mockRestore();
      cancelled.mockRestore();
    }
  });

  it("retires custom controls only when the host confirms the system frame was restored", async () => {
    await mount();
    invoke.mockRejectedValueOnce(new Error("transient failure"));
    await act(async () => focusEvent.get("focus")?.());
    expect(names()).toHaveLength(3);
    expect(container.textContent).toContain("Window action unavailable");
    await act(async () => focusEvent.get("focus")?.());
    expect(container.textContent).not.toContain("Window action unavailable");

    invoke.mockRejectedValueOnce({ code: "system-frame-restored" });
    await act(async () => focusEvent.get("focus")?.());
    expect(names()).toEqual([]);
    expect(container.querySelector("[data-desktop-window-drag]")).toBeNull();
    expect(container.textContent).toBe("Original actions");
    expect(focusEvent.has("focus")).toBe(false);
    expect(focusEvent.has("resize")).toBe(false);
  });

  it("reverses horizontal navigation in an RTL window", async () => {
    await mount();
    const style = vi.spyOn(window, "getComputedStyle").mockReturnValue({ direction: "rtl" } as CSSStyleDeclaration);
    try {
      const keys = buttons();
      await act(async () => {
        keys[0]!.dispatchEvent(new TestEvent("keydown", { bubbles: true, key: "ArrowRight" }));
      });
      expect(document.activeElement).toBe(keys[2]);
    } finally {
      style.mockRestore();
    }
  });

  it("lets a native focusgroup own the tab stop and arrow keys", async () => {
    Object.defineProperty(HTMLElement.prototype, "focusGroup", { configurable: true, value: "" });
    try {
      await mount();
      const keys = buttons();
      const event = new TestEvent("keydown", { bubbles: true, key: "ArrowLeft" });
      await act(async () => { keys[0]!.dispatchEvent(event); });
      expect(event.defaultPrevented).toBe(false);
      expect(keys[2]!.tabIndex).not.toBe(-1);
    } finally {
      Reflect.deleteProperty(HTMLElement.prototype, "focusGroup");
    }
  });

  it("keeps a single tab stop with arrow and Home navigation when focusgroup is missing", async () => {
    await mount();
    const keys = buttons();
    expect(keys.map((button) => button.tabIndex)).toEqual([0, -1, -1]);
    const press = (index: number, key: string) => {
      keys[index]!.dispatchEvent(new TestEvent("keydown", { bubbles: true, key }));
    };
    await act(async () => press(0, "ArrowLeft"));
    expect(document.activeElement).toBe(keys[2]);
    await act(async () => press(2, "Home"));
    expect(document.activeElement).toBe(keys[0]);
  });

  it("forwards desktop startup stages and reveals the desktop window once (idempotently)", async () => {
    await notifyDesktopStartupStage("mounting-ui", 80, "Mounting Control Room…");
    await notifyDesktopStartupStage("loading-ui");
    await revealDesktopWindow();
    await revealDesktopWindow();
    // Late startup stages after reveal are suppressed.
    await notifyDesktopStartupStage("mounting-ui", 90, "Ignored after reveal");

    expect(invoke.mock.calls).toEqual([
      [
        "desktop_window",
        {
          action: "startup_stage",
          stage: "mounting-ui",
          progress: 80,
          label: "Mounting Control Room…",
        },
      ],
      [
        "desktop_window",
        {
          action: "startup_stage",
          stage: "loading-ui",
        },
      ],
      ["desktop_window", { action: "reveal" }],
    ]);
  });

  it("treats startup_stage and reveal as safe no-ops outside a top-level Tauri window", async () => {
    delete window.__TAURI__;
    await expect(notifyDesktopStartupStage("mounting-ui", 80)).resolves.toBeUndefined();
    await expect(revealDesktopWindow()).resolves.toBeUndefined();
    expect(invoke).not.toHaveBeenCalled();

    Object.assign(window, {
      top: {},
      __TAURI__: { core: { invoke } },
    });
    await expect(notifyDesktopStartupStage("mounting-ui", 80)).resolves.toBeUndefined();
    await expect(revealDesktopWindow()).resolves.toBeUndefined();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("swallows host rejections when older desktop hosts do not implement startup_stage or reveal", async () => {
    invoke.mockRejectedValue(new Error("unknown action"));
    await expect(notifyDesktopStartupStage("mounting-ui", 80)).resolves.toBeUndefined();
    await expect(revealDesktopWindow()).resolves.toBeUndefined();
    expect(invoke).toHaveBeenCalledTimes(2);
  });
});

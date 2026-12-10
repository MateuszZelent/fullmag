// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { liveChartsUiStore, resetLiveChartsUiStoreForTests } from "../liveChartsUiStore";
import { LiveChartsDataExplorer } from "./LiveChartsDataExplorer";

async function press(key: string) {
  await act(async () => {
    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    // Radix schedules focus on the next task when opening or closing a menu.
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  });
}

async function openArrangementMenu(trigger: HTMLButtonElement) {
  await vi.waitFor(() => expect(trigger.getAttribute("aria-expanded")).toBe("false"));
  trigger.focus();
  await press("Enter");
  await vi.waitFor(() => {
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    const menuId = trigger.getAttribute("aria-controls");
    const menu = menuId ? document.getElementById(menuId) : null;
    expect(menu?.querySelector('[role="menuitem"]')).toBeTruthy();
  });
}

async function focusMenuItem(label: string) {
  const itemCount = document.querySelectorAll('[role="menuitem"]').length;
  for (let index = 0; index <= itemCount; index += 1) {
    if (document.activeElement?.textContent === label) return;
    await press("ArrowDown");
  }
  throw new Error(`Could not reach ${label} with the keyboard`);
}

it("exchanges two chart windows by keyboard and restores focus to the layout action", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  resetLiveChartsUiStoreForTests();
  const host = document.createElement("div");
  host.className = "fm-workspace-body";
  document.body.appendChild(host);
  const stage = document.createElement("div");
  stage.className = "fm-lc-stage";
  stage.dataset.snapWindows = JSON.stringify(["mag", "energy", "conv"]);
  const panel = document.createElement("div");
  host.append(stage, panel);
  const root = createRoot(panel);
  let onStageResize = () => { throw new Error("Missing stage resize observer"); };
  vi.stubGlobal("ResizeObserver", class {
    constructor(private readonly callback: () => void) {}
    observe(element: Element) { if (element === stage) onStageResize = this.callback; }
    unobserve() {}
    disconnect() {}
  });
  try {
    liveChartsUiStore.setLeftTab("windows");
    await act(async () => { root.render(<LiveChartsDataExplorer />); });
    const trigger = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Arrange Magnetization");
    if (!trigger) throw new Error("Missing keyboard layout action for Magnetization");
    await openArrangementMenu(trigger);
    const menuItem = (label: string) => {
      const match = Array.from(document.querySelectorAll('[role="menuitem"]')).find((item) => item.textContent === label);
      if (!match) throw new Error(`Missing menu item: ${label}`);
      return match;
    };
    expect(menuItem("Bottom right").getAttribute("aria-disabled")).toBe("true");
    expect(menuItem("Bottom left").getAttribute("aria-disabled")).toBe(null);
    await act(async () => {
      stage.style.setProperty("--fm-lc-stacked-tiles", "1");
      onStageResize();
    });
    expect(menuItem("Top left").getAttribute("aria-disabled")).toBe("true");
    await act(async () => { stage.dataset.snapWindows = JSON.stringify(["mag", "energy"]); });
    expect(menuItem("Relative to Convergence").getAttribute("aria-disabled")).toBe("true");
    await focusMenuItem("Relative to Energies");
    await press("ArrowRight");
    expect(menuItem("Place to the left").getAttribute("aria-disabled")).toBe("true");
    expect(menuItem("Place above").getAttribute("aria-disabled")).toBe(null);
    await focusMenuItem("Swap positions");
    await press("Enter");
    expect(liveChartsUiStore.getSnapshot().paneOrder.slice(0, 2)).toEqual(["energy", "mag"]);
    await vi.waitFor(() => expect(document.activeElement).toBe(trigger));

    // Another workspace's stage cannot authorize this panel's placements.
    const foreign = document.createElement("div");
    foreign.className = "fm-workspace-body";
    host.append(foreign);
    foreign.append(stage);
    await openArrangementMenu(trigger);
    expect(menuItem("Full screen").getAttribute("aria-disabled")).toBe("true");
    await press("Escape");

    // A second local stage appearing after the menu opened invalidates even a previously enabled action.
    host.prepend(stage);
    await openArrangementMenu(trigger);
    expect(menuItem("Full screen").getAttribute("aria-disabled")).toBe(null);
    host.append(stage.cloneNode());
    await focusMenuItem("Full screen");
    await press("Enter");
    expect(liveChartsUiStore.getSnapshot().focusedWindowId).toBe(null);
  } finally {
    await act(async () => { root.unmount(); });
    host.remove();
    resetLiveChartsUiStoreForTests();
    vi.unstubAllGlobals();
  }
});

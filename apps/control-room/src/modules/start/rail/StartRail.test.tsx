// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import { isProjectWorkspaceCommand } from "@/kernel/commands/projectWorkspaceCommandPolicy";
import { homeView } from "@/kernel/layout/homeView";
import { microLabModule } from "@/kernel/remote/microLabModule";

import { registerMicroLabNavigation } from "../model/startCommands";
import { startScreenStore } from "../model/startScreenState";
import { StartRail } from "./StartRail";

it("renders semantic <a href> links in normal Tab order and keeps MicroLab opt-in gating, shortcuts, and modified clicks intact", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  microLabModule.setEnabled(false);
  homeView.resetForTests();
  startScreenStore.resetForTests();

  const registry = new CommandRegistry();
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const detach = startScreenStore.attach({
    createProblemDisabledReason: null,
    disabledReason: () => null,
    isEnabled: () => true,
    execute: async () => ({ status: "completed" }),
  });
  const unregister = registerMicroLabNavigation(registry);
  const run = vi.fn();
  const id = "start.section.microlab";
  const link = (key: string) =>
    host.querySelector<HTMLAnchorElement>(`a.fm-start-rail__item[data-section="${key}"]`);

  try {
    await act(async () => root.render(<StartRail section="home" onRunCommand={run} />));
    expect(link("home")?.getAttribute("href")).toBe("/home");
    expect(link("home")?.getAttribute("aria-current")).toBe("page");
    expect(link("templates")?.getAttribute("href")).toBe("/home/templates");
    expect(link("templates")?.getAttribute("aria-current")).toBeNull();
    // Normal Tab order per MWG navbar: no roving tabIndex="-1" and no title-only tooltip reliance.
    for (const anchor of host.querySelectorAll("a.fm-start-rail__item")) {
      expect(anchor.getAttribute("tabindex")).toBeNull();
      expect(anchor.getAttribute("title")).toBeNull();
    }

    // Opt-in default: MicroLab link & command hidden while disabled.
    expect(link("microlab")).toBeNull();
    expect(registry.get(id)).toBeUndefined();
    startScreenStore.setSection("microlab");
    expect(startScreenStore.getSnapshot().section).toBe("home");

    // Modified Ctrl+Click lets browser open a new tab without intercepting as SPA command.
    let sawUnpreventedModifiedClick = false;
    const stopJsdomNavigation = (event: Event) => {
      sawUnpreventedModifiedClick = !event.defaultPrevented;
      event.preventDefault();
    };
    host.addEventListener("click", stopJsdomNavigation);
    await act(async () => {
      link("templates")!.dispatchEvent(
        new MouseEvent("click", {
          bubbles: true,
          button: 0,
          cancelable: true,
          ctrlKey: true,
        }),
      );
    });
    host.removeEventListener("click", stopJsdomNavigation);
    expect(sawUnpreventedModifiedClick).toBe(true);
    expect(run).not.toHaveBeenCalled();

    // Plain left-click intercepts default navigation and runs the SPA command.
    let plainClickPrevented = false;
    await act(async () => {
      const plainClick = new MouseEvent("click", {
        bubbles: true,
        button: 0,
        cancelable: true,
      });
      link("templates")!.dispatchEvent(plainClick);
      plainClickPrevented = plainClick.defaultPrevented;
    });
    expect(plainClickPrevented).toBe(true);
    expect(run).toHaveBeenCalledWith("start.section.templates");

    // Enabling MicroLab exposes /home/microlab link and Ctrl+6 command.
    await act(async () => microLabModule.setEnabled(true));
    expect(link("microlab")?.getAttribute("href")).toBe("/home/microlab");
    expect(link("microlab")?.getAttribute("aria-keyshortcuts")).toBe("Control+6");
    expect(registry.get(id)?.shortcut).toBe("Ctrl+6");

    run.mockClear();
    await act(async () => {
      link("microlab")!.dispatchEvent(
        new MouseEvent("click", { bubbles: true, button: 0, cancelable: true }),
      );
    });
    expect(run).toHaveBeenCalledWith(id);
    expect(isProjectWorkspaceCommand(id)).toBe(true);

    await registry.execute(id, { source: "palette" });
    expect(startScreenStore.getSnapshot().section).toBe("microlab");

    // Toggling MicroLab off hides the rail link & unregisters command, returning to Home.
    await act(async () => microLabModule.setEnabled(false));
    expect(link("microlab")).toBeNull();
    expect(registry.get(id)).toBeUndefined();
    expect(startScreenStore.getSnapshot().section).toBe("home");

    await act(async () => microLabModule.setEnabled(true));
    expect(startScreenStore.getSnapshot().section).toBe("home");
    unregister();
    expect(registry.get(id)).toBeUndefined();
  } finally {
    await act(async () => root.unmount());
    unregister();
    detach();
    microLabModule.setEnabled(false);
    homeView.resetForTests();
    startScreenStore.resetForTests();
    host.remove();
    vi.unstubAllGlobals();
  }
});

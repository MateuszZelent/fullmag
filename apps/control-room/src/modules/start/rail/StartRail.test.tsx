// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { CommandRegistry } from "@/kernel/commands/CommandRegistry";
import { isProjectWorkspaceCommand } from "@/kernel/commands/projectWorkspaceCommandPolicy";
import { microLabModule } from "@/kernel/remote/microLabModule";

import { registerMicroLabNavigation } from "../model/startCommands";
import { startScreenStore } from "../model/startScreenState";
import { StartRail } from "./StartRail";

it("keeps the rail, keyboard navigation, command palette and current section in step with activation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const registry = new CommandRegistry();
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const detach = startScreenStore.attach({
    createProblemDisabledReason: null, disabledReason: () => null,
    isEnabled: () => true, execute: async () => ({ status: "completed" }),
  });
  const unregister = registerMicroLabNavigation(registry);
  const run = vi.fn();
  const id = "start.section.microlab";
  const button = (key: string) => host.querySelector<HTMLButtonElement>(`[data-section="${key}"]`);
  const arrow = () => document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", {
    key: "ArrowDown", bubbles: true, cancelable: true,
  }));
  try {
    await act(async () => root.render(<StartRail section="home" onRunCommand={run} />));
    expect(button("microlab")).toBeNull();
    expect(registry.get(id)).toBeUndefined();
    startScreenStore.setSection("microlab");
    expect(startScreenStore.getSnapshot().section).toBe("home");
    button("analyze")!.focus();
    arrow();
    expect(document.activeElement).toBe(button("learn"));
    await act(async () => microLabModule.setEnabled(true));
    button("analyze")!.focus();
    arrow();
    expect(document.activeElement).toBe(button("microlab"));
    button("microlab")!.click();
    expect(run).toHaveBeenCalledWith(id);
    expect(isProjectWorkspaceCommand(id)).toBe(true);
    await registry.execute(id, { source: "palette" });
    expect(startScreenStore.getSnapshot().section).toBe("microlab");
    await act(async () => microLabModule.setEnabled(false));
    expect(button("microlab")).toBeNull();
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
    host.remove();
    vi.unstubAllGlobals();
  }
});

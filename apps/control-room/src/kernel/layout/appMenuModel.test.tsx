import { describe, expect, it } from "vitest";

import { MAIN_MENUS } from "./appMenuModel";
import { SHELL_COMMANDS } from "./shellCommands";

describe("appMenuModel View -> Split View menu", () => {
  it("exposes all five split-screen commands declaratively under View -> Split View", () => {
    const viewMenu = MAIN_MENUS.find((menu) => menu.id === "view");
    expect(viewMenu).toBeDefined();

    const splitSubmenu = viewMenu?.children?.find(
      (node) => node.id === "view.split",
    );
    expect(splitSubmenu).toMatchObject({
      id: "view.split",
      label: "Split View",
    });

    const splitIds = splitSubmenu?.children?.map((item) => item.id);
    expect(splitIds).toEqual([
      "workspace.split-beside",
      "workspace.split-below",
      "workspace.split-swap",
      "workspace.split-flip",
      "workspace.split-close",
    ]);

    const shellIds = new Set(
      SHELL_COMMANDS.filter((cmd) => cmd.group !== "workspace-placeholder").map(
        (cmd) => cmd.id,
      ),
    );
    for (const id of splitIds ?? []) {
      expect(shellIds.has(id)).toBe(true);
    }

    // Existing View menu items remain intact.
    const viewChildIds = new Set(viewMenu?.children?.map((node) => node.id));
    expect(viewChildIds.has("workspace.view-3d")).toBe(true);
    expect(viewChildIds.has("workspace.fullscreen-toggle")).toBe(true);
    expect(viewChildIds.has("panels")).toBe(true);
    expect(viewChildIds.has("workspace.visualization-settings")).toBe(true);
  });
});

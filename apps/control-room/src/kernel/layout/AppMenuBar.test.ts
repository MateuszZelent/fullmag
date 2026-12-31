import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import {
  MAIN_MENUS,
  QUICK_ACTIONS,
  type AppMenuNode,
} from "./appMenuModel";
import { SHELL_COMMANDS } from "./shellCommands";

const headerCss = readFileSync(
  join(process.cwd(), "src/design/styles/header.css"),
  "utf8",
);

describe("AppMenuBar CSS contract", () => {
  it("defines all required fm-header classes", () => {
    expect(headerCss).toContain(".fm-header");
    expect(headerCss).toContain(".fm-header__brand");
    expect(headerCss).toContain(".fm-header__logo");
    expect(headerCss).toContain(".fm-header__title");
    expect(headerCss).toContain(".fm-header__nav");
    expect(headerCss).toContain(".fm-header__nav-item");
    expect(headerCss).toContain(".fm-header__quick-actions");
    expect(headerCss).toContain(".fm-header__search");
    expect(headerCss).toContain(".fm-header__run-controls");
    expect(headerCss).toContain(".fm-header__action-btn");
    expect(headerCss).toContain(".fm-header__project-status");
    expect(headerCss).toContain(".fm-header__fullscreen-toggle");
    expect(headerCss).toContain("-webkit-app-region: drag");
    // Local API indicator moved to the discreet bottom status bar.
    expect(headerCss).not.toContain(".fm-header__session-indicator");
  });

  it("uses only fm-prefixed classes and token variables, no hardcoded colors", () => {
    // All class selectors should use fm- prefix
    const classSelectors = headerCss.match(/\.[a-z][a-z0-9_-]*/g) || [];
    for (const selector of classSelectors) {
      expect(selector).toMatch(/^\.fm-/);
    }

    // Should use token variables, not hardcoded colors
    expect(headerCss).not.toMatch(/#[0-9a-f]{3,8}/i);
  });
});

describe("app menu command model", () => {
  function flattenMenuIds(nodes: AppMenuNode[]): string[] {
    return nodes.flatMap((node) => [
      node.id,
      ...(node.children ? flattenMenuIds(node.children) : []),
    ]);
  }

  it("does not expose disabled placeholder commands in primary menus", () => {
    const placeholderIds = new Set<string>();
    for (const command of SHELL_COMMANDS) {
      if (command.group === "workspace-placeholder") {
        placeholderIds.add(command.id);
      }
    }
    const exposedIds = [
      ...flattenMenuIds(MAIN_MENUS),
      ...QUICK_ACTIONS.map((action) => action.id),
    ].filter((id) => placeholderIds.has(id));

    expect(exposedIds).toEqual([]);
  });

  it("keeps project Open separate from runtime state restore", () => {
    const fileMenu = MAIN_MENUS.find((menu) => menu.id === "file");
    expect(fileMenu?.children?.some((item) => item.id === "workspace.new-project")).toBe(true);
    const openItem = fileMenu?.children?.find(
      (item) => item.shortcut === "Ctrl+O",
    );

    expect(openItem).toMatchObject({
      id: "workspace.open-project",
      label: "Open Project",
    });
    expect(
      SHELL_COMMANDS.some((command) => command.id === "workspace.open-project"),
    ).toBe(true);
    const restoreItem = fileMenu?.children?.find(
      (item) => item.id === "study.import-state",
    );
    expect(restoreItem).toMatchObject({
      label: "Restore Runtime State",
      shortcut: "Ctrl+Shift+O",
    });
  });

  it("offers Compute Study in Study without a keyboard shortcut", () => {
    const study = MAIN_MENUS.find((menu) => menu.label === "Study");
    const compute = study?.children?.find((item) => item.id === "study.run");
    expect(compute?.label).toBe("Compute Study");
    expect(compute?.shortcut).toBeUndefined();
  });

  it("exposes Live preparation as a distinct Study menu command", () => {
    const simulationMenu = MAIN_MENUS.find((menu) => menu.id === "simulation");
    expect(simulationMenu?.children).toContainEqual(
      expect.objectContaining({
        id: "study.prepare-live",
        label: "Prepare Live Study",
      }),
    );
  });

  it("exposes the solver profiler toggle from the Tools menu", () => {
    const toolsMenu = MAIN_MENUS.find((menu) => menu.id === "tools");
    const profilerItem = toolsMenu?.children?.find(
      (item) => item.id === "diagnostics.toggle-solver-profiler",
    );

    expect(profilerItem).toMatchObject({
      checkable: true,
      label: "Solver Profiler",
    });
  });

  it("exposes the diagnostic recorder from the Tools menu through the thread-manager alias", () => {
    const toolsMenu = MAIN_MENUS.find((menu) => menu.id === "tools");
    const threadManagerItem = toolsMenu?.children?.find(
      (item) => item.id === "tools.thread-manager",
    );

    expect(threadManagerItem).toMatchObject({
      label: "Diagnostic Recorder",
    });
  });

  it("exposes the material library from the Tools menu", () => {
    const toolsMenu = MAIN_MENUS.find((menu) => menu.id === "tools");
    const materialLibraryItem = toolsMenu?.children?.find(
      (item) => item.id === "tools.material-library",
    );

    expect(materialLibraryItem).toMatchObject({
      label: "Material database",
    });
  });

  it("exposes the field data preview from the Tools menu", () => {
    const toolsMenu = MAIN_MENUS.find((menu) => menu.id === "tools");
    const dataPreviewItem = toolsMenu?.children?.find(
      (item) => item.id === "tools.data-preview",
    );

    expect(dataPreviewItem).toMatchObject({
      label: "Data Preview",
    });
  });

  it("exposes communication controls from the Tools menu", () => {
    const toolsMenu = MAIN_MENUS.find((menu) => menu.id === "tools");
    const communicationItem = toolsMenu?.children?.find(
      (item) => item.id === "tools.communication",
    );

    expect(communicationItem).toMatchObject({
      label: "Communication",
    });
  });

  it("exposes Script View from the Tools menu", () => {
    const toolsMenu = MAIN_MENUS.find((menu) => menu.id === "tools");
    const scriptViewItem = toolsMenu?.children?.find(
      (item) => item.id === "workspace.script-view",
    );

    expect(scriptViewItem).toMatchObject({
      label: "Script View",
    });
  });

  it("exposes Full Screen Mode as a checkable View menu command", () => {
    const viewMenu = MAIN_MENUS.find((menu) => menu.id === "view");
    const fullscreenItem = viewMenu?.children?.find(
      (item) => item.id === "workspace.fullscreen-toggle",
    );

    expect(fullscreenItem).toMatchObject({
      checkable: true,
      label: "Full Screen Mode",
      shortcut: "Alt+Shift+F",
    });
  });

  it("exposes Light, System, and Dark options under View -> Color Theme", () => {
    const viewMenu = MAIN_MENUS.find((menu) => menu.id === "view");
    const themeSubmenu = viewMenu?.children?.find(
      (item) => item.id === "view.theme",
    );

    expect(themeSubmenu).toMatchObject({
      id: "view.theme",
      label: "Color Theme",
    });
    expect(themeSubmenu?.children?.map((item) => item.id)).toEqual([
      "theme.light",
      "theme.system",
      "theme.dark",
    ]);
    expect(themeSubmenu?.children?.every((item) => item.checkable)).toBe(true);
  });

  it("exposes Readiness & Mesh Helper from the Study menu", () => {
    const simulationMenu = MAIN_MENUS.find((menu) => menu.id === "simulation");
    expect(simulationMenu?.children).toContainEqual(
      expect.objectContaining({
        id: "tools.readiness-helper",
        label: "Readiness & Mesh Helper",
      }),
    );
  });

  it("exposes Compute Engine configuration from the Study menu", () => {
    const simulationMenu = MAIN_MENUS.find((menu) => menu.id === "simulation");
    expect(simulationMenu?.children).toContainEqual(
      expect.objectContaining({
        id: "simulation.compute-engine",
        label: "Compute Engine…",
        shortcut: "Ctrl+Shift+E",
      }),
    );
    expect(
      SHELL_COMMANDS.some((command) => command.id === "simulation.compute-engine"),
    ).toBe(true);
  });
});

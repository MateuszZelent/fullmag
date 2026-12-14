import type { ModuleManifest } from "@/kernel/types";

import {
  buildExplorerTree,
  collectExplorerNodeIds,
} from "./builders/buildModelTree";
import {
  collapseExplorerNodes,
  expandExplorerNodes,
  explorerStore,
  setExplorerActiveTab,
} from "./explorerStore";
import type { ExplorerTabId } from "./explorerTypes";

const VALID_EXPLORER_TABS = new Set<ExplorerTabId>([
  "model",
  "resources",
  "results",
  "live-charts",
  "jobs",
  "diagnostics",
  "helper",
  "errors",
  "script-outline",
  "session-files",
]);

function currentTabNodeIds(): string[] {
  const tabId = explorerStore.getSnapshot().activeTab;
  return collectExplorerNodeIds(buildExplorerTree(tabId));
}

export const explorerManifest: ModuleManifest = {
  id: "explorer",
  title: "Explorer",
  version: "0.1.0",
  slots: ["panel-left"],
  component: () => import("./ExplorerModule"),
  contributes: {
    commands: [
      {
        id: "explorer.expand-all",
        title: "Expand Explorer",
        group: "explorer",
        category: "Explorer",
        scope: "workspace",
        run: () => {
          const tabId = explorerStore.getSnapshot().activeTab;
          expandExplorerNodes(tabId, currentTabNodeIds());
          return { status: "completed" };
        },
      },
      {
        id: "explorer.collapse-all",
        title: "Collapse Explorer",
        group: "explorer",
        category: "Explorer",
        scope: "workspace",
        run: () => {
          const tabId = explorerStore.getSnapshot().activeTab;
          collapseExplorerNodes(tabId, currentTabNodeIds());
          return { status: "completed" };
        },
      },
      {
        id: "explorer.activate-tab",
        title: "Activate Explorer Tab",
        group: "explorer",
        category: "Explorer",
        scope: "workspace",
        run: (ctx) => {
          const input = ctx.input as { tab?: unknown } | undefined;
          const tab =
            typeof input?.tab === "string" &&
            VALID_EXPLORER_TABS.has(input.tab as ExplorerTabId)
              ? (input.tab as ExplorerTabId)
              : null;
          if (!tab) return { status: "failed", message: "Invalid explorer tab" };
          setExplorerActiveTab(tab);
          ctx.layout?.setPanelVisible("left", true);
          return { status: "completed" };
        },
      },
      {
        id: "explorer.open-session-files",
        title: "Open Session Files",
        group: "explorer",
        category: "Explorer",
        scope: "global",
        run: (ctx) => {
          setExplorerActiveTab("session-files");
          ctx.layout?.setPanelVisible("left", true);
          return { status: "completed" };
        },
      },
      {
        id: "workspace.toggle-left-panel",
        title: "Toggle Explorer Panel",
        group: "workspace",
        category: "Window",
        scope: "workspace",
        run: (ctx) => {
          ctx.layout?.togglePanel("left");
          return { status: "completed" };
        },
      },
    ],
  },
  emits: ["workspace:selection-changed"],
};

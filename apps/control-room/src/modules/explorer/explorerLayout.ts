import type { ExplorerStoreState } from "./explorerStore";
import { EXPLORER_TABS } from "./explorerTabs";

export function readExplorerLayout(key: string) {
  try {
    const saved = JSON.parse(window.sessionStorage.getItem(key) ?? "null");
    if (typeof saved?.filterText !== "string" || typeof saved.activeTab !== "string" ||
        !(saved.nodeId === null || typeof saved.nodeId === "string")) return null;
    const expandedIds = {} as ExplorerStoreState["expandedIds"];
    for (const { id } of EXPLORER_TABS) {
      const ids = saved.expandedIds?.[id];
      if (!Array.isArray(ids) || !ids.every((item) => typeof item === "string")) return null;
      expandedIds[id] = new Set<string>(ids);
    }
    return {
      expandedIds,
      filterText: saved.filterText as string,
      nodeId: saved.nodeId as string | null,
      activeTab: saved.activeTab as string,
    };
  } catch {
    return null;
  }
}

export function saveExplorerLayout(key: string, state: ExplorerStoreState, nodeId: string | null) {
  try {
    const expandedIds = Object.fromEntries(
      EXPLORER_TABS.map(({ id }) => [id, [...state.expandedIds[id]]]),
    );
    window.sessionStorage.setItem(key, JSON.stringify({
      expandedIds, filterText: state.filterText, activeTab: state.activeTab, nodeId,
    }));
  } catch {
    // Layout preferences are optional when storage is blocked or full.
  }
}

export function readExplorerPosition(key: string): { top: number; nodeId: string | null } | null {
  try {
    const saved = JSON.parse(window.sessionStorage.getItem(key) ?? "null");
    if (!Number.isFinite(saved?.top) || saved.top < 0 ||
        !(saved.nodeId === null || typeof saved.nodeId === "string")) return null;
    return { top: saved.top, nodeId: saved.nodeId };
  } catch {
    return null;
  }
}

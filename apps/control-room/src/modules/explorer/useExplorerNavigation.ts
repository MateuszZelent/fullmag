"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useSyncExternalStore } from "react";

import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import { workspaceNavigation, type ExplorerRestore } from "@/kernel/layout/workspaceNavigation";
import { sessionRequestScopeKey, type SessionResourceIdentity } from "@/kernel/resources/sessionResourceIdentity";
import type { ResourceStatus } from "@/kernel/resources/resourceTypes";
import type { KernelApi } from "@/kernel/types";

import { readExplorerLayout, saveExplorerLayout } from "./explorerLayout";
import { findExplorerNodePath, publishExplorerNodePath } from "./explorerNodePath";
import { selectionFromExplorerNode } from "./explorerSelection";
import { expandExplorerNodes, explorerStore, revealExplorerNode, setExplorerActiveTab } from "./explorerStore";
import { EXPLORER_TABS } from "./explorerTabs";
import type { ExplorerNode, ExplorerTabId } from "./explorerTypes";

function tab(value: string): ExplorerTabId {
  return EXPLORER_TABS.find((entry) => entry.id === value)?.id ?? "model";
}

function sourceTree(nodeId: string | null): ExplorerTabId {
  const prefix = nodeId?.split(":", 1)[0];
  return prefix === "results" || prefix === "jobs" || prefix === "resources" || prefix === "diagnostics"
    ? prefix : "model";
}

// The builders use positional fallbacks for legacy operands and stages without an authored ID.
function needsSceneRevision(nodeId: string | null): boolean {
  return !!nodeId && (
    /^model:physics:(mechanical|electric)-bcs:\d+$/.test(nodeId) ||
    /^model:study:stages:stage:(?:scene-stage-|stage[-_])?\d+(:|$)/.test(nodeId) ||
    (nodeId.startsWith("model:object:") && nodeId.includes(":geometry:") && /:op:\d+(:|$)/.test(nodeId))
  );
}

export function explorerResourceLoading(resource: { status: ResourceStatus; refreshError?: Error | null }) {
  // Disabled, optional resources stay idle. A failed refresh has already settled.
  return resource.status === "loading" || (resource.status === "stale" && !resource.refreshError);
}

export function useExplorerNavigation(
  kernel: KernelApi,
  activeTab: ExplorerTabId,
  identity: SessionResourceIdentity | null,
  scopeKey: string | null,
) {
  const nav = workspaceNavigation(kernel);
  const readTarget = useCallback(() => nav.getSnapshot().restore, [nav]);
  const target = useSyncExternalStore(nav.subscribe, readTarget, readTarget);
  const live = useWorkspaceSessionMode() === "live-session";
  const confirmed = live && identity !== null && sessionRequestScopeKey(identity) === scopeKey;
  const request = confirmed && target?.sessionId === identity.sessionId ? target : null;
  const left = request ? tab(request.left) : activeTab;
  // While a background tree is needed for the Inspector, only build that tree.
  // Never publish that intermediate tree as a change of the visible left panel.
  const treeTab = request?.nodeId ? tab(request.tree) : left;

  // Hydrate the tree before the passive URL effects expand the selected path.
  // Limit collapse preservation to the matching initial request. Back/Forward
  // and later links must still reveal their targets.
  const layoutScope = confirmed ? scopeKey : null;
  const layoutRequest = useRef<number | null>(null);
  useLayoutEffect(() => {
    layoutRequest.current = null;
    if (!layoutScope) return;
    const key = `fullmag.explorer.layout.v1:${layoutScope}`;
    const saved = readExplorerLayout(key);
    explorerStore.restoreLayout(layoutScope, saved);
    const initial = nav.getSnapshot().restore;
    if (saved && initial && initial.nodeId === saved.nodeId && initial.left === saved.activeTab) {
      layoutRequest.current = initial.id;
    }

    const save = () => {
      if (nav.getSnapshot().restore) return;
      saveExplorerLayout(key, explorerStore.getSnapshot(), kernel.selection.get().nodeId);
    };
    window.addEventListener("pagehide", save);
    return () => {
      window.removeEventListener("pagehide", save);
      save();
    };
  }, [kernel, layoutScope, nav]);

  useEffect(() => {
    if (!request || nav.getSnapshot().restore?.id !== request.id) return;
    if (explorerStore.getSnapshot().activeTab !== left) setExplorerActiveTab(left);
    return explorerStore.subscribe(() => {
      if (explorerStore.getSnapshot().activeTab !== left) nav.cancelRestore(request.id);
    });
  }, [left, nav, request]);

  return {
    activeTab, confirmed, kernel, layoutRequest, left, nav, request, scopeKey, treeTab,
    pending: live && target !== null,
  };
}

function objectRootPath(baseNodes: readonly ExplorerNode[], nodeId: string) {
  if (!nodeId.startsWith("model:object:")) return null;
  const path = findExplorerNodePath(baseNodes, "model:objects");
  const matches = path?.at(-1)?.children?.filter((entry) =>
    entry.kind === "object.root" && nodeId.startsWith(entry.id + ":"),
  );
  return path && matches?.length === 1 ? [...path, matches[0]] : null;
}

function resolveTarget(
  request: ExplorerRestore,
  baseNodes: readonly ExplorerNode[],
  sceneRevision: string | null,
  resultsRunId: string | null,
) {
  if (!request.nodeId) return null;
  if (needsSceneRevision(request.nodeId) && (!sceneRevision || sceneRevision !== request.revision)) return null;
  if (request.tree === "results" && request.run && request.run !== resultsRunId) return null;
  // A vanished object child can still reveal its unambiguous owner. Never
  // reuse the Inspector reconciliation fallback to an unrelated family root.
  const path = findExplorerNodePath(baseNodes, request.nodeId) ?? objectRootPath(baseNodes, request.nodeId);
  const node = path?.at(-1);
  if (!path || !node || node.selectable === false) return null;
  const selection = selectionFromExplorerNode(node);
  const selected = request.selected;
  if (selected?.length) {
    if ((node.kind !== "object.root" && node.kind !== "object.geometry") ||
        !node.objectId || !selected.includes(node.objectId)) return null;
    const objects = findExplorerNodePath(baseNodes, "model:objects")?.at(-1)?.children ?? [];
    const ids = new Set(objects.filter((entry) => entry.kind === "object.root").map((entry) => entry.objectId));
    if (selected.some((id) => !ids.has(id))) return null;
  }
  return {
    ancestors: path.slice(0, -1).map((entry) => entry.id),
    nodeId: node.id,
    selection: selected?.length ? { ...selection, selectedObjectIds: selected } : selection,
  };
}

interface ExplorerSelectionState {
  baseNodes: readonly ExplorerNode[];
  loading: boolean;
  onSelectionRestored?: (nodeId: string | null, restoredPath: string[] | null) => void;
  sceneRevision: string | null;
  selectedNodeId: string | null;
  resultsRunId?: string | null;
  resultContextRunId?: string | null;
}

export function useExplorerSelectionNavigation(
  route: ReturnType<typeof useExplorerNavigation>,
  {
    baseNodes, loading, onSelectionRestored, sceneRevision, selectedNodeId,
    resultsRunId = null, resultContextRunId = null,
  }: ExplorerSelectionState,
) {
  const { activeTab, confirmed, kernel, layoutRequest, left, nav, request, scopeKey, treeTab } = route;
  const pinned = useRef<{ key: string; revision: string | null } | null>(null);
  const applying = useRef(false);

  useEffect(() => {
    if (!request) return;
    return kernel.selection.subscribe((next) => {
      if (!applying.current && next.moduleSource !== "workspace") nav.cancelRestore(request.id);
    });
  }, [kernel, nav, request]);

  useEffect(() => {
    if (!confirmed || kernel.api.getSessionScopeKey() !== scopeKey ||
        nav.getSnapshot().restore?.id !== request?.id) return;
    if (!request) {
      if (kernel.selection.get().nodeId !== selectedNodeId) return;
      const tree = sourceTree(selectedNodeId);
      const key = JSON.stringify([scopeKey, selectedNodeId]);
      // A newer scene revision must not silently rebind an old index.
      if (pinned.current?.key !== key) {
        pinned.current = { key, revision: needsSceneRevision(selectedNodeId) ? sceneRevision : null };
      }
      const run = tree === "results" || activeTab === "results" ? resultContextRunId : null;
      nav.publishExplorer({ left: activeTab, tree, revision: pinned.current.revision, ...(run ? { run } : {}) });
      return;
    }
    if (activeTab !== left || (request.nodeId && loading)) return;
    const target = resolveTarget(request, baseNodes, sceneRevision, resultsRunId);
    applying.current = true;
    try {
      if (target) kernel.selection.set(target.selection, "explorer");
      else kernel.selection.clear("explorer");
    } finally {
      applying.current = false;
    }
    if (nav.getSnapshot().restore?.id !== request.id) return;
    const nodeId = target?.nodeId ?? null;
    if (kernel.selection.get().nodeId !== nodeId) {
      nav.cancelRestore(request.id);
      return;
    }
    if (target) {
      const keepCollapsed = layoutRequest.current === request.id && nodeId === request.nodeId;
      if (treeTab === left) {
        revealExplorerNode(treeTab, target.nodeId, keepCollapsed ? [] : target.ancestors);
      } else {
        expandExplorerNodes(treeTab, target.ancestors);
      }
    }
    publishExplorerNodePath(baseNodes, nodeId);
    onSelectionRestored?.(nodeId, target && treeTab === left ? [...target.ancestors, target.nodeId] : null);
    const revision = needsSceneRevision(nodeId) ? sceneRevision : null;
    pinned.current = { key: JSON.stringify([scopeKey, nodeId]), revision };
    const tree = target ? treeTab : "model";
    const run = tree === "results" || left === "results" ? resultContextRunId : null;
    nav.finishExplorer(request.id, { left, tree, revision, ...(run ? { run } : {}) });
  }, [
    activeTab, baseNodes, confirmed, kernel, layoutRequest, left, loading, nav, onSelectionRestored,
    request, resultContextRunId, resultsRunId, sceneRevision, scopeKey, selectedNodeId, treeTab,
  ]);
}

"use client";

import { useCallback, useMemo } from "react";

import { useOptionalKernel } from "@/kernel/KernelContext";
import { canUseLocalDesktopFs } from "@/kernel/runtime/runtimeContext";
import { useOptionalRuntimeContext } from "@/kernel/runtime/useRuntimeContext";

import type { RecentIndexController } from "./useRecentIndex";
import type { WorkspaceItemsController } from "./useWorkspaceItems";
import type { WorkspaceScriptsController } from "./useWorkspaceScripts";
import { apiScriptToItem } from "./workspaceApiAdapters";
import {
  SCRIPT_NOT_IN_DESKTOP,
  desktopActionRefusal,
  desktopIdForPath,
  itemsOfKind,
  originOf,
  recentStateFromApi,
  scriptsStateFromApi,
  type WorkspaceOrigin,
  type WorkspaceResultsView,
  type WorkspaceScriptsView,
} from "./workspaceSource";
import type { RecentIndexState } from "./types";
import { workspaceHostAvailable } from "./workspaceHost";
import type { WorkspaceItemId } from "./workspaceItems";

export interface WorkspaceSource {
  readonly origin: WorkspaceOrigin;
  readonly recent: RecentIndexController;
  readonly scripts: WorkspaceScriptsView;
  readonly results: WorkspaceResultsView;
  /** The API controller, for the Settings section and the "Add file by path" form. */
  readonly workspace: WorkspaceItemsController;
  /** The API item id of a project/script row, for details and API actions. */
  readonly workspaceIdOfProject: (projectId: string) => string | null;
}

/** Wraps the desktop script controller so it speaks the id-agnostic view. */
function desktopScriptsView(desktop: WorkspaceScriptsController): WorkspaceScriptsView {
  const numeric = (id: WorkspaceItemId): number | null => (typeof id === "number" ? id : null);
  const refuse = <T,>(id: WorkspaceItemId, run: (n: number) => Promise<T>, otherwise: T): Promise<T> => {
    const n = numeric(id);
    return n === null ? Promise.resolve(otherwise) : run(n);
  };
  return {
    state: desktop.state,
    readOnly: desktop.readOnly,
    announcement: desktop.announcement,
    refresh: desktop.refresh,
    pin: (id, pinned) => refuse(id, (n) => desktop.pin(n, pinned), SCRIPT_NOT_IN_DESKTOP),
    forget: (id) => refuse(id, desktop.forget, SCRIPT_NOT_IN_DESKTOP),
    open: (id) => refuse(id, desktop.open, SCRIPT_NOT_IN_DESKTOP),
    reveal: (id) => refuse(id, desktop.reveal, SCRIPT_NOT_IN_DESKTOP),
    pickAndOpen: desktop.pickAndOpen,
    saveNew: desktop.saveNew,
    readText: (id) => refuse(id, desktop.readText, { failure: SCRIPT_NOT_IN_DESKTOP }),
    desktopIdOf: numeric,
  };
}

/**
 * Chooses between the HTTP workspace API and the desktop host and presents
 * one set of controllers to the list. With the API serving, pins, forgets and
 * scans go to the backend; actions only the desktop can perform (dialogs,
 * reading and running a script, revealing a file) stay on the host, reaching
 * its own record of a script by path.
 */
function parentDirOf(rawPath: string): string {
  const trimmed = rawPath.replace(/[\\/]+$/, "");
  const index = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (index <= 0) return trimmed;
  return trimmed.slice(0, index);
}

export function useWorkspaceSource(
  workspace: WorkspaceItemsController,
  desktopRecent: RecentIndexController,
  desktopScripts: WorkspaceScriptsController,
): WorkspaceSource {
  const kernel = useOptionalKernel();
  const runtimeContext = useOptionalRuntimeContext();
  const canUseDesktopFs =
    runtimeContext === null ? true : canUseLocalDesktopFs(runtimeContext);
  const api = kernel?.api ?? null;
  const rawOrigin = originOf(workspace.state);
  // Fail-closed (RF-3): when local desktop FS is disabled (remote/web mode),
  // transient workspace API errors must never fall back to local desktop SQLite/Tauri.
  const origin: WorkspaceOrigin =
    !canUseDesktopFs && rawOrigin === "desktop" ? "api" : rawOrigin;
  const apiList = workspace.state.kind === "ready" ? workspace.state.list : null;
  const desktopSession =
    canUseDesktopFs && desktopRecent.state.kind === "ready"
      ? desktopRecent.state.index.continue
      : undefined;
  const desktopScriptItems =
    canUseDesktopFs && desktopScripts.state.kind === "ready"
      ? desktopScripts.state.items
      : null;

  const { pin: apiPin, forget: apiForget, scan, refresh: apiRefresh, addByPath: apiAddByPath, thumbnailUrl } = workspace;
  const refreshDesktopScripts = desktopScripts.refresh;
  // The server picker stays inside the webview. No native focus event will
  // refresh the desktop's numeric IDs after the API commits a new script.
  const addByPath = useCallback<WorkspaceItemsController["addByPath"]>(
    async (path, kind) => {
      const added = await apiAddByPath(path, kind);
      if ("item" in added && added.item.kind === "script" && canUseDesktopFs && workspaceHostAvailable()) {
        await refreshDesktopScripts();
      }
      return added;
    },
    [apiAddByPath, canUseDesktopFs, refreshDesktopScripts],
  );

  const projectWorkspaceIds = useMemo(() => {
    const ids = new Map<string, string>();
    for (const item of apiList ? itemsOfKind(apiList.items, "project") : []) {
      ids.set(item.id, item.id);
      const projectId = item.projectId ?? item.id;
      if (!ids.has(projectId)) {
        ids.set(projectId, item.id);
      }
    }
    return ids;
  }, [apiList]);

  const recent = useMemo<RecentIndexController>(() => {
    if (origin === "desktop") {
      // A backend failure with no desktop host to fall back on is shown, not hidden.
      if (workspace.state.kind === "error" && desktopRecent.state.kind === "unavailable") {
        return { ...desktopRecent, state: { kind: "error", message: workspace.state.message } };
      }
      return desktopRecent;
    }
    const state: RecentIndexState =
      workspace.state.kind === "error"
        ? { kind: "error", message: workspace.state.message }
        : workspace.state.kind === "unavailable"
          ? { kind: "unavailable" }
          : origin === "pending" || !apiList
            ? { kind: "loading" }
            : recentStateFromApi(apiList.items, thumbnailUrl, desktopSession, new Date(0).toISOString());
    return {
      state,
      rebuilding: workspace.scanning,
      announcement: workspace.announcement,
      refresh: async () => apiRefresh(),
      rebuild: async () => {
        await scan();
      },
      pin: async (projectId, pinned) => {
        const id = projectWorkspaceIds.get(projectId);
        if (id) await apiPin(id, pinned);
      },
      forget: async (projectId) => {
        const id = projectWorkspaceIds.get(projectId);
        if (id) await apiForget(id);
      },
    };
  }, [
    origin,
    workspace.state,
    workspace.scanning,
    workspace.announcement,
    desktopRecent,
    apiList,
    thumbnailUrl,
    desktopSession,
    apiRefresh,
    scan,
    apiPin,
    apiForget,
    projectWorkspaceIds,
  ]);

  const scripts = useMemo<WorkspaceScriptsView>(() => {
    if (origin === "desktop") return desktopScriptsView(desktopScripts);
    const state =
      workspace.state.kind === "error"
        ? ({ kind: "error", message: workspace.state.message } as const)
        : workspace.state.kind === "unavailable"
          ? ({ kind: "unavailable", reason: workspace.state.reason } as const)
          : origin === "pending" || !apiList
            ? ({ kind: "loading" } as const)
            : scriptsStateFromApi(apiList.items, apiList.outcome, apiList.skipped);
    const desktopId = (id: WorkspaceItemId): number | null => {
      if (!canUseDesktopFs) return null;
      if (typeof id === "number") return id;
      const path = apiList?.items.find((item) => item.id === id)?.path;
      return path && desktopScriptItems ? desktopIdForPath(path, desktopScriptItems) : null;
    };
    const viaDesktop = async <T,>(
      id: WorkspaceItemId,
      run: (n: number) => Promise<T>,
      otherwise: T,
    ): Promise<T> => {
      if (!canUseDesktopFs) return otherwise;
      const n = desktopId(id);
      return n === null ? otherwise : run(n);
    };
    const refusal = (): string => desktopActionRefusal(canUseDesktopFs && workspaceHostAvailable());
    const canBrowseServer = () =>
      Boolean(kernel?.hasServerFileBrowserHost?.() && kernel?.requestServerFileBrowser);
    // A script the desktop dialog or Save created is not in the API's list yet:
    // register its path with the backend so the row exists and can be selected.
    const registered = async (
      item: Awaited<ReturnType<WorkspaceScriptsView["pickAndOpen"]>>["item"],
    ) => {
      if (!item) return { item: null, failure: null };
      const added = await apiAddByPath(item.path, "script");
      return "item" in added
        ? { item: apiScriptToItem(added.item), failure: null }
        : { item: null, failure: added.failure };
    };
    return {
      state,
      readOnly: state.kind === "ready" && state.outcome.state === "read_only_newer_schema",
      announcement: "",
      refresh: async () => apiRefresh(),
      pin: (id, pinned) => apiPin(String(id), pinned),
      forget: (id) => apiForget(String(id)),
      open: async (id) => {
        if (canUseDesktopFs) {
          return viaDesktop(
            id,
            async (n) => {
              const failure = await desktopScripts.open(n);
              apiRefresh();
              return failure;
            },
            refusal(),
          );
        }
        return null;
      },
      reveal: async (id) => {
        if (canUseDesktopFs) {
          return viaDesktop(id, desktopScripts.reveal, refusal());
        }
        const scriptPath = apiList?.items.find((item) => item.id === String(id))?.path;
        if (canBrowseServer() && kernel?.requestServerFileBrowser && scriptPath) {
          await kernel.requestServerFileBrowser({
            allowCreateFolder: false,
            allowUpload: false,
            confirmLabel: "Close",
            initialPath: parentDirOf(scriptPath),
            mode: "open-file",
            title: "Browse Folder on Server",
          });
          return null;
        }
        return refusal();
      },
      pickAndOpen: async () => {
        if (canBrowseServer() && kernel?.requestServerFileBrowser) {
          try {
            const selection = await kernel.requestServerFileBrowser({
              allowCreateFolder: false,
              allowUpload: true,
              confirmLabel: "Open Script",
              extensions: [".py"],
              mode: "open-file",
              title: "Open Python Script",
            });
            if (!selection) return { item: null, failure: null };
            const added = await addByPath(selection.path, "script");
            return "item" in added
              ? { item: apiScriptToItem(added.item), failure: null }
              : { item: null, failure: added.failure };
          } catch (error) {
            return {
              item: null,
              failure: error instanceof Error ? error.message : String(error),
            };
          }
        }
        if (!canUseDesktopFs) {
          return { item: null, failure: refusal() };
        }
        const picked = await desktopScripts.pickAndOpen();
        if (picked.failure) return picked;
        return registered(picked.item);
      },
      saveNew: async (request) => {
        if (canBrowseServer() && kernel?.requestServerFileBrowser && api) {
          try {
            const selection = await kernel.requestServerFileBrowser({
              allowCreateFolder: true,
              allowUpload: false,
              confirmLabel: "Save Script",
              defaultExtension: ".py",
              extensions: [".py"],
              initialFileName: request.suggestedName,
              mode: "save-file",
              title: "Save Python Script",
            });
            if (!selection) return { kind: "cancelled" };
            const targetDir = parentDirOf(selection.path);
            const fileName = selection.name || request.suggestedName;
            const file = new File([request.text], fileName, {
              type: "text/x-python",
            });
            const uploaded = await api.fs.upload(file, {
              conflictPolicy: selection.overwrite ? "overwrite" : "error",
              targetDir,
            }).promise;
            const savedPath = uploaded.uploaded[0]?.path ?? selection.path;
            const added = await addByPath(savedPath, "script");
            return "item" in added
              ? { kind: "saved", item: apiScriptToItem(added.item) }
              : { kind: "failed", message: added.failure };
          } catch (error) {
            return {
              kind: "failed",
              message: error instanceof Error ? error.message : String(error),
            };
          }
        }
        if (!canUseDesktopFs) {
          return { kind: "failed", message: refusal() };
        }
        const outcome = await desktopScripts.saveNew(request);
        if (outcome.kind !== "saved") return outcome;
        const added = await registered(outcome.item);
        return added.item
          ? { kind: "saved", item: added.item }
          : { kind: "failed", message: added.failure ?? "The script was saved but not listed." };
      },
      readText: async (id) => {
        if (api && typeof id === "string") {
          try {
            const result = await api.workspace.itemContent(id);
            return { text: result.content };
          } catch {
            // Fall back to fs.readText by path or local desktop host if allowed.
            const scriptPath = apiList?.items.find((item) => item.id === id)?.path;
            if (scriptPath) {
              try {
                const file = await api.fs.readText({ path: scriptPath });
                return { text: file.content };
              } catch {
                // Fall through to desktop host if permitted.
              }
            }
          }
        }
        return viaDesktop(id, desktopScripts.readText, { failure: refusal() });
      },
      desktopIdOf: desktopId,
    };
  }, [origin, workspace.state, apiList, desktopScripts, desktopScriptItems, apiRefresh, apiPin, apiForget, apiAddByPath, addByPath, api, canUseDesktopFs, kernel]);

  const results = useMemo<WorkspaceResultsView>(() => {
    const state =
      origin === "api" && apiList
        ? ({ kind: "ready", items: itemsOfKind(apiList.items, "result") } as const)
        : origin === "pending"
          ? ({ kind: "loading" } as const)
          : ({ kind: "unavailable" } as const);
    return { state, pin: apiPin, forget: apiForget, thumbnailUrl };
  }, [origin, apiList, apiPin, apiForget, thumbnailUrl]);

  const workspaceIdOfProject = useMemo(
    () => (projectId: string) => projectWorkspaceIds.get(projectId) ?? null,
    [projectWorkspaceIds],
  );

  return { origin, recent, scripts, results, workspace: { ...workspace, addByPath }, workspaceIdOfProject };
}

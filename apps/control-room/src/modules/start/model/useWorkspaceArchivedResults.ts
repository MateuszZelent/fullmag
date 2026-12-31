"use client";

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef } from "react";

import { useKernel } from "@/kernel/KernelContext";
import type { WorkspaceArchivedResultList } from "@/kernel/api/apiTypes";
import { nextWorkspaceRevision, notifyWorkspacePeers, WORKSPACE_ARCHIVED_RESULTS_RESOURCE_KEY } from "@/kernel/resources/workspaceSync";
import { useResource } from "@/kernel/resources/useResource";

import {
  ALL_ITEMS_QUERY,
  WORKSPACE_API_UNAVAILABLE,
  isRouteMissing,
  workspaceItemsResourceKey,
} from "./useWorkspaceItems";
import {
  parseApiWorkspaceArchivedResultList,
  parseApiWorkspaceItem,
  type ApiWorkspaceArchivedResult,
  type ApiWorkspaceItem,
} from "./workspaceApiTypes";


export type WorkspaceArchivedResultsState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly retry?: () => void; readonly entries: readonly ApiWorkspaceArchivedResult[] }
  | { readonly kind: "unavailable"; readonly reason: string }
  | { readonly kind: "error"; readonly message: string };

export interface WorkspaceArchivedResultsController {
  readonly state: WorkspaceArchivedResultsState;
  /** Restores one archive and returns the ordinary result item the backend registered. */
  readonly restore: (id: string) => Promise<ApiWorkspaceItem>;
}

const describe = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);

/** Reads archive metadata through the resource layer; restore is an explicit user action. */
export function useWorkspaceArchivedResults(
  enabled = true,
  homeViewOpen = false,
): WorkspaceArchivedResultsController {
  const { api, resources } = useKernel();
  const apiScope = api.resourceCacheScope;
  const latestApiScope = useRef(apiScope);
  useLayoutEffect(() => {
    latestApiScope.current = apiScope;
  }, [apiScope]);
  const restoringIds = useRef(new Set<string>());

  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) =>
      api.workspace.archivedResults({ signal }).then(parseApiWorkspaceArchivedResultList),
    [api],
  );
  const resource = useResource<WorkspaceArchivedResultList>({
    abortStaleInflight: true,
    enabled,
    load,
    notifyOnError: false,
    resourceKey: WORKSPACE_ARCHIVED_RESULTS_RESOURCE_KEY,
    retryPolicy: null,
  });
  const { refetch } = resource;
  const previousHomeVisibility = useRef({ enabled, homeViewOpen });
  useEffect(() => {
    const previous = previousHomeVisibility.current;
    if (enabled && (!previous.enabled || (homeViewOpen && !previous.homeViewOpen))) {
      refetch();
    }
    previousHomeVisibility.current = { enabled, homeViewOpen };
  }, [enabled, homeViewOpen, refetch]);

  const state = useMemo<WorkspaceArchivedResultsState>(() => {
    if (resource.data) return {
      kind: "ready",
      ...(resource.refreshError || resource.error ? { retry: refetch } : {}),
      entries: resource.data.entries,
    };
    if (resource.status === "error" && resource.error) {
      return isRouteMissing(resource.error)
        ? { kind: "unavailable", reason: WORKSPACE_API_UNAVAILABLE }
        : { kind: "error", message: describe(resource.error) };
    }
    return { kind: "loading" };
  }, [resource.data, resource.error, resource.refreshError, resource.status, refetch]);

  const restore = useCallback(
    async (id: string): Promise<ApiWorkspaceItem> => {
      const scope = api.resourceCacheScope;
      if (latestApiScope.current !== scope) {
        throw new Error("The API connection changed. Reopen the archive from the current backend.");
      }
      if (restoringIds.current.has(id)) {
        throw new Error("This archive is already being restored.");
      }
      restoringIds.current.add(id);
      try {
        const answer = await api.workspace.restoreArchivedResult(id, {
          priority: "high",
          timeoutMs: 0,
        });
        if (latestApiScope.current !== scope) {
          throw new Error("The API connection changed while restoring the archive. Please try again.");
        }
        const item = parseApiWorkspaceItem(answer);
        if (!item || item.kind !== "result") {
          throw new Error("The backend did not register the restored archive as a result folder.");
        }
        resources.invalidate(
          workspaceItemsResourceKey(ALL_ITEMS_QUERY),
          nextWorkspaceRevision(),
        );
        notifyWorkspacePeers(api, "items");
        return item;
      } finally {
        restoringIds.current.delete(id);
      }
    },
    [api, resources],
  );

  return { state, restore };
}

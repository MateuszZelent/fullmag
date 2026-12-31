"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { WorkspaceItemsQuery } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";
import { nextWorkspaceRevision, notifyWorkspacePeers, WORKSPACE_ITEMS_PREFIX } from "@/kernel/resources/workspaceSync";
import { useResource } from "@/kernel/resources/useResource";

import { parseFramesPage, type FramesPage } from "./framesModel";
import {
  parseApiItemDetailAnswer,
  parseApiScanReport,
  parseApiWorkspaceItem,
  parseApiWorkspaceList,
  type ApiItemDetailAnswer,
  type ApiItemKind,
  type ApiScanReport,
  type ApiWorkspaceItem,
  type ApiWorkspaceList,
} from "./workspaceApiTypes";

/**
 * The workspace database over the HTTP API, read through the repo's resource
 * layer: one cached resource per query, refetched when something invalidates
 * the item prefix (a pin, a forget, a scan), when the window regains
 * focus and when it becomes visible through the kernel sync controller.
 *
 * A backend that predates the routes answers 404/405/501; that is the
 * `unavailable` state, which the start screen answers by falling back to the
 * desktop host's own data. It is not an error.
 */

/** The list the start screen shows: everything, newest first; sorting and search run on the client. */
export const ALL_ITEMS_QUERY: WorkspaceItemsQuery = {
  kind: "all",
  sort: "last_used",
  limit: 500,
  includeMissing: true,
};

export const WORKSPACE_RESOURCE_PREFIX = "workspace:";

export const WORKSPACE_API_UNAVAILABLE =
  "This backend does not serve the workspace database yet.";

export type WorkspaceApiListState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly refreshFailed?: boolean; readonly list: ApiWorkspaceList }
  | { readonly kind: "unavailable"; readonly reason: string }
  | { readonly kind: "error"; readonly message: string };

export type WorkspaceItemDetailState =
  | { readonly kind: "idle" }
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly retry?: () => void; readonly answer: ApiItemDetailAnswer }
  | { readonly kind: "unavailable"; readonly reason: string; readonly retry?: () => void }
  | { readonly kind: "error"; readonly message: string };

/** The status codes of a server that does not know the route. */
export function isRouteMissing(error: unknown): boolean {
  if (!error || typeof error !== "object" || !("status" in error)) return false;
  const { status } = error as { status: unknown };
  return status === 404 || status === 405 || status === 501;
}

const describe = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);

export function listStateFromResource(
  resource: Pick<ResourceResult<ApiWorkspaceList>, "data" | "error" | "refreshError" | "status">,
): WorkspaceApiListState {
  // A failed re-read keeps the list that is already on screen.
  if (resource.data) return {
    kind: "ready", list: resource.data,
    ...(resource.refreshError || resource.error ? { refreshFailed: true } : {}),
  };
  if (resource.status === "error" && resource.error) {
    return isRouteMissing(resource.error)
      ? { kind: "unavailable", reason: WORKSPACE_API_UNAVAILABLE }
      : { kind: "error", message: describe(resource.error) };
  }
  return { kind: "loading" };
}

export function detailStateFromResource(
  resource: Pick<ResourceResult<ApiItemDetailAnswer>, "data" | "error" | "refreshError" | "status">,
  enabled: boolean,
  retry?: () => void,
): WorkspaceItemDetailState {
  if (!enabled || resource.status === "idle") return { kind: "idle" };
  const failure = resource.refreshError ?? resource.error;
  if (resource.data && isRouteMissing(failure)) {
    return { kind: "unavailable", reason: "This item is no longer available.", retry };
  }
  if (resource.data) return { kind: "ready", answer: resource.data, ...(failure ? { retry } : {}) };
  if (resource.status === "error" && resource.error) {
    // A 404 here is "no such item" as often as "no such route"; both mean the
    // detail cannot be shown, and the row's own facts still are.
    return isRouteMissing(resource.error)
      ? { kind: "unavailable", reason: WORKSPACE_API_UNAVAILABLE }
      : { kind: "error", message: describe(resource.error) };
  }
  return { kind: "loading" };
}

export function workspaceItemsResourceKey(query: WorkspaceItemsQuery): string {
  const parts = [
    `kind=${query.kind ?? "all"}`,
    `sort=${query.sort ?? "last_used"}`,
    `search=${encodeURIComponent(query.search ?? "")}`,
    `limit=${query.limit ?? ""}`,
    `missing=${query.includeMissing === undefined ? "" : String(query.includeMissing)}`,
  ];
  return `${WORKSPACE_RESOURCE_PREFIX}items?${parts.join("&")}`;
}

export const workspaceItemDetailResourceKey = (id: string): string =>
  `${WORKSPACE_RESOURCE_PREFIX}item:${encodeURIComponent(id)}`;

export interface WorkspaceItemsController {
  readonly state: WorkspaceApiListState;
  /** Result of the last action, for an aria-live region. */
  readonly announcement: string;
  readonly refresh: () => void;
  /** Each action resolves to a failure message, or null on success. */
  readonly pin: (id: string, pinned: boolean) => Promise<string | null>;
  readonly forget: (id: string) => Promise<string | null>;
  readonly scan: (
    roots?: readonly string[],
  ) => Promise<{ readonly report: ApiScanReport } | { readonly failure: string }>;
  /** Adds one existing absolute path to the database and re-reads the list. */
  readonly addByPath: (
    path: string,
    kind?: ApiItemKind,
  ) => Promise<{ readonly item: ApiWorkspaceItem } | { readonly failure: string }>;
  readonly thumbnailUrl: (id: string) => string;
  /** URL that downloads a result folder as a zip; only result items have one. */
  readonly archiveUrl: (id: string) => string;
  /** One page of a result folder's saved-frame index; rejects with a readable message. */
  readonly loadFrames: (id: string, from: number, limit: number) => Promise<FramesPage>;
  /** True while a scan is running. */
  readonly scanning: boolean;
}

export function useWorkspaceItems(query: WorkspaceItemsQuery = ALL_ITEMS_QUERY): WorkspaceItemsController {
  const { api, resources } = useKernel();
  const queryKey = workspaceItemsResourceKey(query);
  const [announcement, setAnnouncement] = useState("");
  const [scanning, setScanning] = useState(false);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) =>
      api.workspace.items(query, { signal }).then(parseApiWorkspaceList),
    // The key is the identity of the query.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [api, queryKey],
  );

  const resource = useResource<ApiWorkspaceList>({
    abortStaleInflight: true,
    load,
    resourceKey: queryKey,
    retryPolicy: null,
  });
  const { refetch } = resource;

  const state = useMemo(
    () => listStateFromResource(resource),
    // `resource` changes identity on every render; only these fields matter.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [resource.data, resource.error, resource.refreshError, resource.status],
  );

  const invalidate = useCallback(() => {
    resources.invalidatePrefix(WORKSPACE_ITEMS_PREFIX, nextWorkspaceRevision());
    notifyWorkspacePeers(api, "items");
  }, [api, resources]);

  const act = useCallback(
    async (run: () => Promise<unknown>, failure: string, done: string): Promise<string | null> => {
      try {
        await run();
      } catch (error) {
        const message = `${failure}: ${describe(error)}`;
        if (alive.current) setAnnouncement(message);
        return message;
      }
      if (alive.current) setAnnouncement(done);
      invalidate();
      return null;
    },
    [invalidate],
  );

  const pin = useCallback(
    (id: string, pinned: boolean) =>
      act(
        () => api.workspace.setPinned(id, pinned),
        "Could not change the pin",
        pinned ? "Pinned." : "Unpinned.",
      ),
    [act, api],
  );

  const forget = useCallback(
    (id: string) =>
      act(() => api.workspace.forget(id), "Could not remove the item from recent", "Removed from recent."),
    [act, api],
  );

  const scan = useCallback(
    async (roots?: readonly string[]) => {
      setScanning(true);
      setAnnouncement("Scanning the indexed locations.");
      try {
        const report = parseApiScanReport(await api.workspace.scan(roots));
        if (alive.current) {
          setAnnouncement(
            `Scan finished: ${report.added} added, ${report.updated} updated, ${report.missing} missing.`,
          );
        }
        invalidate();
        return { report };
      } catch (error) {
        const failure = `The scan failed: ${describe(error)}`;
        if (alive.current) setAnnouncement(failure);
        return { failure };
      } finally {
        if (alive.current) setScanning(false);
      }
    },
    [api, invalidate],
  );

  const addByPath = useCallback(
    async (path: string, kind?: ApiItemKind) => {
      try {
        const item = parseApiWorkspaceItem(await api.workspace.addItem(path, kind));
        if (!item) throw new Error("The backend did not describe the added item.");
        if (alive.current) setAnnouncement(`Added ${item.name}.`);
        invalidate();
        return { item };
      } catch (error) {
        const failure = `Could not add ${path}: ${describe(error)}`;
        if (alive.current) setAnnouncement(failure);
        return { failure };
      }
    },
    [api, invalidate],
  );

  const thumbnailUrl = useCallback((id: string) => api.workspace.thumbnailUrl(id), [api]);
  const archiveUrl = useCallback((id: string) => api.workspace.archiveUrl(id), [api]);
  const loadFrames = useCallback(
    async (id: string, from: number, limit: number) => {
      const page = parseFramesPage(await api.workspace.frames(id, from, limit));
      if (!page) throw new Error("The backend did not return a page of the frame index.");
      return page;
    },
    [api],
  );

  return {
    state,
    announcement,
    refresh: refetch,
    pin,
    forget,
    scan,
    addByPath,
    thumbnailUrl,
    archiveUrl,
    loadFrames,
    scanning,
  };
}

/**
 * Detail of one item: the file read by the backend, its events and the items
 * linked to it. Idle while nothing is selected. It refetches with the list
 * (same invalidation prefix) and on focus.
 */
export function useWorkspaceItemDetail(id: string | null): WorkspaceItemDetailState {
  const { api } = useKernel();
  const enabled = id !== null;
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) => {
      if (id === null) return Promise.reject(new Error("No item is selected."));
      return api.workspace.item(id, { signal }).then(parseApiItemDetailAnswer);
    },
    [api, id],
  );
  const resource = useResource<ApiItemDetailAnswer>({
    abortStaleInflight: true,
    enabled,
    load,
    resourceKey: workspaceItemDetailResourceKey(id ?? ""),
    retryPolicy: null,
  });
  return useMemo(
    () => detailStateFromResource(resource, enabled, resource.refetch),
    // `resource` changes identity on every render; only these fields matter.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [resource.data, resource.error, resource.refreshError, resource.status, resource.refetch, enabled],
  );
}

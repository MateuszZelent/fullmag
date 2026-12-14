"use client";

import { useCallback, useEffect, useRef, useState } from "react";

import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type {
  ServerFsEntryResource,
  ServerFsRootResource,
} from "@/kernel/api/apiTypes";

export interface UseServerDirectoryResourceOptions {
  readonly api: ControlRoomApi;
  readonly filterExt?: readonly string[];
  readonly includeHidden?: boolean;
  readonly initialPath?: string | null;
  readonly open: boolean;
  readonly preferSessionRoot?: boolean;
  readonly sessionId?: string | null;
}

export interface ServerDirectoryState {
  readonly browseRootLocked: boolean;
  readonly currentPath: string;
  readonly defaultPath: string;
  readonly entries: readonly ServerFsEntryResource[];
  readonly error: string | null;
  readonly loadingEntries: boolean;
  readonly loadingRoots: boolean;
  readonly parentPath: string | null;
  readonly rootId: string | null;
  readonly roots: readonly ServerFsRootResource[];
  readonly truncated: boolean;
  goUp: () => void;
  navigateTo: (path: string) => void;
  refresh: () => void;
}

function isAbortError(error: unknown): boolean {
  return (
    (error instanceof DOMException && error.name === "AbortError") ||
    (error instanceof Error && error.name === "AbortError")
  );
}

function formatError(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  return fallback;
}

/**
 * Typed directory browsing hook backed strictly by `ControlRoomApi.fs`
 * (`GET /v2/fs/roots` and `GET /v2/fs/browse`). Cancels stale in-flight
 * directory reads on rapid navigation or dialog close.
 */
export function useServerDirectoryResource(
  options: UseServerDirectoryResourceOptions,
): ServerDirectoryState {
  const {
    api,
    filterExt,
    includeHidden = false,
    initialPath,
    open,
    preferSessionRoot = false,
    sessionId,
  } = options;

  const filterExtKey = filterExt && filterExt.length > 0 ? filterExt.join(",") : "";

  const [roots, setRoots] = useState<readonly ServerFsRootResource[]>([]);
  const [defaultPath, setDefaultPath] = useState("");
  const [browseRootLocked, setBrowseRootLocked] = useState(true);
  const [currentPath, setCurrentPath] = useState("");
  const [parentPath, setParentPath] = useState<string | null>(null);
  const [rootId, setRootId] = useState<string | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [entries, setEntries] = useState<readonly ServerFsEntryResource[]>([]);
  const [loadingRoots, setLoadingRoots] = useState(false);
  const [loadingEntries, setLoadingEntries] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [requestedPath, setRequestedPath] = useState<string | null>(null);
  const [refreshNonce, setRefreshNonce] = useState(0);

  const rootsLoadedRef = useRef(false);

  // Load roots whenever the dialog opens (or api / sessionId changes while open).
  useEffect(() => {
    if (!open) {
      rootsLoadedRef.current = false;
      return;
    }

    const controller = new AbortController();
    let active = true;

    void (async () => {
      setLoadingRoots(true);
      setError(null);
      try {
        const result = await api.fs.roots(
          { session_id: sessionId ?? undefined },
          { signal: controller.signal },
        );
        if (!active || controller.signal.aborted) return;
        setRoots(result.roots);
        setDefaultPath(result.default_path);
        setBrowseRootLocked(result.browse_root_locked);
        rootsLoadedRef.current = true;

        const sessionRoot = preferSessionRoot
          ? result.roots.find((root) => root.kind === "current_session")
          : undefined;
        const nextInitial =
          initialPath?.trim() ||
          sessionRoot?.path ||
          result.default_path ||
          result.roots[0]?.path ||
          "";
        setRequestedPath(nextInitial);
      } catch (err) {
        if (!active || isAbortError(err)) return;
        setError(formatError(err, "Failed to load server filesystem roots."));
      } finally {
        if (active) setLoadingRoots(false);
      }
    })();

    return () => {
      active = false;
      controller.abort();
    };
  }, [api, initialPath, open, preferSessionRoot, sessionId]);

  // Browse directory whenever requestedPath / filter / includeHidden / refreshNonce changes.
  useEffect(() => {
    if (!open || requestedPath === null) {
      return;
    }

    const controller = new AbortController();
    let active = true;

    void (async () => {
      setLoadingEntries(true);
      setError(null);
      try {
        const result = await api.fs.browse(
          {
            ...(filterExtKey ? { filter_ext: filterExtKey } : {}),
            include_hidden: includeHidden,
            ...(requestedPath ? { path: requestedPath } : {}),
            session_id: sessionId ?? undefined,
          },
          { signal: controller.signal },
        );
        if (!active || controller.signal.aborted) return;
        setCurrentPath(result.current_path);
        setParentPath(result.parent_path ?? null);
        setRootId(result.root_id);
        setBrowseRootLocked(result.browse_root_locked);
        setTruncated(result.truncated);
        setEntries(result.entries);
      } catch (err) {
        if (!active || isAbortError(err)) return;
        // If explicit initialPath was invalid/missing, fall back once to defaultPath.
        if (
          defaultPath &&
          requestedPath !== defaultPath &&
          initialPath &&
          requestedPath === initialPath.trim()
        ) {
          setRequestedPath(defaultPath);
          return;
        }
        setError(formatError(err, "Failed to list server directory."));
      } finally {
        if (active) setLoadingEntries(false);
      }
    })();

    return () => {
      active = false;
      controller.abort();
    };
  }, [
    api,
    defaultPath,
    filterExtKey,
    includeHidden,
    initialPath,
    open,
    refreshNonce,
    requestedPath,
    sessionId,
  ]);

  const navigateTo = useCallback((path: string) => {
    const trimmed = path.trim();
    if (!trimmed) return;
    setRequestedPath(trimmed);
  }, []);

  const goUp = useCallback(() => {
    if (!parentPath) return;
    setRequestedPath(parentPath);
  }, [parentPath]);

  const refresh = useCallback(() => {
    setRefreshNonce((count) => count + 1);
  }, []);

  return {
    browseRootLocked,
    currentPath,
    defaultPath,
    entries,
    error,
    goUp,
    loadingEntries,
    loadingRoots,
    navigateTo,
    parentPath,
    refresh,
    rootId,
    roots,
    truncated,
  };
}

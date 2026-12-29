"use client";

import { useCallback, useMemo } from "react";

import { useKernel } from "@/kernel/KernelContext";
import type { WorkspaceRootWire } from "@/kernel/api/apiTypes";
import { useResource } from "@/kernel/resources/useResource";

import {
  WORKSPACE_API_UNAVAILABLE,
  WORKSPACE_RESOURCE_PREFIX,
  WORKSPACE_ROOTS_RESOURCE_KEY,
  isRouteMissing,
  useWorkspaceFocusRefetch,
  nextWorkspaceRevision,
} from "./useWorkspaceItems";
import { parseApiRoots, type ApiWorkspaceRoot } from "./workspaceApiTypes";

export type WorkspaceRootsState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly revision: string; readonly roots: readonly ApiWorkspaceRoot[] }
  | { readonly kind: "unavailable"; readonly reason: string }
  | { readonly kind: "error"; readonly message: string };

export interface WorkspaceRootsController {
  readonly state: WorkspaceRootsState;
  /** Replaces the roots; resolves to a failure message, or null on success. */
  readonly save: (roots: readonly ApiWorkspaceRoot[], expectedRevision: string) => Promise<string | null>;
}

/**
 * The folders the backend scans for projects, scripts and result folders.
 * Reads go through the resource layer; a save invalidates the `workspace:`
 * prefix so the list re-reads once the roots changed.
 */
export function useWorkspaceRoots(): WorkspaceRootsController {
  const { api, resources } = useKernel();
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) =>
      api.workspace.roots({ signal }).then(answer => {
        if (!answer || typeof answer !== "object" || !("revision" in answer) ||
            typeof answer.revision !== "string" || !answer.revision) {
          throw new Error("Update the backend to edit indexed locations safely.");
        }
        return { roots: parseApiRoots(answer), revision: answer.revision };
      }),
    [api],
  );
  const resource = useResource<Awaited<ReturnType<typeof load>>>({
    abortStaleInflight: true,
    load,
    resourceKey: WORKSPACE_ROOTS_RESOURCE_KEY,
    retryPolicy: null,
  });

  const { refetch } = resource;
  useWorkspaceFocusRefetch(refetch, true);

  const state = useMemo<WorkspaceRootsState>(() => {
    if (resource.data) return { kind: "ready", ...resource.data };
    if (resource.status === "error" && resource.error) {
      return isRouteMissing(resource.error)
        ? { kind: "unavailable", reason: WORKSPACE_API_UNAVAILABLE }
        : { kind: "error", message: resource.error.message };
    }
    return { kind: "loading" };
  }, [resource.data, resource.error, resource.status]);

  const save = useCallback(
    async (roots: readonly ApiWorkspaceRoot[], expectedRevision: string): Promise<string | null> => {
      const wire: WorkspaceRootWire[] = roots.map((root) => ({
        path: root.path,
        kinds: root.kinds,
        recursive: root.recursive,
        enabled: root.enabled,
      }));
      try {
        await api.workspace.saveRoots(wire, expectedRevision);
      } catch (error) {
        if (error && typeof error === "object" && "status" in error && error.status === 409) {
          refetch();
        }
        return `Could not save the locations: ${error instanceof Error ? error.message : String(error)}`;
      }
      resources.invalidatePrefix(WORKSPACE_RESOURCE_PREFIX, nextWorkspaceRevision());
      return null;
    },
    [api, resources, refetch],
  );

  return { state, save };
}

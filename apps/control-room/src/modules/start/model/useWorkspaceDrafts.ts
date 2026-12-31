"use client";

import { useCallback, useEffect, useRef } from "react";

import { SESSIONS_PATH } from "@/kernel/api/apiPaths";
import type { WorkspaceDraft, WorkspaceDraftList } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { createProjectForSession } from "@/kernel/persistence/ProjectAuthoringSessionBinding";
import { nextWorkspaceRevision, notifyWorkspacePeers, WORKSPACE_DRAFTS_RESOURCE_KEY } from "@/kernel/resources/workspaceSync";
import { useResource } from "@/kernel/resources/useResource";
import { toast } from "@/shared/ui/toastStore";

import {
  isRouteMissing,
} from "./useWorkspaceItems";


const NO_DRAFTS: readonly WorkspaceDraft[] = [];

export interface WorkspaceDraftsController {
  readonly retry?: () => void;
  readonly drafts: readonly WorkspaceDraft[];
  /** Why the list could not be read; null while loading or on an older backend. */
  readonly error: string | null;
  /** Opens the draft in a new session and returns that session's id. */
  readonly restore: (id: string) => Promise<string>;
  readonly discard: (id: string) => Promise<void>;
}

/** Closing a session can leave a draft, so the list follows `sessionsKey`. */
export function useWorkspaceDrafts(sessionsKey: string): WorkspaceDraftsController {
  const { api, projectDocument, resources } = useKernel();
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) => api.workspace.drafts({ signal }),
    [api],
  );
  const resource = useResource<WorkspaceDraftList>({
    abortStaleInflight: true,
    load,
    notifyOnError: false,
    resourceKey: WORKSPACE_DRAFTS_RESOURCE_KEY,
    retryPolicy: null,
  });
  const { refetch } = resource;
  const seenSessions = useRef(sessionsKey);
  useEffect(() => {
    if (seenSessions.current === sessionsKey) return;
    seenSessions.current = sessionsKey;
    refetch();
  }, [refetch, sessionsKey]);

  const restore = useCallback(
    async (id: string) => {
      try {
        const restored = await api.workspace.restoreDraft(id, { priority: "high", timeoutMs: 0 });
        notifyWorkspacePeers(api, "drafts");
        resources.invalidate(SESSIONS_PATH, `opened:${restored.session_id}`);
        if (projectDocument) {
          try {
            await createProjectForSession(
              projectDocument,
              api,
              restored.name,
              restored.session_id,
              { routeExplicitSessionId: true },
            );
          } catch (reason) {
            // The session holds the draft already; only saving is affected.
            toast.warning(
              "The project document could not be prepared",
              reason instanceof Error ? reason.message : String(reason),
            );
          }
        }
        return restored.session_id;
      } finally {
        // A refusal means the draft was opened or discarded elsewhere.
        resources.invalidate(WORKSPACE_DRAFTS_RESOURCE_KEY, nextWorkspaceRevision());
      }
    },
    [api, projectDocument, resources],
  );
  const discard = useCallback(
    async (id: string) => {
      try {
        await api.workspace.discardDraft(id);
        notifyWorkspacePeers(api, "drafts");
      } finally {
        resources.invalidate(WORKSPACE_DRAFTS_RESOURCE_KEY, nextWorkspaceRevision());
      }
    },
    [api, resources],
  );

  const failed = !resource.data && resource.status === "error" && !isRouteMissing(resource.error);
  return {
    retry: resource.refreshError || failed || (resource.data && resource.error) ? refetch : undefined,
    drafts: resource.data?.drafts ?? NO_DRAFTS,
    error: failed ? "Unsaved drafts could not be loaded." : null,
    restore,
    discard,
  };
}

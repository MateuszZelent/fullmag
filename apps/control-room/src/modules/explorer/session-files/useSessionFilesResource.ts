"use client";

import { useCallback } from "react";

import { SESSION_FILES_PATH } from "@/kernel/api/apiPaths";
import type { SessionFileListResource } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import { useResource } from "@/kernel/resources/useResource";
import { useSessionScopedResourceKey } from "@/kernel/resources/useSessionScopedResourceKey";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";

import { cleanRelativeSessionPath } from "./SessionFilesPanel.model";

export interface SessionFilesResourceState {
  readonly hasActiveSession: boolean;
  readonly resource: ResourceResult<SessionFileListResource>;
  readonly sessionId: string | null;
  readonly sessionScopeKey: string | null;
}

function resolveSessionFilesRevision(
  data: SessionFileListResource,
): number | null {
  return typeof data.session_files_revision === "number"
    ? data.session_files_revision
    : null;
}

/**
 * Loads the current session's working directory contents via `ControlRoomApi.sessionFiles.list`,
 * driven by thin WebSocket `session_files` invalidation (zero polling).
 *
 * Strictly enforces ADR 0039: emits ZERO `/v2/sessions/current/*` requests when
 * no live session is active.
 */
export function useSessionFilesResource(
  relPath: string,
): SessionFilesResourceState {
  const { api } = useKernel();
  const sessionMode = useWorkspaceSessionMode();
  const normalizedPath = cleanRelativeSessionPath(relPath);
  const unscopedKey = normalizedPath
    ? `${SESSION_FILES_PATH}?path=${encodeURIComponent(normalizedPath)}`
    : SESSION_FILES_PATH;
  const { resourceKey, sessionIdentity } =
    useSessionScopedResourceKey(unscopedKey);
  const hasActiveSession =
    sessionMode === "live-session" && sessionIdentity !== null;

  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.sessionFiles.list(normalizedPath || undefined, {
        sessionScopeKey,
        signal,
      }),
    [api, normalizedPath],
  );

  const resource = useResource<SessionFileListResource>({
    enabled: hasActiveSession,
    load,
    resolveRevision: resolveSessionFilesRevision,
    resourceKey,
    revisionKey: SESSION_FILES_PATH,
  });

  return {
    hasActiveSession,
    resource,
    sessionId: sessionIdentity?.sessionId ?? null,
    sessionScopeKey: hasActiveSession ? sessionRequestScopeKey(sessionIdentity) : null,
  };
}

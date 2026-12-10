"use client";

import { createContext, useCallback, useContext, useEffect } from "react";

import { SIMULATION_STAGE_RECOVERY_PATH } from "../api/apiPaths";
import type { StageRecoveryResource } from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import {
  sessionRequestScopeKey,
  sessionResourceIdentitiesEqual,
  sessionResourceIdentityKey,
  sessionScopedResourceKey,
  type SessionResourceIdentity,
} from "./sessionResourceIdentity";
import { useSessionStatusSelector } from "./useSessionStatus";
import { useResource } from "./useResource";
import type { ResourceResult } from "./resourceTypes";

export interface StageRecoveryResourceState
  extends ResourceResult<StageRecoveryResource> {
  readonly activeRunId: string | null;
  readonly sessionIdentity: SessionResourceIdentity | null;
  readonly sessionIdentityKey: string | null;
}

/** The live shell publishes its failure-gated resource for sibling presenters. */
export const StageRecoveryResourceContext =
  createContext<StageRecoveryResourceState | null>(null);

export function useStageRecoveryResourceContext(): StageRecoveryResourceState | null {
  return useContext(StageRecoveryResourceContext);
}

export function stageRecoveryResourceMatchesIdentity(
  resource: StageRecoveryResource | null | undefined,
  identity: SessionResourceIdentity | null,
): boolean {
  if (!resource || !identity) return false;
  return sessionResourceIdentitiesEqual(
    {
      sessionId: resource.session_id,
      sessionEpoch: resource.session_epoch,
      requestScopeEpoch: resource.request_scope_epoch,
    },
    identity,
  );
}

export function stageRecoveryResourceRevision(
  resource: StageRecoveryResource,
): number | null {
  return resource.notice?.catalog_revision ?? null;
}

export function useStageRecoveryResource(
  currentSessionIdentity: SessionResourceIdentity | null,
  enabled: boolean,
): StageRecoveryResourceState {
  const { api, resources } = useKernel();
  const sessionIdentity = enabled ? currentSessionIdentity : null;
  const activeRunId = useSessionStatusSelector(
    ({ data }) => data?.run?.run_id ?? null,
    { enabled },
  );
  const resourceKey = sessionIdentity
    ? sessionScopedResourceKey(sessionIdentity, SIMULATION_STAGE_RECOVERY_PATH)
    : SIMULATION_STAGE_RECOVERY_PATH;
  const scopeKey = sessionRequestScopeKey(sessionIdentity);
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) => {
      if (!scopeKey) {
        return Promise.reject(new Error("No confirmed live session scope."));
      }
      return api.simulation.stageRecovery.current({
        sessionScopeKey: scopeKey,
        signal,
      });
    },
    [api, scopeKey],
  );
  const resource = useResource({
    abortStaleInflight: true,
    enabled: enabled && sessionIdentity !== null,
    load,
    notifyOnError: false,
    resourceKey,
    resolveRevision: stageRecoveryResourceRevision,
  });
  const dataMatches =
    stageRecoveryResourceMatchesIdentity(resource.data, sessionIdentity) &&
    (!resource.data?.notice || resource.data.run_id === activeRunId);

  useEffect(() => {
    if (
      enabled &&
      sessionIdentity &&
      resource.status === "ready" &&
      resource.data !== null &&
      !dataMatches
    ) {
      resources.invalidate(
        resourceKey,
        `stage-recovery-identity:${sessionResourceIdentityKey(sessionIdentity)}:${activeRunId ?? ""}`,
      );
    }
  }, [
    activeRunId,
    dataMatches,
    enabled,
    resource.data,
    resource.status,
    resourceKey,
    resources,
    sessionIdentity,
  ]);

  return {
    ...resource,
    activeRunId,
    data: dataMatches ? resource.data : null,
    sessionIdentity,
    sessionIdentityKey: sessionIdentity
      ? sessionResourceIdentityKey(sessionIdentity)
      : null,
    status:
      resource.data !== null && !dataMatches ? "loading" : resource.status,
  };
}

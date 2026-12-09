"use client";

import { useCallback, useEffect, useState } from "react";

import { SESSION_LIMIT_APPROVALS_PATH, WORKSPACE_LIMITS_PATH } from "@/kernel/api/apiPaths";
import type { LimitApprovalResource, LimitDecisionRequest } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { useResource } from "@/kernel/resources/useResource";
import { useSessionScopedResourceKey } from "@/kernel/resources/useSessionScopedResourceKey";
import { SESSION_STATUS_RESOURCE_KEY, useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import { LimitApprovalDialog } from "@/shared/domain/limits/LimitApprovalDialog";
import { Button } from "@/shared/ui/Button";

const ACTIVE_RUN_STATES = new Set(["running", "preparing", "queued", "stopping"]);

function approvalRevision(data: LimitApprovalResource[]) {
  return data.map(({ id, revision }) => `${id}:${revision}`).join("|");
}

export function LimitApprovalNotice() {
  const { api, resources } = useKernel();
  const { resourceKey: sessionResourceKey, sessionIdentity } =
    useSessionScopedResourceKey(SESSION_LIMIT_APPROVALS_PATH);
  const scope = sessionRequestScopeKey(sessionIdentity) ?? undefined;
  const runId = useSessionStatusSelector(
    (status) => status.data?.run?.run_id ?? null,
    { enabled: scope !== undefined },
  );
  const active = scope !== undefined && runId !== null;
  const resourceKey = runId === null ? sessionResourceKey : `${sessionResourceKey}:${runId}`;
  const solverState = useSessionStatusSelector(
    (status) => status.data?.solver.state ?? "",
    { enabled: active },
  );
  const load = useCallback(({ signal }: { signal: AbortSignal }) =>
    api.workspace.limitApprovals({ signal, sessionScopeKey: scope }),
  [api, scope]);

  const result = useResource<LimitApprovalResource[]>({
    enabled: active,
    load,
    resourceKey,
    revisionKey: SESSION_STATUS_RESOURCE_KEY,
    resolveRevision: approvalRevision,
    notifyOnError: false,
  });
  const refresh = result.refetch;
  // Workers can publish a budget decision point between solver state changes.
  useEffect(() => {
    if (!active || !ACTIVE_RUN_STATES.has(solverState)) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") refresh();
    }, 2_500);
    return () => window.clearInterval(timer);
  }, [active, solverState, refresh]);

  const [closedId, setClosedId] = useState<string | null>(null);
  const [reviewId, setReviewId] = useState<string | null>(null);
  if (!active) return null;

  const awaiting = result.data?.find((item) => item.status === "awaiting_limit_confirmation");
  const informational = result.data?.find(
    (item) => item.status === "warning" && item.id !== closedId,
  );
  const approval = awaiting ?? informational;
  if (!approval) return null;
  const open = approval.id === reviewId
    || (approval.status === "awaiting_limit_confirmation" && approval.id !== closedId);

  const setOpen = (next: boolean) => {
    if (next) setReviewId(approval.id);
    else {
      setClosedId(approval.id);
      setReviewId(null);
    }
  };

  const onDecision = async (action: LimitDecisionRequest["action"]) => {
    const saved = await api.workspace.decideLimit(approval.id, {
      action,
      expected_revision: approval.revision,
    }, { sessionScopeKey: scope });
    resources.invalidate(resourceKey, `${saved.id}:${saved.revision}`);
    if (action === "raise_and_continue") {
      resources.invalidate(WORKSPACE_LIMITS_PATH, saved.policy_revision + 1);
    }
    refresh();
  };

  return (
    <>
      <Button type="button" size="sm" variant="secondary" onClick={() => setOpen(true)}>
        {awaiting ? "Review resource limit" : "Review budget warning"}
      </Button>
      <LimitApprovalDialog
        key={approval.id}
        approval={approval}
        open={open}
        onOpenChange={setOpen}
        onDecision={onDecision}
      />
    </>
  );
}

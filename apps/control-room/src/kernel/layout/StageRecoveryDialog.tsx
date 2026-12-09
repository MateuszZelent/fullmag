"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import type {
  SimulationPreparationResource,
  StageExecutionResource,
  StageRecoveryNotice,
} from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import type { StageRecoveryResourceState } from "../resources/stageRecoveryResources";
import type { ResourceResult } from "../resources/resourceTypes";
import { sessionRequestScopeKey } from "../resources/sessionResourceIdentity";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

import {
  isStageRecoveryAttemptAcknowledged,
  stageRecoveryFailureKey,
  type StageRecoveryRetryAttempt,
} from "./stageRecoveryDialogModel";
import {
  requestStageRecoverySettingsDialog,
  subscribeStageRecoveryDialogOpenRequest,
} from "./stageRecoveryDialogRequest";

type RetryState =
  | { readonly kind: "idle" }
  | ({
      readonly attempt: StageRecoveryRetryAttempt;
      readonly notice: StageRecoveryNotice;
    } & (
      | { readonly kind: "submitting" }
      | { readonly kind: "waiting"; readonly disposition: "accepted" | "replayed" }
      | { readonly kind: "error"; readonly message: string }
    ));

const IDLE: RetryState = { kind: "idle" };

function errorMessage(error: unknown): string {
  return error instanceof Error && error.message.trim()
    ? error.message
    : "The exact failed stage could not be retried. The study remains paused.";
}

function friendlyStageKindLabel(kind: string): string {
  const friendlyKind: Record<string, string> = {
    eigensolve: "Eigensolve",
    eigenmodes: "Eigensolve",
    relax: "Relax",
    relaxation: "Relax",
  };
  return friendlyKind[kind.toLowerCase()] ?? kind;
}

function stageDescription(notice: StageRecoveryNotice): string {
  const kind = notice.stage_kind?.trim();
  return kind
    ? `${friendlyStageKindLabel(kind)} · ${notice.stage_id}`
    : notice.stage_id;
}

interface StageRecoveryDialogProps {
  readonly preparation: SimulationPreparationResource | null;
  readonly refetchPreparation?: () => void;
  readonly resource: StageRecoveryResourceState;
  readonly stageExecution: ResourceResult<StageExecutionResource | null>;
}

export function StageRecoveryDialogHost(props: StageRecoveryDialogProps) {
  const { activeRunId, sessionIdentityKey } = props.resource;
  return (
    <ScopedStageRecoveryDialog
      key={JSON.stringify([sessionIdentityKey, activeRunId])}
      {...props}
    />
  );
}

function ScopedStageRecoveryDialog({
  preparation,
  refetchPreparation,
  resource,
  stageExecution,
}: StageRecoveryDialogProps) {
  const { api } = useKernel();
  const { data, refetch: refetchRecovery, sessionIdentity, sessionIdentityKey } = resource;
  const { data: execution, refetch: refetchExecution } = stageExecution;
  const notice = data?.notice ?? null;
  const runId = data?.run_id ?? null;
  const scopeKey = sessionRequestScopeKey(sessionIdentity);
  const [dismissedFailureKey, setDismissedFailureKey] = useState<string | null>(null);
  const [retryState, setRetryState] = useState<RetryState>(IDLE);
  const leavePausedButtonRef = useRef<HTMLButtonElement>(null);
  const failureKeyRef = useRef<string | null>(null);
  const retryAbortRef = useRef<AbortController | null>(null);

  const retryAcknowledged =
    (retryState.kind === "waiting" || retryState.kind === "error") &&
    isStageRecoveryAttemptAcknowledged({
      attempt: retryState.attempt,
      preparation,
      resource: data,
      sessionIdentity,
      stageExecution: execution,
    });
  if (retryAcknowledged) setRetryState(IDLE);
  const currentRetry = retryAcknowledged ? IDLE : retryState;
  const displayNotice = notice ?? (currentRetry.kind === "idle" ? null : currentRetry.notice);
  const displayRunId = runId ?? (currentRetry.kind === "idle" ? null : currentRetry.attempt.runId);
  const displayFailureKey = stageRecoveryFailureKey(displayNotice, sessionIdentity);
  const dialogOpen = displayFailureKey !== null && displayFailureKey !== dismissedFailureKey;
  const retryIsForDisplayedFailure =
    currentRetry.kind !== "idle" && currentRetry.attempt.failureId === displayNotice?.failure_id;
  const retryIsWaiting = retryIsForDisplayedFailure && currentRetry.kind === "waiting";
  const retryIsSubmitting = retryIsForDisplayedFailure && currentRetry.kind === "submitting";
  const retryError = retryIsForDisplayedFailure && currentRetry.kind === "error"
    ? currentRetry.message
    : null;

  useLayoutEffect(() => {
    failureKeyRef.current = displayFailureKey;
    return () => { failureKeyRef.current = null; };
  }, [displayFailureKey]);
  useEffect(() => () => {
    retryAbortRef.current?.abort();
  }, []);
  useEffect(() => subscribeStageRecoveryDialogOpenRequest(() => {
    if (failureKeyRef.current) setDismissedFailureKey(null);
  }), []);

  const refreshRecovery = useCallback((phase: StageRecoveryNotice["phase"]) => {
    refetchRecovery();
    if (phase === "execution") refetchExecution();
    else refetchPreparation?.();
  }, [refetchRecovery, refetchExecution, refetchPreparation]);

  useEffect(() => {
    if (currentRetry.kind !== "waiting") return;
    const timer = window.setInterval(() => refreshRecovery(currentRetry.attempt.phase), 1_500);
    return () => window.clearInterval(timer);
  }, [currentRetry, refreshRecovery]);

  const onRetry = async () => {
    if (
      !notice?.can_retry || !runId || !scopeKey || !sessionIdentityKey ||
      retryIsWaiting || retryAbortRef.current
    ) return;

    const controller = new AbortController();
    retryAbortRef.current = controller;
    const attempt: StageRecoveryRetryAttempt = {
      catalogRevision: notice.catalog_revision,
      failureId: notice.failure_id,
      phase: notice.phase,
      preparationId: preparation?.preparation_id ?? null,
      preparationRevision: preparation?.revision ?? null,
      runId,
      sessionIdentityKey,
      stageId: notice.stage_id,
    };
    setRetryState({ attempt, kind: "submitting", notice });

    try {
      const result = await api.simulation.stageRecovery.retry(
        {
          run_id: runId,
          failure_id: notice.failure_id,
          expected_catalog_revision: notice.catalog_revision,
        },
        { priority: "high", sessionScopeKey: scopeKey, signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      if (result.failure_id !== notice.failure_id || result.run_id !== runId) {
        throw new Error("The retry acknowledgment did not match the failed stage.");
      }
      setRetryState({ attempt, disposition: result.disposition, kind: "waiting", notice });
      refreshRecovery(attempt.phase);
    } catch (error) {
      if (controller.signal.aborted) return;
      setRetryState({ attempt, kind: "error", message: errorMessage(error), notice });
      refreshRecovery(attempt.phase);
    } finally {
      if (retryAbortRef.current === controller) retryAbortRef.current = null;
    }
  };

  const setDialogOpen = (open: boolean) => {
    setDismissedFailureKey(open ? null : displayFailureKey);
  };
  const onChangeSettings = () => {
    if (!displayNotice) return;
    setDialogOpen(false);
    const requested = requestStageRecoverySettingsDialog({
      failureId: displayNotice.failure_id,
      onClosed: () => {
        if (displayFailureKey && failureKeyRef.current === displayFailureKey) {
          setDismissedFailureKey(null);
        }
      },
    });
    if (!requested) setDialogOpen(true);
  };

  if (!displayNotice) return null;
  const canRetry = Boolean(notice?.can_retry && runId && !retryIsSubmitting && !retryIsWaiting);
  const retryUnavailableReason = retryIsWaiting || retryIsSubmitting || (retryError && !notice)
    ? null
    : !notice?.can_retry
    ? notice?.retry_unavailable_reason?.trim() ||
      "The backend has not approved retrying this stage."
    : !runId
      ? "The backend did not provide a run ID for an exact retry."
      : null;

  return (
    <>
      {!dialogOpen ? (
        <aside
          aria-label="Simulation stage recovery"
          className="fm-simulation-startup__restore fm-stage-recovery-notice"
        >
          <Button
            onClick={() => setDialogOpen(true)}
            size="sm"
            type="button"
          >
            {retryIsSubmitting || retryIsWaiting ? "Show retry progress" : "Review failure"}
          </Button>
        </aside>
      ) : null}
      <Dialog
        onOpenChange={setDialogOpen}
        open={dialogOpen}
      >
        <DialogContent
          aria-describedby="fm-stage-recovery-description"
          className="fm-stage-recovery-dialog"
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            leavePausedButtonRef.current?.focus();
          }}
          onInteractOutside={(event) => event.preventDefault()}
          role="alertdialog"
        >
          <DialogHeader>
            <DialogTitle>
              {displayNotice.phase === "preparation"
                ? "Simulation preparation failed"
                : "Simulation stage failed"}
            </DialogTitle>
            <DialogDescription id="fm-stage-recovery-description">
              {displayNotice.phase === "preparation"
                ? "Preparation stopped before the study could continue."
                : "The study remains open and paused at the failed stage."}
            </DialogDescription>
          </DialogHeader>

          <div className="fm-dialog__body">
            <section aria-labelledby="fm-stage-recovery-error-title">
              <h3 id="fm-stage-recovery-error-title">What happened</h3>
              <p className="fm-dialog__error" role="alert">
                {displayNotice.message}
              </p>
            </section>
            <dl className="fm-dialog__details">
              <div className="fm-dialog__details-row">
                <dt className="fm-dialog__details-label">Stage</dt>
                <dd className="fm-dialog__details-value" title={displayNotice.stage_id}>
                  {stageDescription(displayNotice)}
                </dd>
              </div>
              {displayNotice.last_completed_stage_id ? (
                <div className="fm-dialog__details-row">
                  <dt className="fm-dialog__details-label">Last completed stage</dt>
                  <dd
                    className="fm-dialog__details-value"
                    title={displayNotice.last_completed_stage_id}
                  >
                    {displayNotice.last_completed_stage_kind
                      ? `${friendlyStageKindLabel(displayNotice.last_completed_stage_kind)} · `
                      : ""}
                    {displayNotice.last_completed_stage_id}
                  </dd>
                </div>
              ) : null}
              {displayRunId ? (
                <div className="fm-dialog__details-row">
                  <dt className="fm-dialog__details-label">Run</dt>
                  <dd className="fm-dialog__details-value" title={displayRunId}>
                    <code className="break-all">{displayRunId}</code>
                  </dd>
                </div>
              ) : null}
            </dl>
            {retryIsSubmitting ? (
              <p role="status">Submitting an exact retry for this failed stage…</p>
            ) : null}
            {retryIsWaiting ? (
              <p role="status">
                Retry {currentRetry.kind === "waiting" ? currentRetry.disposition : "accepted"}; waiting for the backend to begin this stage.
              </p>
            ) : null}
            {retryError ? (
              <p className="fm-dialog__error" role="alert">{retryError}</p>
            ) : null}
            {retryUnavailableReason ? (
              <p className="fm-dialog__error" role="status">
                Retry unavailable: {retryUnavailableReason}
              </p>
            ) : null}
          </div>

          <DialogFooter>
            <Button
              disabled={retryIsSubmitting || retryIsWaiting}
              onClick={onChangeSettings}
              size="sm"
              type="button"
              variant="secondary"
            >
              Change settings
            </Button>
            <Button
              autoFocus
              onClick={() => setDialogOpen(false)}
              ref={leavePausedButtonRef}
              size="sm"
              type="button"
              variant="secondary"
            >
              {retryIsSubmitting || retryIsWaiting ? "Hide progress" : "Leave paused"}
            </Button>
            {notice?.can_retry && runId ? (
              <Button
                disabled={!canRetry}
                onClick={onRetry}
                size="sm"
                type="button"
              >
                {retryIsSubmitting || retryIsWaiting
                  ? "Waiting for this stage"
                  : "Retry failed stage"}
              </Button>
            ) : null}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

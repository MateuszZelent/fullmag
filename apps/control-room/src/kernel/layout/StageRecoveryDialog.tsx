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
import { stageDescription, stageRecoveryMessage } from "./stageRecoveryPresentation";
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
      | { readonly kind: "waiting" }
      | { readonly kind: "error"; readonly message: string }
    ));

const IDLE: RetryState = { kind: "idle" };

function errorMessage(error: unknown): string {
  return error instanceof Error && error.message.trim()
    ? error.message
    : "The exact failed stage could not be retried. The study remains paused.";
}

function stageRecoveryDisplay(
  notice: StageRecoveryNotice | null,
  runId: string | null,
  currentRetry: RetryState,
) {
  const displayNotice = notice ?? (currentRetry.kind === "idle" ? null : currentRetry.notice);
  const displayRunId = runId ?? (currentRetry.kind === "idle" ? null : currentRetry.attempt.runId);
  const retryIsForDisplayedFailure =
    currentRetry.kind !== "idle" && currentRetry.attempt.failureId === displayNotice?.failure_id;
  const retryIsWaiting = retryIsForDisplayedFailure && currentRetry.kind === "waiting";
  const retryIsSubmitting = retryIsForDisplayedFailure && currentRetry.kind === "submitting";
  const retryError = retryIsForDisplayedFailure && currentRetry.kind === "error"
    ? currentRetry.message
    : null;

  const retryProgress = retryIsSubmitting
    ? "Submitting a retry for this stage…"
    : retryIsWaiting
      ? "Retry confirmed. Still waiting for the backend to begin this stage."
      : null;
  const canRetry = Boolean(notice?.can_retry && runId && !retryProgress);
  const retryUnavailableReason = retryProgress || (retryError && !notice)
    ? null
    : !notice?.can_retry
    ? notice?.retry_unavailable_reason?.trim() ||
      "The backend has not approved retrying this stage."
    : !runId
      ? "The backend did not provide a run ID for an exact retry."
      : null;

  return {
    displayNotice, displayRunId, canRetry, retryProgress, retryError, retryUnavailableReason,
  };
}

function DetailRow({ label, value }: { readonly label: string; readonly value: string }) {
  return (
    <div className="fm-dialog__details-row">
      <dt className="fm-dialog__details-label">{label}</dt>
      <dd className="fm-dialog__details-value">{value}</dd>
    </div>
  );
}

function StageFailureHeader({ phase }: { readonly phase: StageRecoveryNotice["phase"] }) {
  const preparing = phase === "preparation";
  return (
    <DialogHeader>
      <DialogTitle>
        {preparing ? "Simulation preparation failed" : "Simulation stage failed"}
      </DialogTitle>
      <DialogDescription id="fm-stage-recovery-description">
        {preparing
          ? "Preparation stopped before the study could continue."
          : "The study remains open and paused at the failed stage."}
      </DialogDescription>
    </DialogHeader>
  );
}

function verifiedCheckpoint(notice: StageRecoveryNotice | null) {
  const step = notice?.checkpoint_step;
  const time = notice?.checkpoint_time_s;
  const digest = notice?.checkpoint_sha256;
  if (
    notice?.phase !== "execution" || !notice.can_retry ||
    typeof step !== "number" || !Number.isSafeInteger(step) || step < 1 ||
    typeof time !== "number" || !Number.isFinite(time) || time < 0 ||
    !digest || !/^[a-f0-9]{64}$/.test(digest)
  ) return null;
  return { step, time, digest };
}

function StageFailureDetails({
  canRetry,
  notice,
  runId,
}: {
  readonly canRetry: boolean;
  readonly notice: StageRecoveryNotice;
  readonly runId: string | null;
}) {
  const message = stageRecoveryMessage(notice.message);
  const previousId = notice.last_completed_stage_id;
  const checkpoint = verifiedCheckpoint(notice);
  return (
    <>
      <section aria-labelledby="fm-stage-recovery-error-title">
        <h3 id="fm-stage-recovery-error-title">What happened</h3>
        <p
          id="fm-stage-recovery-message"
          className="fm-dialog__error fm-stage-recovery-dialog__message"
          role="alert"
        >
          {message}
        </p>
      </section>
      <dl className="fm-dialog__details">
        <DetailRow label="Stage" value={stageDescription(notice.stage_id, notice.stage_kind)} />
        {previousId ? (
          <DetailRow
            label="Last completed stage"
            value={stageDescription(previousId, notice.last_completed_stage_kind)}
          />
        ) : null}
        {checkpoint ? (
          <DetailRow
            label="Last saved state"
            value={`Step ${checkpoint.step} at ${checkpoint.time.toExponential(5)} s`}
          />
        ) : null}
      </dl>
      {canRetry && checkpoint ? (
        <p>Resume continues from the saved state. Earlier samples stay in the previous attempt and are excluded from the new results. Restart runs this stage from the beginning.</p>
      ) : canRetry && notice.phase === "execution" && previousId ? (
        <p>Retry restarts only this stage. Completed stages keep their results.</p>
      ) : null}
      <details className="fm-stage-recovery-dialog__technical">
        <summary>Technical details</summary>
        <dl className="fm-dialog__details">
          {message !== notice.message ? (
            <DetailRow label="Solver message" value={notice.message} />
          ) : null}
          <DetailRow label="Stage ID" value={notice.stage_id} />
          {previousId ? <DetailRow label="Last completed ID" value={previousId} /> : null}
          {runId ? <DetailRow label="Run ID" value={runId} /> : null}
        </dl>
      </details>
    </>
  );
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
  const {
    displayNotice, displayRunId, canRetry, retryProgress, retryError, retryUnavailableReason,
  } = stageRecoveryDisplay(notice, runId, currentRetry);
  const displayFailureKey = stageRecoveryFailureKey(displayNotice, sessionIdentity);
  const dialogOpen = displayFailureKey !== null && displayFailureKey !== dismissedFailureKey;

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

  const checkpoint = verifiedCheckpoint(notice);
  const onRetry = async (resumeDigest?: string) => {
    if (
      !notice?.can_retry || !runId || !scopeKey || !sessionIdentityKey ||
      retryProgress || retryAbortRef.current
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
          ...(resumeDigest ? { resume_checkpoint_sha256: resumeDigest } : {}),
        },
        { priority: "high", sessionScopeKey: scopeKey, signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      if (result.failure_id !== notice.failure_id || result.run_id !== runId) {
        throw new Error("The retry acknowledgment did not match the failed stage.");
      }
      setRetryState({ attempt, kind: "waiting", notice });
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
            {retryProgress ? "Show retry progress" : "Review failure"}
          </Button>
        </aside>
      ) : null}
      <Dialog
        onOpenChange={setDialogOpen}
        open={dialogOpen}
      >
        <DialogContent
          aria-describedby="fm-stage-recovery-description fm-stage-recovery-message"
          className="fm-stage-recovery-dialog"
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            leavePausedButtonRef.current?.focus();
          }}
          onInteractOutside={(event) => event.preventDefault()}
          role="alertdialog"
        >
          <StageFailureHeader phase={displayNotice.phase} />

          <div className="fm-dialog__body">
            <StageFailureDetails
              canRetry={canRetry}
              key={displayNotice.failure_id}
              notice={displayNotice}
              runId={displayRunId}
            />
            {retryProgress ? <p role="status">{retryProgress}</p> : null}
            {retryError ? (
              <p className="fm-dialog__error" role="alert">{retryError}</p>
            ) : null}
            {retryUnavailableReason ? (
              <p className="fm-dialog__error" role="status">
                You cannot retry this stage yet. {retryUnavailableReason}
              </p>
            ) : null}
          </div>

          <DialogFooter>
            <Button
              disabled={Boolean(retryProgress)}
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
              {retryProgress ? "Hide progress" : "Leave paused"}
            </Button>
            {notice?.can_retry && runId ? (
              <Button
                disabled={!canRetry}
                onClick={() => void onRetry()}
                size="sm"
                type="button"
                variant={checkpoint ? "secondary" : "primary"}
              >
                {retryProgress
                  ? "Waiting for this stage"
                  : checkpoint ? "Restart stage" : "Retry failed stage"}
              </Button>
            ) : null}
            {checkpoint && runId && !retryProgress ? (
              <Button
                disabled={!canRetry}
                onClick={() => void onRetry(checkpoint.digest)}
                size="sm"
                type="button"
              >
                Resume from step {checkpoint.step}
              </Button>
            ) : null}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

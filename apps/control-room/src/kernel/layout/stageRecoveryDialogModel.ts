import type {
  SimulationPreparationResource,
  StageExecutionResource,
  StageRecoveryNotice,
  StageRecoveryResource,
} from "../api/apiTypes";
import type { CommandFeedbackNotice } from "../commands/CommandFeedbackController";
import {
  sessionResourceIdentityKey,
  sessionResourceIdentitiesEqual,
  sessionRequestScopeKey,
  type SessionResourceIdentity,
} from "../resources/sessionResourceIdentity";
import { stageRecoveryResourceMatchesIdentity } from "../resources/stageRecoveryResources";

export interface StageRecoveryRetryAttempt {
  readonly catalogRevision: number;
  readonly failureId: string;
  readonly phase: StageRecoveryNotice["phase"];
  readonly preparationId: string | null;
  readonly preparationRevision: number | null;
  readonly runId: string;
  readonly sessionIdentityKey: string;
  readonly stageId: string;
}

export function stageRecoveryFailureKey(
  notice: StageRecoveryNotice | null | undefined,
  identity: SessionResourceIdentity | null,
): string | null {
  if (!notice || !identity) return null;
  return JSON.stringify([sessionResourceIdentityKey(identity), notice.failure_id]);
}

export function isManagedRecoveryCommandFeedback(
  feedback: CommandFeedbackNotice,
  sessionIdentity: SessionResourceIdentity | null,
  resource: StageRecoveryResource | null,
): boolean {
  const notice = resource?.notice;
  if (
    feedback.tone !== "error" ||
    feedback.status !== "failed" ||
    !sessionIdentity ||
    !stageRecoveryResourceMatchesIdentity(resource, sessionIdentity) ||
    feedback.sessionScopeKey !== sessionRequestScopeKey(sessionIdentity) ||
    !notice
  ) {
    return false;
  }

  switch (feedback.commandId) {
    case "study.execute-stage":
      return notice.phase === "execution";
    case "study.build-and-run":
      return notice.phase === "preparation";
    case "study.run":
      return true;
    default:
      return false;
  }
}

export function isStageRecoveryAttemptAcknowledged({
  attempt,
  preparation,
  resource,
  sessionIdentity,
  stageExecution,
}: {
  readonly attempt: StageRecoveryRetryAttempt;
  readonly preparation: SimulationPreparationResource | null;
  readonly resource: StageRecoveryResource | null;
  readonly sessionIdentity: SessionResourceIdentity | null;
  readonly stageExecution: StageExecutionResource | null;
}): boolean {
  if (
    !sessionIdentity ||
    attempt.sessionIdentityKey !== sessionResourceIdentityKey(sessionIdentity) ||
    !stageRecoveryResourceMatchesIdentity(resource, sessionIdentity)
  ) {
    return false;
  }

  if (resource?.run_id !== attempt.runId) return false;
  if (resource.notice) return resource.notice.failure_id !== attempt.failureId;

  if (attempt.phase === "preparation") {
    if (!preparation) return false;
    const preparationAdvanced =
      attempt.preparationId !== null &&
      (preparation.preparation_id !== attempt.preparationId ||
        (attempt.preparationRevision !== null &&
          preparation.revision > attempt.preparationRevision));
    if (preparation.status === "failed") return preparationAdvanced;
    return attempt.preparationId === null || preparationAdvanced;
  }

  if (
    !stageExecution ||
    !sessionResourceIdentitiesEqual(
      {
        sessionId: stageExecution.session_id,
        sessionEpoch: stageExecution.session_epoch,
        requestScopeEpoch: stageExecution.request_scope_epoch,
      },
      sessionIdentity,
    ) ||
    stageExecution.run_id !== attempt.runId
  ) {
    return false;
  }

  const stage = stageExecution.stages.find(
    (candidate) => candidate.stage_id === attempt.stageId,
  );
  return Boolean(
    stage &&
      ["active", "running", "completed"].includes(
        stage.status,
      ),
  );
}

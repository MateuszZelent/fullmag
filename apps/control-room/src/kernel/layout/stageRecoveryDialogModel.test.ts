import { describe, expect, it } from "vitest";

import type {
  SimulationPreparationResource,
  StageExecutionResource,
  StageRecoveryNotice,
  StageRecoveryResource,
} from "../api/apiTypes";
import {
  isStageRecoveryAttemptAcknowledged,
  type StageRecoveryRetryAttempt,
} from "./stageRecoveryDialogModel";
import {
  sessionResourceIdentityKey,
  type SessionResourceIdentity,
} from "../resources/sessionResourceIdentity";

const identity: SessionResourceIdentity = {
  requestScopeEpoch: "api-instance:scope-a",
  sessionEpoch: "session-a@1700000000000",
  sessionId: "session-a",
};

const attempt: StageRecoveryRetryAttempt = {
  catalogRevision: 17,
  failureId: "failure-a",
  phase: "preparation",
  preparationId: "prep-a",
  preparationRevision: 8,
  runId: "run-a",
  sessionIdentityKey: sessionResourceIdentityKey(identity),
  stageId: "mesh",
};

const notice: StageRecoveryNotice = {
  can_retry: true,
  catalog_revision: 17,
  failure_id: "failure-a",
  message: "Preparation stopped.",
  phase: "preparation",
  stage_id: "mesh",
};

function recoveryResource(
  value: StageRecoveryNotice | null = notice,
  overrides: Partial<StageRecoveryResource> = {},
): StageRecoveryResource {
  return {
    request_scope_epoch: identity.requestScopeEpoch,
    run_id: "run-a",
    session_epoch: identity.sessionEpoch,
    session_id: identity.sessionId,
    notice: value,
    ...overrides,
  } as StageRecoveryResource;
}

function preparation(
  revision: number,
  status: string,
  preparationId = "prep-a",
): SimulationPreparationResource {
  return {
    preparation_id: preparationId,
    revision,
    status,
  } as SimulationPreparationResource;
}

function stageExecution(
  status: string,
  overrides: Partial<StageExecutionResource> = {},
): StageExecutionResource {
  return {
    request_scope_epoch: identity.requestScopeEpoch,
    run_id: "run-a",
    revision: 3,
    runtime_state: "failed",
    session_epoch: identity.sessionEpoch,
    session_id: identity.sessionId,
    stages: [{ stage_id: "stage-2", status }],
    ...overrides,
  } as StageExecutionResource;
}

describe("stage recovery retry acknowledgment", () => {
  it("does not mistake the original failed preparation snapshot for a retry", () => {
    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt,
        preparation: preparation(8, "failed"),
        resource: recoveryResource(),
        sessionIdentity: identity,
        stageExecution: null,
      }),
    ).toBe(false);
  });

  it("accepts a newer failed preparation snapshot as the next paused error", () => {
    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt,
        preparation: preparation(9, "failed"),
        resource: recoveryResource(null),
        sessionIdentity: identity,
        stageExecution: null,
      }),
    ).toBe(true);
  });

  it("waits for a revision transition before accepting a nonterminal preparation status", () => {
    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt,
        preparation: preparation(8, "running"),
        resource: recoveryResource(null),
        sessionIdentity: identity,
        stageExecution: null,
      }),
    ).toBe(false);

    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt,
        preparation: preparation(9, "running"),
        resource: recoveryResource(null),
        sessionIdentity: identity,
        stageExecution: null,
      }),
    ).toBe(true);
  });

  it("accepts the same failure identity only after its preparation identity changes", () => {
    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt,
        preparation: preparation(1, "failed", "prep-b"),
        resource: recoveryResource(null),
        sessionIdentity: identity,
        stageExecution: null,
      }),
    ).toBe(true);
  });

  it("requires the exact failed execution stage to leave failed state in the same scope", () => {
    const executionAttempt = {
      ...attempt,
      phase: "execution" as const,
      stageId: "stage-2",
    };
    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt: executionAttempt,
        preparation: null,
        resource: recoveryResource(null),
        sessionIdentity: identity,
        stageExecution: stageExecution("failed"),
      }),
    ).toBe(false);

    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt: executionAttempt,
        preparation: null,
        resource: recoveryResource(null),
        sessionIdentity: identity,
        stageExecution: stageExecution("pending"),
      }),
    ).toBe(false);

    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt: executionAttempt,
        preparation: null,
        resource: recoveryResource(null),
        sessionIdentity: identity,
        stageExecution: stageExecution("running"),
      }),
    ).toBe(true);

    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt: executionAttempt,
        preparation: null,
        resource: recoveryResource(null),
        sessionIdentity: identity,
        stageExecution: stageExecution("pending", {
          request_scope_epoch: "api-instance:scope-b",
        }),
      }),
    ).toBe(false);
  });

  it("does not acknowledge a replacement run even if it has a new failure", () => {
    expect(
      isStageRecoveryAttemptAcknowledged({
        attempt,
        preparation: preparation(9, "failed"),
        resource: recoveryResource({ ...notice, failure_id: "failure-b" }, { run_id: "run-b" }),
        sessionIdentity: identity,
        stageExecution: null,
      }),
    ).toBe(false);
  });
});

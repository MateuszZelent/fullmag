"use client";

import { isStudyComputeKind } from "../commands/studyComputeObservations";
import { useCommandQueueResource } from "../resources/studyRuntimeResources";
import { useSessionStatusSelector } from "../resources/useSessionStatus";
import { commandQueueNeedsRefresh, isActiveRuntimeCommandStatus } from "./runtimeCommandStatus";
import {
  resolveRuntimeUserSolvePhase,
  type RuntimeUserSolvePhase,
  type RuntimeUserSolvePhaseSource,
} from "./runtimeStateDisplay";

/** The same runtime wait state covers manual startup and an already accepted Study. */
export function useRuntimeUserSolvePhase(
  source: RuntimeUserSolvePhaseSource | null,
): RuntimeUserSolvePhase | null {
  const phase = source ? resolveRuntimeUserSolvePhase(source) : null;
  const waiting = phase === "awaiting_user_solve";
  const revision = useSessionStatusSelector(
    ({ data }) => data?.resources?.commands_revision ?? 0,
    { enabled: waiting },
  );
  const queue = useCommandQueueResource({ enabled: waiting && revision > 0 });
  if (!waiting || revision === 0) return phase;

  // A refresh can retain a current queue with a stale resource status.
  if (!queue.data || commandQueueNeedsRefresh(queue.data.revision, revision)) {
    return "checking_compute";
  }
  const compute = queue.data.commands.find((entry) =>
    isStudyComputeKind(entry.kind) && isActiveRuntimeCommandStatus(entry.status),
  );
  if (!compute) return phase;
  return compute.status === "pending" || compute.status === "queued"
    ? "preparing_model"
    : "compute_accepted";
}

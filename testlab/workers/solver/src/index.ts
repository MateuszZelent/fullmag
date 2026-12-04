import type { WorkerClaimAssignment } from "@testlab/contracts";
import { WorkerProtocolClient } from "@testlab/worker-common";

/**
 * Stage 2 adapter interface for headless solver execution (`scenario.py`).
 * Kept decoupled from the TestLab catalog, queue, and portal UI.
 */
export interface SolverTargetAdapter {
  readonly adapterId: string;
  readonly supportsCancel: boolean;
  checkReady(): Promise<{ ready: boolean; detail: string }>;
  submitAttempt(assignment: WorkerClaimAssignment): Promise<{ targetExecutionId: string }>;
  reconcile(attemptId: string, targetExecutionId: string | null): Promise<{ state: string }>;
}

export function createSolverWorkerClient(baseUrl: string, workerToken?: string): WorkerProtocolClient {
  return new WorkerProtocolClient({ baseUrl, workerToken });
}

export const SOLVER_WORKER_DEFAULTS = {
  worker_type: "runner-solver" as const,
  supported_modes: ["solver_headless"] as const,
  entrypoint: "scenario.py" as const,
};

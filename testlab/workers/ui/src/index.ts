import type { WorkerClaimAssignment } from "@testlab/contracts";
import { WorkerProtocolClient } from "@testlab/worker-common";

/**
 * Stage 2 adapter interface for Playwright UI execution (`scenario.spec.ts`)
 * and independent solver-evidence observation in `interface_and_solver` scope.
 */
export interface UiTargetObserverAdapter {
  readonly adapterId: string;
  readApplicationVersion(targetUrl: string): Promise<string | null>;
  resolveSolverExecutionLink(
    assignment: WorkerClaimAssignment,
  ): Promise<{ targetExecutionId: string | null; status: string }>;
}

export function createUiWorkerClient(baseUrl: string, workerToken?: string): WorkerProtocolClient {
  return new WorkerProtocolClient({ baseUrl, workerToken });
}

export const UI_WORKER_DEFAULTS = {
  worker_type: "runner-ui" as const,
  supported_modes: ["ui"] as const,
  entrypoint: "scenario.spec.ts" as const,
};

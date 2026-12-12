import type {
  AttemptArtifactRecord,
  AttemptEventRecord,
  AttemptLogEntry,
  AttemptStageRecord,
  LabRunRecord,
  LiveFrameRecord,
  PackageBundleRecord,
  RunAttemptRecord,
  WorkerArtifactUploadRequest,
  WorkerClaimAssignment,
  WorkerClaimRequest,
  WorkerCompleteAttemptRequest,
  WorkerEventBatchRequest,
  WorkerHeartbeatRequest,
  WorkerLiveFrameRequest,
  WorkerLogBatchRequest,
  WorkerRegisterInput,
  WorkerRegistrationRecord,
  WorkerStageUpdateRequest,
} from "@testlab/contracts";

export {
  defaultNvidiaGpuProbe,
  detectVisibleNvidiaGpus,
  isRealGpuUuid,
  parseNvidiaSmiGpuList,
  ProcessTelemetryCollector,
  type CollectedTelemetry,
  type GpuProbeFn,
  type GpuSample,
  type TelemetryCollectorOptions,
} from "./telemetry.js";
export {
  WorkerRunnerLoop,
  type AttemptExecutionContext,
  type AttemptExecutionResult,
  type AttemptExecutor,
  type ProvisionedTargetResult,
  type RepoSuiteExecutionResult,
  type WorkerRunnerLoopOptions,
} from "./runner.js";

export interface WorkerClientOptions {
  readonly baseUrl: string;
  readonly workerToken?: string;
}

export class WorkerProtocolError extends Error {
  readonly status: number;
  readonly body: unknown;

  constructor(status: number, message: string, body: unknown) {
    super(message);
    this.name = "WorkerProtocolError";
    this.status = status;
    this.body = body;
  }
}

/**
 * Shared HTTP client implementing the TestLab portal <-> worker contract.
 * Used by both `runner-solver` and `runner-ui` to register, claim attempts,
 * renew reservation leases, publish attempt events, and submit terminal evidence.
 */
export class WorkerProtocolClient {
  private readonly baseUrl: string;
  private readonly workerToken?: string;

  constructor(options: WorkerClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.workerToken = options.workerToken;
  }

  private async requestJson<T>(
    method: string,
    route: string,
    payload?: unknown,
  ): Promise<{ status: number; data: T | null }> {
    const headers: Record<string, string> = {
      Accept: "application/json",
    };
    if (payload !== undefined) {
      headers["Content-Type"] = "application/json";
    }
    if (this.workerToken) {
      headers.Authorization = `Bearer ${this.workerToken}`;
    }

    const response = await fetch(`${this.baseUrl}${route}`, {
      method,
      headers,
      body: payload !== undefined ? JSON.stringify(payload) : undefined,
    });

    if (response.status === 204) {
      return { status: 204, data: null };
    }

    const text = await response.text();
    const parsed = text ? (JSON.parse(text) as unknown) : null;
    if (!response.ok) {
      const msg =
        parsed && typeof parsed === "object" && "error" in parsed
          ? String((parsed as { error: unknown }).error)
          : `HTTP ${response.status}`;
      throw new WorkerProtocolError(response.status, msg, parsed);
    }
    return { status: response.status, data: parsed as T };
  }

  async register(input: WorkerRegisterInput): Promise<WorkerRegistrationRecord> {
    const { data } = await this.requestJson<{ worker: WorkerRegistrationRecord }>(
      "POST",
      "/api/workers/register",
      input,
    );
    return data!.worker;
  }

  async claimNext(input: WorkerClaimRequest): Promise<WorkerClaimAssignment | null> {
    const { status, data } = await this.requestJson<{ assignment: WorkerClaimAssignment | null }>(
      "POST",
      "/api/workers/claim",
      input,
    );
    if (status === 204 || !data) return null;
    return data.assignment;
  }

  async heartbeat(attemptId: string, input: WorkerHeartbeatRequest): Promise<RunAttemptRecord> {
    const { data } = await this.requestJson<{ attempt: RunAttemptRecord }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/heartbeat`,
      input,
    );
    return data!.attempt;
  }

  async postEvents(
    attemptId: string,
    input: WorkerEventBatchRequest,
  ): Promise<AttemptEventRecord[]> {
    const { data } = await this.requestJson<{ events: AttemptEventRecord[] }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/events`,
      input,
    );
    return data!.events;
  }

  async updateStage(
    attemptId: string,
    input: WorkerStageUpdateRequest,
  ): Promise<AttemptStageRecord> {
    const { data } = await this.requestJson<{ stage: AttemptStageRecord }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/stage`,
      input,
    );
    return data!.stage;
  }

  async appendLogs(
    attemptId: string,
    input: WorkerLogBatchRequest,
  ): Promise<AttemptLogEntry[]> {
    const { data } = await this.requestJson<{ logs: AttemptLogEntry[] }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/logs`,
      input,
    );
    return data!.logs;
  }

  async pushLiveFrame(
    attemptId: string,
    input: WorkerLiveFrameRequest,
  ): Promise<LiveFrameRecord> {
    const { data } = await this.requestJson<{ frame: LiveFrameRecord }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/live-frame`,
      input,
    );
    return data!.frame;
  }

  async requestProvision(
    attemptId: string,
    input: {
      worker_id: string;
      node_id?: string | null;
      checkout_id: string;
      target_commit?: string | null;
      needs_frontend?: boolean;
      mode?: "reuse_or_build" | "rebuild" | "cleanup" | "repo_suite" | "exec_solver";
      repo_suite_key?: string | null;
      exec_payload?: {
        script_rel_path: string;
        files: ReadonlyArray<{ path: string; content_base64: string }>;
        env: Readonly<Record<string, string>>;
        timeout_s: number;
      } | null;
      gpu_access?: "auto" | "disabled" | "required";
      ephemeral_dir?: string | null;
      backend_container?: string | null;
      attached_network?: string | null;
      attached_container?: string | null;
    },
  ): Promise<{ job_id: string; status: string }> {
    const { data } = await this.requestJson<{ job: { job_id: string; status: string } }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/provision`,
      input,
    );
    return data!.job;
  }

  async getProvisionJob(
    attemptId: string,
    jobId: string,
  ): Promise<{
    job_id: string;
    status: "pending" | "running" | "ready" | "failed";
    result: Record<string, unknown> | null;
    error: string | null;
  }> {
    const { data } = await this.requestJson<{
      job: {
        job_id: string;
        status: "pending" | "running" | "ready" | "failed";
        result: Record<string, unknown> | null;
        error: string | null;
      };
    }>(
      "GET",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/provision/${encodeURIComponent(jobId)}`,
    );
    return data!.job;
  }

  async fetchPackage(packageSha256: string): Promise<PackageBundleRecord> {
    const { data } = await this.requestJson<{ package: PackageBundleRecord }>(
      "GET",
      `/api/workers/packages/${encodeURIComponent(packageSha256)}`,
    );
    return data!.package;
  }

  async uploadArtifact(
    attemptId: string,
    input: WorkerArtifactUploadRequest,
  ): Promise<AttemptArtifactRecord> {
    const { data } = await this.requestJson<{ artifact: AttemptArtifactRecord }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/artifacts`,
      input,
    );
    return data!.artifact;
  }

  async completeAttempt(
    attemptId: string,
    input: WorkerCompleteAttemptRequest,
  ): Promise<LabRunRecord> {
    const { data } = await this.requestJson<{ run: LabRunRecord }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/complete`,
      input,
    );
    return data!.run;
  }
}

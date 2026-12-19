import { createHash } from "node:crypto";
import { createReadStream, statSync } from "node:fs";
import { putArtifactFile } from "./artifact-upload.js";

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
  materializePackageFile,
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
  readonly workerId?: string;
  readonly requestTimeoutMs?: number;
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
const DEFAULT_REQUEST_TIMEOUT_MS = 30_000;
const CLAIM_REQUEST_TIMEOUT_MS = 60_000;
const HEAVY_REQUEST_TIMEOUT_MS = 120_000;

export class WorkerProtocolClient {
  private readonly baseUrl: string;
  private readonly workerToken?: string;
  private readonly requestTimeoutMs?: number;
  private lastKnownWorkerId?: string;

  constructor(options: WorkerClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.workerToken = options.workerToken;
    this.requestTimeoutMs =
      typeof options.requestTimeoutMs === "number" &&
      Number.isFinite(options.requestTimeoutMs) &&
      options.requestTimeoutMs >= 1
        ? Math.trunc(options.requestTimeoutMs)
        : undefined;
    this.lastKnownWorkerId = options.workerId;
  }

  private resolveTimeoutMs(defaultMs: number): number {
    return this.requestTimeoutMs ?? defaultMs;
  }

  private async requestJson<T>(
    method: string,
    route: string,
    payload?: unknown,
    signal?: AbortSignal,
    timeoutMs?: number,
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

    const effectiveTimeoutMs = timeoutMs ?? this.resolveTimeoutMs(DEFAULT_REQUEST_TIMEOUT_MS);
    const timeoutController = new AbortController();
    const timer = setTimeout(() => {
      timeoutController.abort(
        new DOMException(
          `Worker HTTP ${method} ${route} timed out after ${effectiveTimeoutMs} ms`,
          "TimeoutError",
        ),
      );
    }, effectiveTimeoutMs);
    timer.unref?.();
    const effectiveSignal = signal
      ? AbortSignal.any([signal, timeoutController.signal])
      : timeoutController.signal;

    try {
      const response = await fetch(`${this.baseUrl}${route}`, {
        method,
        headers,
        signal: effectiveSignal,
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
    } finally {
      clearTimeout(timer);
    }
  }

  async register(input: WorkerRegisterInput): Promise<WorkerRegistrationRecord> {
    if (input.worker_id) {
      this.lastKnownWorkerId = input.worker_id;
    }
    const { data } = await this.requestJson<{ worker: WorkerRegistrationRecord }>(
      "POST",
      "/api/workers/register",
      input,
    );
    this.lastKnownWorkerId = data!.worker.worker_id;
    return data!.worker;
  }

  async claimNext(input: WorkerClaimRequest): Promise<WorkerClaimAssignment | null> {
    if (input.worker_id) {
      this.lastKnownWorkerId = input.worker_id;
    }
    const { status, data } = await this.requestJson<{ assignment: WorkerClaimAssignment | null }>(
      "POST",
      "/api/workers/claim",
      input,
      undefined,
      this.resolveTimeoutMs(CLAIM_REQUEST_TIMEOUT_MS),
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
      timeout_s?: number;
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
    signal?: AbortSignal,
  ): Promise<{ job_id: string; status: string }> {
    const { data } = await this.requestJson<{ job: { job_id: string; status: string } }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/provision`,
      input,
      signal,
    );
    return data!.job;
  }

  async getProvisionJob(
    attemptId: string,
    jobId: string,
    signal?: AbortSignal,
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
      undefined,
      signal,
      this.resolveTimeoutMs(CLAIM_REQUEST_TIMEOUT_MS),
    );
    return data!.job;
  }

  async fetchPackage(packageSha256: string, attemptId?: string): Promise<PackageBundleRecord> {
    const query =
      typeof attemptId === "string" && attemptId.trim().length > 0
        ? `?attempt_id=${encodeURIComponent(attemptId.trim())}`
        : "";
    const { data } = await this.requestJson<{ package: PackageBundleRecord }>(
      "GET",
      `/api/workers/packages/${encodeURIComponent(packageSha256)}${query}`,
      undefined,
      undefined,
      this.resolveTimeoutMs(HEAVY_REQUEST_TIMEOUT_MS),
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
      undefined,
      this.resolveTimeoutMs(HEAVY_REQUEST_TIMEOUT_MS),
    );
    return data!.artifact;
  }

  async uploadArtifactStream(input: {
    attemptId: string;
    workerId?: string;
    leaseToken: string;
    leaseGeneration: number;
    relativePath: string;
    filePath: string;
    contentType?: string;
    role?: "worker" | "observer";
  }): Promise<AttemptArtifactRecord> {
    const STREAM_HIGH_WATER_MARK = 256 * 1024;
    const st = statSync(input.filePath);
    if (!st.isFile()) {
      throw new Error(`Artifact path '${input.filePath}' is not a regular file.`);
    }

    const sha256 = await new Promise<string>((resolve, reject) => {
      const hasher = createHash("sha256");
      const rs = createReadStream(input.filePath, { highWaterMark: STREAM_HIGH_WATER_MARK });
      rs.on("data", (chunk: Buffer | string) => {
        hasher.update(chunk);
      });
      rs.on("error", (err) => {
        rs.destroy();
        reject(err);
      });
      rs.on("close", () => {
        if (rs.bytesRead !== st.size) {
          reject(new Error("Artifact size changed during hashing."));
          return;
        }
        resolve(hasher.digest("hex"));
      });
    });

    const role: "worker" | "observer" = input.role === "observer" ? "observer" : "worker";
    const headers: Record<string, string> = {
      Accept: "application/json",
      "Content-Type": input.contentType ?? "application/octet-stream",
      "Content-Length": String(st.size),
      "X-Lease-Token": input.leaseToken,
      "X-Lease-Generation": String(input.leaseGeneration),
      "X-Content-Sha256": sha256,
    };
    if (this.workerToken) {
      headers.Authorization = `Bearer ${this.workerToken}`;
    }
    const effectiveWorkerId = input.workerId ?? this.lastKnownWorkerId;
    if (effectiveWorkerId) {
      headers["X-Worker-Id"] = effectiveWorkerId;
    }

    const query = `?path=${encodeURIComponent(input.relativePath)}&role=${encodeURIComponent(role)}`;
    const url = new URL(`${this.baseUrl}/api/workers/attempts/${encodeURIComponent(input.attemptId)}/artifacts-stream${query}`);
    const { status, text } = await putArtifactFile(url, headers, input.filePath, st.size, STREAM_HIGH_WATER_MARK);
    const parsed = text ? (JSON.parse(text) as unknown) : null;
    if (status < 200 || status >= 300) {
      const msg =
        parsed && typeof parsed === "object" && "error" in parsed
          ? String((parsed as { error: unknown }).error)
          : `HTTP ${status}`;
      throw new WorkerProtocolError(status, msg, parsed);
    }
    return (parsed as { artifact: AttemptArtifactRecord }).artifact;
  }

  async completeAttempt(
    attemptId: string,
    input: WorkerCompleteAttemptRequest,
  ): Promise<LabRunRecord> {
    const { data } = await this.requestJson<{ run: LabRunRecord }>(
      "POST",
      `/api/workers/attempts/${encodeURIComponent(attemptId)}/complete`,
      input,
      undefined,
      this.resolveTimeoutMs(HEAVY_REQUEST_TIMEOUT_MS),
    );
    return data!.run;
  }
}

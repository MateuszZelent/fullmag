import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";

import type {
  AttemptArtifactRecord,
  AttemptEvidenceRecord,
  AttemptLogStream,
  AttemptStageKey,
  AttemptStageStatus,
  AttemptTelemetrySummary,
  AttemptTestCaseInput,
  BuildIdentitySnapshot,
  ExecutionLane,
  FdmGpuExecutionReceiptV2,
  FemGpuExecutionReceiptV1,
  FidelityCheckRecord,
  FidelityStatusKind,
  FunctionalVerdict,
  GpuDeviceDescriptor,
  GuardianReport,
  ResolvedSolverSpec,
  ScenarioMode,
  StageProvenanceRecord,
  Verdict,
  VisualHygieneVerdict,
  WorkerClaimAssignment,
  WorkerEventInput,
  WorkerLogLineInput,
  WorkerType,
} from "@testlab/contracts";

import type { WorkerProtocolClient } from "./index.js";

const CLEANUP_TIMEOUT_MS = 20_000;
const CLEANUP_MAX_TIMEOUT_MS = 180_000;
const CLEANUP_READ_TIMEOUT_MS = 5_000;
const TRANSIENT_HUB_RETRY_ATTEMPTS = 3;
const COMPLETE_ATTEMPT_RETRY_ATTEMPTS = 4;
const TRANSIENT_HUB_RETRY_BASE_DELAY_MS = 1_500;

const TRANSIENT_UPLOAD_MESSAGES = new Set([
  "Artifact upload timed out.",
  "Artifact upload closed without a response.",
  "Incomplete artifact upload response.",
]);
const TRANSIENT_SOCKET_CODES = new Set([
  "ECONNRESET",
  "EPIPE",
  "ETIMEDOUT",
  "ECONNREFUSED",
  "UND_ERR_CONNECT_TIMEOUT",
  "UND_ERR_HEADERS_TIMEOUT",
  "UND_ERR_BODY_TIMEOUT",
  "UND_ERR_SOCKET",
]);

function isTransientHubError(error: unknown): boolean {
  if (!error || typeof error !== "object") return false;
  if ("status" in error && typeof (error as { status?: unknown }).status === "number") {
    const status = (error as { status: number }).status;
    return status === 408 || status === 429 || status === 502 || status === 503 || status === 504;
  }
  const errName = (error as { name?: unknown }).name;
  if (errName === "TimeoutError") {
    return true;
  }
  if (
    error instanceof TypeError &&
    (error.message === "fetch failed" || error.message === "terminated")
  ) {
    return true;
  }
  if (error instanceof Error && TRANSIENT_UPLOAD_MESSAGES.has(error.message)) {
    return true;
  }
  const code = (error as { code?: unknown }).code;
  if (typeof code === "string" && TRANSIENT_SOCKET_CODES.has(code)) {
    return true;
  }
  const cause = (error as { cause?: unknown }).cause;
  if (cause && typeof cause === "object") {
    const causeCode = (cause as { code?: unknown }).code;
    if (typeof causeCode === "string" && TRANSIENT_SOCKET_CODES.has(causeCode)) {
      return true;
    }
  }
  return false;
}

async function retryTransientHubOp<T>(
  fn: () => Promise<T>,
  options: {
    readonly attempts?: number;
    readonly baseDelayMs?: number;
    readonly signal?: AbortSignal;
  } = {},
): Promise<T> {
  const attempts = Math.max(1, Math.trunc(options.attempts ?? TRANSIENT_HUB_RETRY_ATTEMPTS));
  const baseDelayMs = Math.max(10, Math.trunc(options.baseDelayMs ?? TRANSIENT_HUB_RETRY_BASE_DELAY_MS));
  let lastError: unknown;
  for (let attempt = 1; attempt <= attempts; attempt += 1) {
    try {
      return await fn();
    } catch (error) {
      lastError = error;
      if (options.signal?.aborted || attempt >= attempts || !isTransientHubError(error)) {
        throw error;
      }
      const delayMs = baseDelayMs * 2 ** (attempt - 1);
      await new Promise<void>((resolve, reject) => {
        let timer: ReturnType<typeof setTimeout> | undefined;
        const onAbort = () => {
          if (timer !== undefined) clearTimeout(timer);
          reject(options.signal?.reason ?? new Error("Operation aborted"));
        };
        timer = setTimeout(() => {
          options.signal?.removeEventListener("abort", onAbort);
          resolve();
        }, delayMs);
        if (options.signal) {
          options.signal.addEventListener("abort", onAbort, { once: true });
        }
      });
    }
  }
  throw lastError;
}
const HOUR_MS = 60 * 60 * 1000;
const CHECKOUT_CLAIM_TIMEOUT_MS = 8 * HOUR_MS;
// Cold CUDA dependencies can take over nine hours before the launcher's two
// four-hour publication phases (source sync and Make) have even started.
const MANAGED_CHECKOUT_TIMEOUT_MS = (12 + 4 + 4) * HOUR_MS;
// Cold Next.js dev compilation of `/workspace` can take ~2.5-10+ min on a fresh slot under load.
const MAX_FRONTEND_WARMUP_MS = 15 * 60 * 1000;

export interface ProvisionedTargetResult {
  readonly targetUrl: string;
  readonly backendApiUrl: string | null;
  readonly hostUrl: string | null;
  readonly checkoutId: string;
  readonly branch: string;
  readonly commitSha: string;
  readonly commitDate: string | null;
  readonly dirty: boolean;
  readonly sourceSnapshotSha256: string | null;
  readonly composeProject: string;
  readonly reusedRunningGroup: boolean;
  readonly backendContainer: string | null;
  readonly ephemeralDir: string | null;
  readonly resultsDir: string | null;
  readonly tempDir: string | null;
  readonly attachedNetwork: string | null;
  readonly attachedContainer: string | null;
}

export interface RepoSuiteExecutionResult {
  readonly checkoutId: string;
  readonly branch: string;
  readonly commitSha: string;
  readonly commitDate: string | null;
  readonly dirty: boolean;
  readonly sourceSnapshotSha256: string | null;
  readonly exitCode: number;
  readonly durationMs: number;
  readonly cases: readonly AttemptTestCaseInput[];
}

export interface BackendPythonExecResult {
  readonly exitCode: number;
  readonly durationMs: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly targetConfirmedStopped?: boolean;
  readonly rusage: { readonly cpuTimeS: number; readonly ramPeakBytes: number } | null;
  readonly outputFiles: ReadonlyArray<{ readonly path: string; readonly contentBase64: string }>;
}

export interface AttemptExecutionContext {
  readonly assignment: WorkerClaimAssignment;
  readonly workDir: string;
  readonly packageDir: string;
  readonly outputDir: string;
  readonly signal: AbortSignal;
  readonly isCancelled: () => boolean;
  readonly isTimedOut: () => boolean;
  readonly setTargetExecutionId: (targetExecutionId: string) => Promise<void>;
  readonly emitEvent: (event: WorkerEventInput) => Promise<void>;
  readonly updateStage: (
    stageKey: AttemptStageKey,
    status: AttemptStageStatus,
    options?: {
      title?: string;
      position?: number;
      summary?: string | null;
      targetCommit?: string | null;
      targetSoftwareVersion?: string | null;
    },
  ) => Promise<void>;
  readonly appendLog: (
    stageKey: AttemptStageKey,
    line: string,
    stream?: AttemptLogStream,
  ) => void;
  readonly appendLogs: (lines: readonly WorkerLogLineInput[]) => Promise<void>;
  readonly flushLogs: () => Promise<void>;
  readonly pushLiveFrame: (frame: {
    contentBase64: string;
    mimeType?: "image/jpeg" | "image/png";
    width?: number | null;
    height?: number | null;
    url?: string | null;
    activeStep?: string | null;
    activeAction?: string | null;
    capturedAt?: string;
  }) => Promise<void>;
  readonly provisionFullmagCheckout: (options: {
    checkoutId: string;
    targetCommit?: string | null;
    nodeId?: string | null;
    needsFrontend?: boolean;
    mode?: "reuse_or_build" | "rebuild";
    gpuAccess?: "auto" | "disabled" | "required";
    stageKey?: AttemptStageKey;
  }) => Promise<ProvisionedTargetResult>;
  readonly runRepoSuite: (options: {
    checkoutId: string;
    repoSuiteKey: string;
    targetCommit?: string | null;
    nodeId?: string | null;
    stageKey?: AttemptStageKey;
    timeoutS?: number;
  }) => Promise<RepoSuiteExecutionResult>;
  readonly executeFullmagBackendPython?: (options: {
    checkoutId: string;
    nodeId?: string | null;
    scriptRelPath: string;
    files: ReadonlyArray<{ path: string; contentBase64: string }>;
    env: Readonly<Record<string, string>>;
    timeoutS: number;
  }) => Promise<BackendPythonExecResult>;
  readonly fetchFullmagBuildIdentity: (apiBaseUrl: string) => Promise<BuildIdentitySnapshot | null>;
  readonly runWithWarmupBudget?: <T>(
    fn: (warmupSignal: AbortSignal) => Promise<T>,
    maxWarmupMs?: number,
  ) => Promise<T>;
  readonly cleanupFullmagEphemeralDir: (options: {
    checkoutId: string;
    backendContainer?: string | null;
    ephemeralDir?: string | null;
    attachedNetwork?: string | null;
    attachedContainer?: string | null;
    stageKey?: AttemptStageKey;
    timeoutMs?: number;
  }) => Promise<void>;
  readonly uploadArtifact: (
    relativePath: string,
    content: Buffer | string,
    contentType?: string,
    producer?: "worker" | "observer",
  ) => Promise<AttemptArtifactRecord>;
  readonly uploadFile: (
    relativePath: string,
    sourcePath: string,
    contentType?: string,
    producer?: "worker" | "observer",
  ) => Promise<AttemptArtifactRecord>;
}

export interface AttemptExecutionResult {
  readonly status: "completed" | "failed" | "cancelled";
  readonly verdict?: Verdict;
  readonly verifyArtifacts?: boolean;
  readonly solverCompleted?: boolean;
  readonly solverExitCode?: number | null;
  readonly targetConfirmedStopped?: boolean;
  readonly resolvedProfile?: string;
  readonly targetSoftwareVersion?: string;
  readonly executedCommitSha?: string | null;
  readonly executedCommitDate?: string | null;
  readonly buildIdentity?: BuildIdentitySnapshot | null;
  readonly resolvedLane?: ExecutionLane | null;
  readonly resolvedSolverSpec?: ResolvedSolverSpec | null;
  readonly fidelityStatus?: FidelityStatusKind | null;
  readonly fidelityChecks?: readonly FidelityCheckRecord[];
  readonly unsupportedReason?: string | null;
  readonly targetExecutionId?: string | null;
  readonly executionNodeId?: string | null;
  readonly confirmedGpuUuid?: string | null;
  readonly confirmedGpuModel?: string | null;
  readonly solverDurationMs?: number | null;
  readonly evidence?: readonly Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[];
  readonly cases?: readonly AttemptTestCaseInput[];
  readonly telemetry?: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null;
  readonly stagesProvenance?: readonly StageProvenanceRecord[] | null;
  readonly femGpuReceipt?: FemGpuExecutionReceiptV1 | null;
  readonly fdmGpuReceipt?: FdmGpuExecutionReceiptV2 | null;
  readonly stages_provenance?: readonly StageProvenanceRecord[] | null;
  readonly fem_gpu_receipt?: FemGpuExecutionReceiptV1 | null;
  readonly fdm_gpu_receipt?: FdmGpuExecutionReceiptV2 | null;
  readonly functionalVerdict?: FunctionalVerdict | null;
  readonly visualHygiene?: VisualHygieneVerdict | null;
  readonly guardianSummary?: GuardianReport | Record<string, unknown> | null;
  readonly functional_verdict?: FunctionalVerdict | null;
  readonly visual_hygiene?: VisualHygieneVerdict | null;
  readonly guardian_summary?: GuardianReport | Record<string, unknown> | null;
  readonly message?: string;
}

export type AttemptExecutor = (ctx: AttemptExecutionContext) => Promise<AttemptExecutionResult>;

export interface WorkerRunnerLoopOptions {
  readonly client: WorkerProtocolClient;
  readonly workerId: string;
  readonly workerType: WorkerType;
  readonly nodeId?: string | null;
  readonly supportedModes: readonly ScenarioMode[];
  readonly capabilities: readonly string[];
  readonly environmentIds?: readonly string[];
  readonly gpuDevices?: readonly GpuDeviceDescriptor[];
  readonly detectGpuDevices?: () => Promise<readonly GpuDeviceDescriptor[]>;
  readonly maxConcurrency?: number;
  readonly leaseTtlS?: number;
  readonly pollIntervalMs?: number;
  readonly heartbeatIntervalMs?: number;
  readonly canClaim?: () => boolean;
  readonly executor: AttemptExecutor;
  readonly logger?: (entry: Record<string, unknown>) => void;
}

function guessContentType(relativePath: string): string {
  const ext = path.extname(relativePath).toLowerCase();
  if (ext === ".json") return "application/json; charset=utf-8";
  if (ext === ".jsonl") return "application/x-ndjson; charset=utf-8";
  if (ext === ".yaml" || ext === ".yml") return "application/yaml; charset=utf-8";
  if (ext === ".log" || ext === ".txt") return "text/plain; charset=utf-8";
  if (ext === ".zip") return "application/zip";
  if (ext === ".png") return "image/png";
  if (ext === ".py") return "text/x-python; charset=utf-8";
  if (ext === ".ts") return "text/typescript; charset=utf-8";
  return "application/octet-stream";
}

function defaultLogger(entry: Record<string, unknown>): void {
  console.log(JSON.stringify(entry));
}

export function materializePackageFile(
  packageDir: string,
  relPath: string,
  content: string,
): string {
  const clean = path.posix.normalize(relPath.replace(/\\/g, "/"));
  if (!clean || clean === "." || clean.startsWith("..") || clean.startsWith("/")) {
    throw new Error(`Invalid package path '${relPath}'`);
  }
  const resolvedRoot = path.resolve(packageDir);
  const target = path.resolve(resolvedRoot, clean);
  if (!target.startsWith(`${resolvedRoot}${path.sep}`)) {
    throw new Error(`Package path escapes sandbox: '${relPath}'`);
  }
  mkdirSync(path.dirname(target), { recursive: true });
  if (clean.toLowerCase().endsWith(".fms") && content.startsWith("base64:")) {
    const rawBytes = Buffer.from(content.slice("base64:".length).trim(), "base64");
    writeFileSync(target, rawBytes);
  } else {
    writeFileSync(target, content, "utf8");
  }
  try {
    chmodSync(target, 0o444);
  } catch {
    // Best-effort read-only flag.
  }
  return target;
}

export class WorkerRunnerLoop {
  private readonly options: WorkerRunnerLoopOptions;
  private readonly log: (entry: Record<string, unknown>) => void;
  private readonly activeAssignments = new Map<string, Promise<void>>();
  private cachedGpuDevices: readonly GpuDeviceDescriptor[] | undefined;
  private wakeWaiter: (() => void) | null = null;
  private running = false;
  private stopRequested = false;

  constructor(options: WorkerRunnerLoopOptions) {
    this.options = options;
    this.log = options.logger ?? defaultLogger;
    if (options.gpuDevices !== undefined) {
      this.cachedGpuDevices = options.gpuDevices;
    }
  }

  private get leaseTtlS(): number {
    // Cold native builds (solver and UI alike) can stall the Windows Hub under memory pressure.
    // Keep renewals frequent (15s) and leave explicit operator leases alone.
    return (
      this.options.leaseTtlS ??
      (this.options.workerType === "runner-solver" || this.options.workerType === "runner-ui"
        ? 30 * 60
        : 120)
    );
  }

  private get effectiveNodeId(): string {
    return (
      this.options.nodeId?.trim() ||
      process.env.FULLMAGVALID_NODE_ID?.trim() ||
      os.hostname()
    );
  }

  private async resolveVisibleGpuDevices(): Promise<readonly GpuDeviceDescriptor[] | undefined> {
    if (this.options.gpuDevices !== undefined) {
      this.cachedGpuDevices = this.options.gpuDevices;
      return this.cachedGpuDevices;
    }
    if (this.options.detectGpuDevices) {
      try {
        this.cachedGpuDevices = await this.options.detectGpuDevices();
      } catch {
        // Keep last known GPU inventory on transient probe failure.
      }
      return this.cachedGpuDevices;
    }
    return undefined;
  }

  private getEffectiveMaxConcurrency(
    gpuDevices: readonly GpuDeviceDescriptor[] | undefined,
  ): number {
    if (
      typeof this.options.maxConcurrency === "number" &&
      Number.isFinite(this.options.maxConcurrency)
    ) {
      return Math.max(1, Math.floor(this.options.maxConcurrency));
    }
    return Math.max(1, gpuDevices ? gpuDevices.length : 1);
  }

  getActiveAttemptIds(): string[] {
    return Array.from(this.activeAssignments.keys());
  }

  async register(): Promise<void> {
    const gpuDevices = await this.resolveVisibleGpuDevices();
    await this.options.client.register({
      worker_id: this.options.workerId,
      worker_type: this.options.workerType,
      node_id: this.effectiveNodeId,
      supported_modes: this.options.supportedModes,
      capabilities: this.options.capabilities,
      environment_ids: this.options.environmentIds,
      ...(gpuDevices !== undefined ? { gpu_devices: gpuDevices } : {}),
    });
  }

  /**
   * Claims and executes at most one queued attempt synchronously.
   * Returns `true` if an attempt was claimed and processed, `false` if queue had no matching work.
   */
  async runOnce(): Promise<boolean> {
    if (this.options.canClaim && !this.options.canClaim()) {
      return false;
    }
    const gpuDevices = await this.resolveVisibleGpuDevices();
    const assignment = await this.options.client.claimNext({
      worker_id: this.options.workerId,
      worker_type: this.options.workerType,
      node_id: this.effectiveNodeId,
      supported_modes: this.options.supportedModes,
      capabilities: this.options.capabilities,
      environment_ids: this.options.environmentIds,
      ...(gpuDevices !== undefined ? { gpu_devices: gpuDevices } : {}),
      lease_ttl_s: this.leaseTtlS,
    });

    if (!assignment) {
      return false;
    }

    const task = this.executeAssignment(assignment).finally(() => {
      this.activeAssignments.delete(assignment.attempt_id);
    });
    this.activeAssignments.set(assignment.attempt_id, task);
    await task;
    return true;
  }

  private waitForNextEventOrPoll(pollMs: number): Promise<void> {
    return new Promise((resolve) => {
      let settled = false;
      const done = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        if (this.wakeWaiter === done) {
          this.wakeWaiter = null;
        }
        resolve();
      };
      // Keep the idle poll timer referenced so standalone worker processes (`await loop.start()`)
      // stay alive between polls under Node 24+ instead of exiting with code 13 (unsettled top-level await).
      // `stop()` invokes `done()` which calls `clearTimeout(timer)` immediately for clean shutdown.
      const timer = setTimeout(done, pollMs);
      this.wakeWaiter = done;
      if (this.activeAssignments.size > 0) {
        for (const task of this.activeAssignments.values()) {
          void task.finally(done);
        }
      }
    });
  }

  async start(): Promise<void> {
    this.running = true;
    this.stopRequested = false;
    const pollMs = Math.max(100, this.options.pollIntervalMs ?? 1500);

    const initialGpus = await this.resolveVisibleGpuDevices();
    this.log({
      event: "testlab.worker.started",
      workerId: this.options.workerId,
      workerType: this.options.workerType,
      nodeId: this.effectiveNodeId,
      supportedModes: this.options.supportedModes,
      capabilities: this.options.capabilities,
      visibleGpuCount: initialGpus?.length ?? null,
      maxConcurrency: this.getEffectiveMaxConcurrency(initialGpus),
    });

    let lastRegisterAt = 0;
    while (!this.stopRequested) {
      try {
        const now = Date.now();
        if (now - lastRegisterAt >= 15_000) {
          await this.register();
          lastRegisterAt = now;
        }

        const maxConcurrency = this.getEffectiveMaxConcurrency(this.cachedGpuDevices);
        let claimedAny = false;
        while (
          !this.stopRequested &&
          this.activeAssignments.size < maxConcurrency &&
          (!this.options.canClaim || this.options.canClaim())
        ) {
          const assignment = await this.options.client.claimNext({
            worker_id: this.options.workerId,
            worker_type: this.options.workerType,
            node_id: this.effectiveNodeId,
            supported_modes: this.options.supportedModes,
            capabilities: this.options.capabilities,
            environment_ids: this.options.environmentIds,
            ...(this.cachedGpuDevices !== undefined ? { gpu_devices: this.cachedGpuDevices } : {}),
            lease_ttl_s: this.leaseTtlS,
          });
          if (!assignment) {
            break;
          }
          claimedAny = true;
          const task = this.executeAssignment(assignment)
            .catch((err) => {
              this.log({
                event: "testlab.worker.unhandled_assignment_error",
                workerId: this.options.workerId,
                attemptId: assignment.attempt_id,
                error: err instanceof Error ? err.message : String(err),
              });
            })
            .finally(() => {
              this.activeAssignments.delete(assignment.attempt_id);
              this.wakeWaiter?.();
            });
          this.activeAssignments.set(assignment.attempt_id, task);
        }

        if (!this.stopRequested) {
          // If slots are full or queue returned empty, wait until either an active attempt
          // releases its GPU/slot or pollMs elapses.
          if (!claimedAny || this.activeAssignments.size >= maxConcurrency) {
            await this.waitForNextEventOrPoll(pollMs);
          }
        }
      } catch (error) {
        this.log({
          event: "testlab.worker.loop_error",
          workerId: this.options.workerId,
          workerType: this.options.workerType,
          error: error instanceof Error ? error.message : String(error),
        });
        if (!this.stopRequested) {
          await this.waitForNextEventOrPoll(pollMs);
        }
      }
    }

    if (this.activeAssignments.size > 0) {
      await Promise.allSettled(this.activeAssignments.values());
    }
    this.running = false;
  }

  stop(): void {
    this.stopRequested = true;
    this.wakeWaiter?.();
  }

  isRunning(): boolean {
    return this.running;
  }

  private async executeAssignment(assignment: WorkerClaimAssignment): Promise<void> {
    const workDir = mkdtempSync(path.join(os.tmpdir(), `testlab-${assignment.attempt_id}-`));
    const packageDir = path.join(workDir, "package");
    const outputDir = path.join(workDir, "output");
    mkdirSync(packageDir, { recursive: true });
    mkdirSync(outputDir, { recursive: true });

    const abortController = new AbortController();
    let cancelled = false;
    let timedOut = false;
    let currentTargetExecutionId: string | undefined;

    const leaseTtlS = this.leaseTtlS;
    const heartbeatIntervalMs = Math.max(
      1000,
      this.options.heartbeatIntervalMs ?? Math.min(15_000, Math.floor((leaseTtlS * 1000) / 3)),
    );

    const sendHeartbeat = async (): Promise<void> => {
      try {
        const updated = await this.options.client.heartbeat(assignment.attempt_id, {
          worker_id: this.options.workerId,
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          lease_ttl_s: leaseTtlS,
          status: "running",
          ...(currentTargetExecutionId ? { target_execution_id: currentTargetExecutionId } : {}),
        });
        if (updated.cancel_requested && !cancelled) {
          cancelled = true;
          abortController.abort(new Error("ATTEMPT_CANCELLED_BY_OPERATOR"));
        }
      } catch (error) {
        this.log({
          event: "testlab.worker.heartbeat_failed",
          workerId: this.options.workerId,
          attemptId: assignment.attempt_id,
          error: error instanceof Error ? error.message : String(error),
        });
      }
    };

    // The oracle inherits the campaign SHA but runs locally, without a Fullmag checkout.
    const directOracle = assignment.execution_adapter === "mumax3_oracle" ||
      assignment.requested_solver_spec?.engine === "mumax3";
    const needsProvisionBudget = !directOracle && (
      Boolean(assignment.target_checkout) ||
      assignment.environment.capabilities.includes("fullmag-checkout-provision")
    );
    const startTimeout = (ms: number, reason = "ATTEMPT_TIMED_OUT") => {
      const timer = setTimeout(() => {
        if (abortController.signal.aborted) return;
        timedOut = true;
        abortController.abort(new Error(reason));
      }, ms);
      timer.unref();
      return timer;
    };
    let timeoutTimer = startTimeout((assignment.timeout_s + (needsProvisionBudget ? 1200 : 0)) * 1000);
    let checkoutBudgetUsed = false;
    let warmupBudgetUsed = false;
    let claimTimer: ReturnType<typeof setTimeout> | undefined;

    const hbTimer = setInterval(() => {
      void sendHeartbeat();
    }, heartbeatIntervalMs);
    hbTimer.unref();

    try {
      await sendHeartbeat();

      // Stage pinned package read-only (including campaign overlay script for this attempt if any)
      const pkg = await this.options.client.fetchPackage(
        assignment.package_sha256,
        assignment.attempt_id,
      );
      for (const [relPath, content] of Object.entries(pkg.files)) {
        materializePackageFile(packageDir, relPath, content);
      }

      const emitEvent = async (event: WorkerEventInput): Promise<void> => {
        await retryTransientHubOp(
          () =>
            this.options.client.postEvents(assignment.attempt_id, {
              worker_id: this.options.workerId,
              lease_token: assignment.lease_token,
              lease_generation: assignment.lease_generation,
              events: [event],
            }),
          { attempts: TRANSIENT_HUB_RETRY_ATTEMPTS, signal: abortController.signal },
        );
      };

      const uploadArtifact = async (
        relativePath: string,
        content: Buffer | string,
        contentType?: string,
        producer: "worker" | "observer" = "worker",
      ): Promise<AttemptArtifactRecord> => {
        const buf = Buffer.isBuffer(content) ? content : Buffer.from(content, "utf8");
        return await retryTransientHubOp(
          () =>
            this.options.client.uploadArtifact(assignment.attempt_id, {
              worker_id: this.options.workerId,
              lease_token: assignment.lease_token,
              lease_generation: assignment.lease_generation,
              relative_path: relativePath,
              content_type: contentType ?? guessContentType(relativePath),
              content_base64: buf.toString("base64"),
              producer,
            }),
          { attempts: TRANSIENT_HUB_RETRY_ATTEMPTS },
        );
      };

      const LEGACY_BASE64_FALLBACK_MAX_BYTES = 4 * 1024 * 1024;

      const uploadFile = async (
        relativePath: string,
        sourcePath: string,
        contentType?: string,
        producer: "worker" | "observer" = "worker",
      ): Promise<AttemptArtifactRecord> => {
        try {
          return await retryTransientHubOp(
            () =>
              this.options.client.uploadArtifactStream({
                attemptId: assignment.attempt_id,
                workerId: this.options.workerId,
                leaseToken: assignment.lease_token,
                leaseGeneration: assignment.lease_generation,
                relativePath,
                filePath: sourcePath,
                contentType: contentType ?? guessContentType(relativePath),
                role: producer,
              }),
            { attempts: TRANSIENT_HUB_RETRY_ATTEMPTS },
          );
        } catch (err) {
          const status =
            err && typeof err === "object" && "status" in err
              ? (err as { status?: unknown }).status
              : undefined;
          const bodyObj =
            err && typeof err === "object" && "body" in err
              ? (err as { body?: unknown }).body
              : undefined;
          const errCode =
            bodyObj && typeof bodyObj === "object" && "code" in bodyObj
              ? (bodyObj as { code?: unknown }).code
              : undefined;
          if (
            status === 404 &&
            errCode === "ENDPOINT_NOT_FOUND" &&
            statSync(sourcePath).size <= LEGACY_BASE64_FALLBACK_MAX_BYTES
          ) {
            const buf = readFileSync(sourcePath);
            return await uploadArtifact(relativePath, buf, contentType, producer);
          }
          throw err;
        }
      };

      const setTargetExecutionId = async (targetExecutionId: string): Promise<void> => {
        currentTargetExecutionId = targetExecutionId;
        await sendHeartbeat();
      };

      const logBuffer: WorkerLogLineInput[] = [];
      let flushPromise: Promise<void> | null = null;
      const flushLogs = async (): Promise<void> => {
        if (flushPromise) {
          await flushPromise;
        }
        if (logBuffer.length === 0) return;
        const batch = logBuffer.splice(0, 200);
        flushPromise = this.options.client
          .appendLogs(assignment.attempt_id, {
            worker_id: this.options.workerId,
            lease_token: assignment.lease_token,
            lease_generation: assignment.lease_generation,
            lines: batch,
          })
          .then(() => undefined)
          .catch(() => {
            // Non-fatal: keep running even if a single live log flush races with completion.
          })
          .finally(() => {
            flushPromise = null;
          });
        await flushPromise;
        if (logBuffer.length > 0) {
          await flushLogs();
        }
      };

      const logFlushTimer = setInterval(() => {
        if (logBuffer.length > 0) {
          void flushLogs();
        }
      }, 200);
      logFlushTimer.unref();

      const appendLog = (
        stageKey: AttemptStageKey,
        line: string,
        stream: AttemptLogStream = "stdout",
      ): void => {
        const clean = line.replace(/\r$/, "");
        if (!clean && stream !== "stdout") return;
        logBuffer.push({
          stage_key: stageKey,
          stream,
          line: clean,
          created_at: new Date().toISOString(),
        });
        if (logBuffer.length >= 40) {
          void flushLogs();
        }
      };

      const appendLogs = async (lines: readonly WorkerLogLineInput[]): Promise<void> => {
        if (lines.length === 0) return;
        logBuffer.push(...lines);
        await flushLogs();
      };

      const updateStage: AttemptExecutionContext["updateStage"] = async (
        stageKey,
        status,
        options = {},
      ) => {
        await flushLogs();
        await retryTransientHubOp(
          () =>
            this.options.client.updateStage(assignment.attempt_id, {
              worker_id: this.options.workerId,
              lease_token: assignment.lease_token,
              lease_generation: assignment.lease_generation,
              stage_key: stageKey,
              status,
              title: options.title,
              position: options.position,
              summary: options.summary,
              target_commit: options.targetCommit,
              target_software_version: options.targetSoftwareVersion,
            }),
          { attempts: TRANSIENT_HUB_RETRY_ATTEMPTS },
        );
      };

      const pushLiveFrame: AttemptExecutionContext["pushLiveFrame"] = async (frame) => {
        try {
          await this.options.client.pushLiveFrame(assignment.attempt_id, {
            worker_id: this.options.workerId,
            lease_token: assignment.lease_token,
            lease_generation: assignment.lease_generation,
            content_base64: frame.contentBase64,
            mime_type: frame.mimeType ?? "image/jpeg",
            width: frame.width ?? null,
            height: frame.height ?? null,
            url: frame.url ?? null,
            active_step: frame.activeStep ?? null,
            active_action: frame.activeAction ?? null,
            captured_at: frame.capturedAt ?? new Date().toISOString(),
          });
        } catch {
          // Best-effort live preview; never abort a test run if one preview frame drops.
        }
      };

      // Only retry reads for an already submitted checkout or execution job. Replaying a POST
      // after a dropped response could launch a second checkout or computation.
      const readManagedJob = async (jobId: string) => {
        const { signal } = abortController;
        const windowMs = Math.min(15 * 60_000, (leaseTtlS * 1000) / 2);
        const deadline = performance.now() + windowMs;
        let delayMs = 1000;
        for (;;) {
          signal.throwIfAborted();
          const remaining = Math.ceil(deadline - performance.now());
          if (remaining <= 0) throw new Error("Przekroczono czas odczytu stanu zadania provisionera.");
          const readTimeout = AbortSignal.timeout(Math.min(60_000, remaining));
          let state;
          try {
            state = await this.options.client.getProvisionJob(
              assignment.attempt_id, jobId, AbortSignal.any([signal, readTimeout]),
            );
          } catch (error) {
            signal.throwIfAborted();
            const status = error instanceof Error && "status" in error ? error.status : null;
            const isTimeoutError = error instanceof Error && error.name === "TimeoutError";
            const transient = typeof status === "number"
              ? [408, 429, 502, 503, 504].includes(status)
              : readTimeout.aborted ||
                isTimeoutError ||
                (error instanceof TypeError && ["fetch failed", "terminated"].includes(error.message));
            if (!transient || performance.now() + delayMs >= deadline) throw error;
            await new Promise((resolve) => setTimeout(resolve, delayMs));
            delayMs = Math.min(5000, delayMs * 2);
            continue;
          }
          signal.throwIfAborted();
          if (state.job_id !== jobId) throw new Error("Odpowiedź provisionera dotyczy innego zadania.");
          return state;
        }
      };

      const provisionFullmagCheckout: AttemptExecutionContext["provisionFullmagCheckout"] = async (
        options,
      ) => {
        abortController.signal.throwIfAborted();
        const stageKey = options.stageKey ?? "checkout_build";
        appendLog(
          stageKey,
          `Zlecanie przygotowania checkoutu Fullmag '${options.checkoutId}' (tryb: ${options.mode ?? "reuse_or_build"}) do hostowego agenta provisionera...`,
          "system",
        );
        await flushLogs();

        abortController.signal.throwIfAborted();
        const targetCommit = options.targetCommit ?? assignment.requested_commit_sha ?? null;
        const modeMatchesFrontend =
          (assignment.mode === "solver_headless" && options.needsFrontend === false) ||
          (assignment.mode === "ui" && options.needsFrontend !== false);
        const managedBuild = !checkoutBudgetUsed && needsProvisionBudget &&
          modeMatchesFrontend &&
          targetCommit === assignment.requested_commit_sha && /^[a-f0-9]{40}$/.test(targetCommit ?? "");
        const input = {
          worker_id: this.options.workerId,
          node_id: options.nodeId ?? assignment.requested_node_id ?? this.effectiveNodeId,
          checkout_id: options.checkoutId,
          target_commit: targetCommit,
          needs_frontend: options.needsFrontend !== false,
          mode: options.mode ?? "reuse_or_build",
          gpu_access: options.gpuAccess ?? "auto",
        } as const;
        const { signal } = abortController;
        const deadline = performance.now() + Math.min(60_000, (leaseTtlS * 1000) / 2);
        let job;
        for (let retries = 0; ; retries++) {
          signal.throwIfAborted();
          try {
            job = await this.options.client.requestProvision(assignment.attempt_id, input, signal);
            break;
          } catch (error) {
            // Only this Hub rejection precedes job creation. A dropped response,
            // generic 503 or lease conflict may hide an accepted request.
            signal.throwIfAborted();
            const offline = error instanceof Error && "status" in error && error.status === 503 &&
              "body" in error && typeof error.body === "object" && error.body !== null &&
              "code" in error.body && error.body.code === "PROVISIONER_OFFLINE";
            if (!managedBuild || !offline || retries >= 12 || performance.now() + 5000 > deadline) throw error;
            if (retries === 0) {
              appendLog(stageKey, "Provisioner chwilowo niedostępny. Ponawianie zgłoszenia co 5 s.", "system");
            }
            await new Promise((resolve) => setTimeout(resolve, 5000));
          }
        }
        signal.throwIfAborted();
        if (managedBuild) {
          checkoutBudgetUsed = true;
          clearTimeout(timeoutTimer);
          // Both clocks start together. A claimed job can drop only the shorter
          // queue limit. Progress never moves the absolute checkout deadline.
          claimTimer = startTimeout(CHECKOUT_CLAIM_TIMEOUT_MS, "CHECKOUT_BUILD_TIMED_OUT");
          timeoutTimer = startTimeout(MANAGED_CHECKOUT_TIMEOUT_MS, "CHECKOUT_BUILD_TIMED_OUT");
        }
        let pollMs = 400;
        while (!abortController.signal.aborted) {
          const state = managedBuild
            ? await readManagedJob(job.job_id)
            : await this.options.client.getProvisionJob(assignment.attempt_id, job.job_id);
          abortController.signal.throwIfAborted();
          if (!managedBuild && state.job_id !== job.job_id) {
            throw new Error("Odpowiedź provisionera dotyczy innego zadania.");
          }
          if (managedBuild && claimTimer && (state.status === "running" || state.status === "ready")) {
            clearTimeout(claimTimer);
            claimTimer = undefined;
          }
          if (state.status === "failed") {
            throw new Error(state.error || "Provisioner Fullmaga zgłosił niepowodzenie.");
          }
          if (state.status === "ready" && state.result) {
            const evt = state.result;
            const ready: ProvisionedTargetResult = {
              targetUrl: String(evt.target_url ?? evt.backend_api_url ?? ""),
              backendApiUrl:
                typeof evt.backend_api_url === "string" ? evt.backend_api_url : null,
              hostUrl: typeof evt.host_url === "string" ? evt.host_url : null,
              checkoutId: String(evt.checkout_id ?? options.checkoutId),
              branch: String(evt.branch ?? options.checkoutId),
              commitSha: String(evt.commit_sha ?? ""),
              commitDate: typeof evt.commit_date === "string" ? evt.commit_date : null,
              dirty: Boolean(evt.dirty),
              sourceSnapshotSha256:
                typeof evt.source_snapshot_sha256 === "string"
                  ? evt.source_snapshot_sha256
                  : null,
              composeProject: String(evt.compose_project ?? ""),
              reusedRunningGroup: Boolean(evt.reused_running_group),
              backendContainer:
                typeof evt.backend_container === "string" ? evt.backend_container : null,
              ephemeralDir: typeof evt.ephemeral_dir === "string" ? evt.ephemeral_dir : null,
              resultsDir: typeof evt.results_dir === "string" ? evt.results_dir : null,
              tempDir: typeof evt.temp_dir === "string" ? evt.temp_dir : null,
              attachedNetwork:
                typeof evt.attached_network === "string" ? evt.attached_network : null,
              attachedContainer:
                typeof evt.attached_container === "string" ? evt.attached_container : null,
            };
            if (!ready.targetUrl && !ready.backendApiUrl) {
              throw new Error("Provisioner nie zwrócił docelowego adresu URL kontenera Fullmag.");
            }
            if (managedBuild) {
              clearTimeout(timeoutTimer);
              timeoutTimer = startTimeout(assignment.timeout_s * 1000);
            }
            return ready;
          }
          await new Promise((r) => setTimeout(r, pollMs));
          if (managedBuild) pollMs = Math.min(5_000, pollMs * 2);
        }
        throw new Error("Anulowano lub przekroczono czas oczekiwania na provisioner Fullmaga.");
      };

      const runRepoSuite: AttemptExecutionContext["runRepoSuite"] = async (options) => {
        const stageKey = options.stageKey ?? "execution";
        appendLog(
          stageKey,
          `Zlecanie izolowanego zestawu repo '${options.repoSuiteKey}' na checkout '${options.checkoutId}'...`,
          "system",
        );
        await flushLogs();

        const job = await this.options.client.requestProvision(assignment.attempt_id, {
          worker_id: this.options.workerId,
          node_id: options.nodeId ?? assignment.requested_node_id ?? this.effectiveNodeId,
          checkout_id: options.checkoutId,
          target_commit: options.targetCommit ?? assignment.requested_commit_sha ?? null,
          needs_frontend: false,
          mode: "repo_suite",
          repo_suite_key: options.repoSuiteKey,
          timeout_s: options.timeoutS ?? assignment.timeout_s,
        });

        let pollMs = 350;
        while (!abortController.signal.aborted) {
          const state = await readManagedJob(job.job_id);
          if (state.status === "failed") {
            throw new Error(state.error || `Izolowany zestaw '${options.repoSuiteKey}' zakończył się błędem.`);
          }
          if (state.status === "ready" && state.result) {
            const evt = state.result;
            return {
              checkoutId: String(evt.checkout_id ?? options.checkoutId),
              branch: String(evt.branch ?? options.checkoutId),
              commitSha: String(evt.commit_sha ?? ""),
              commitDate: typeof evt.commit_date === "string" ? evt.commit_date : null,
              dirty: Boolean(evt.dirty),
              sourceSnapshotSha256:
                typeof evt.source_snapshot_sha256 === "string" ? evt.source_snapshot_sha256 : null,
              exitCode: Number(evt.exit_code ?? 1),
              durationMs: Number(evt.duration_ms ?? 1),
              cases: Array.isArray(evt.cases) ? (evt.cases as AttemptTestCaseInput[]) : [],
            };
          }
          await new Promise((r) => setTimeout(r, pollMs));
          pollMs = Math.min(5_000, Math.round(pollMs * 1.5));
        }
        throw new Error("Anulowano lub przekroczono czas oczekiwania na wykonanie zestawu repo.");
      };

      const executeFullmagBackendPython: NonNullable<
        AttemptExecutionContext["executeFullmagBackendPython"]
      > = async (options) => {
        const job = await this.options.client.requestProvision(assignment.attempt_id, {
          worker_id: this.options.workerId,
          node_id: options.nodeId ?? assignment.requested_node_id ?? this.effectiveNodeId,
          checkout_id: options.checkoutId,
          needs_frontend: false,
          mode: "exec_solver",
          exec_payload: {
            script_rel_path: options.scriptRelPath,
            files: options.files.map((f) => ({ path: f.path, content_base64: f.contentBase64 })),
            env: options.env,
            timeout_s: options.timeoutS,
          },
        });

        while (!abortController.signal.aborted) {
          const state = await readManagedJob(job.job_id);
          if (state.status === "failed") {
            throw new Error(state.error || "Wykonanie skryptu Fullmag w kontenerze backendu nie powiodło się.");
          }
          if (state.status === "ready" && state.result) {
            const evt = state.result;
            const rawRusage = evt.rusage as { cpu_time_s?: unknown; ram_peak_bytes?: unknown } | null | undefined;
            const rusage =
              rawRusage &&
              typeof rawRusage.cpu_time_s === "number" &&
              Number.isFinite(rawRusage.cpu_time_s) &&
              typeof rawRusage.ram_peak_bytes === "number" &&
              Number.isFinite(rawRusage.ram_peak_bytes)
                ? { cpuTimeS: rawRusage.cpu_time_s, ramPeakBytes: rawRusage.ram_peak_bytes }
                : null;
            const rawFiles = Array.isArray(evt.output_files) ? evt.output_files : [];
            const outputFiles: Array<{ path: string; contentBase64: string }> = [];
            for (const entry of rawFiles) {
              if (
                entry &&
                typeof entry === "object" &&
                typeof (entry as { path?: unknown }).path === "string" &&
                typeof (entry as { content_base64?: unknown }).content_base64 === "string"
              ) {
                outputFiles.push({
                  path: (entry as { path: string }).path,
                  contentBase64: (entry as { content_base64: string }).content_base64,
                });
              }
            }
            return {
              exitCode: Number(evt.exit_code ?? 1),
              durationMs: typeof evt.duration_ms === "number" &&
                Number.isSafeInteger(evt.duration_ms) && evt.duration_ms > 0 ? evt.duration_ms : null,
              stdout: typeof evt.stdout === "string" ? evt.stdout : "",
              stderr: typeof evt.stderr === "string" ? evt.stderr : "",
              targetConfirmedStopped:
                typeof evt.target_confirmed_stopped === "boolean" ? evt.target_confirmed_stopped : undefined,
              rusage,
              outputFiles,
            };
          }
          await new Promise((r) => setTimeout(r, 350));
        }
        throw new Error("Anulowano lub przekroczono czas oczekiwania na wykonanie skryptu w kontenerze Fullmag.");
      };

      const fetchFullmagBuildIdentity: AttemptExecutionContext["fetchFullmagBuildIdentity"] = async (
        apiBaseUrl,
      ) => {
        const cleanBase = apiBaseUrl.replace(/\/+$/, "");
        try {
          const res = await fetch(`${cleanBase}/v2/platform/openapi.json`, {
            headers: { Accept: "application/json" },
            signal: AbortSignal.timeout(5000),
          });
          if (!res.ok) return null;
          const doc = (await res.json()) as {
            info?: { version?: string };
            "x-fullmag-build-identity"?: {
              built_at_utc?: string;
              git_commit?: string;
              worktree_state?: string;
              source_snapshot_sha256?: string;
            };
          };
          const ident = doc["x-fullmag-build-identity"];
          if (!ident) return null;
          const wtState =
            ident.worktree_state === "clean" ||
            ident.worktree_state === "dirty" ||
            ident.worktree_state === "unknown"
              ? ident.worktree_state
              : null;
          return {
            built_at_utc: typeof ident.built_at_utc === "string" ? ident.built_at_utc : null,
            git_commit: typeof ident.git_commit === "string" ? ident.git_commit : null,
            worktree_state: wtState,
            source_snapshot_sha256:
              typeof ident.source_snapshot_sha256 === "string" ? ident.source_snapshot_sha256 : null,
            product_version: typeof doc.info?.version === "string" ? doc.info.version : null,
          };
        } catch {
          return null;
        }
      };

      const runWithWarmupBudget: NonNullable<AttemptExecutionContext["runWithWarmupBudget"]> = async (
        fn,
        maxWarmupMs = MAX_FRONTEND_WARMUP_MS,
      ) => {
        abortController.signal.throwIfAborted();
        if (assignment.mode !== "ui" || warmupBudgetUsed) {
          return await fn(abortController.signal);
        }
        warmupBudgetUsed = true;
        const boundedMs = Math.max(
          5_000,
          Math.min(
            MAX_FRONTEND_WARMUP_MS,
            Number.isFinite(maxWarmupMs) ? Math.trunc(maxWarmupMs) : MAX_FRONTEND_WARMUP_MS,
          ),
        );
        clearTimeout(timeoutTimer);
        timeoutTimer = startTimeout(boundedMs, "FRONTEND_WARMUP_TIMED_OUT");
        try {
          return await fn(abortController.signal);
        } finally {
          if (!abortController.signal.aborted) {
            clearTimeout(timeoutTimer);
            timeoutTimer = startTimeout(assignment.timeout_s * 1000);
          }
        }
      };

      // Unconditional cleanup runs even when the attempt aborted/timed out/failed.
      const cleanupFullmagEphemeralDir: AttemptExecutionContext["cleanupFullmagEphemeralDir"] =
        async (options) => {
          // Cleanup is independent of cancellation. Bound the HTTP calls themselves,
          // including a status read interrupted by disconnection from the slot network.
          const effectiveTimeoutMs =
            typeof options.timeoutMs === "number" && Number.isFinite(options.timeoutMs)
              ? Math.max(1_000, Math.min(CLEANUP_MAX_TIMEOUT_MS, Math.trunc(options.timeoutMs)))
              : CLEANUP_TIMEOUT_MS;
          const deadline = Date.now() + effectiveTimeoutMs;
          const budget = AbortSignal.timeout(effectiveTimeoutMs);
          try {
            // A lost submission may already have taken effect. Never resubmit it.
            const job = await this.options.client.requestProvision(assignment.attempt_id, {
              worker_id: this.options.workerId,
              checkout_id: options.checkoutId,
              mode: "cleanup",
              backend_container: options.backendContainer ?? null,
              ephemeral_dir: options.ephemeralDir ?? null,
              attached_network: options.attachedNetwork ?? null,
              attached_container: options.attachedContainer ?? null,
            }, budget);
            while (!budget.aborted && Date.now() < deadline) {
              const signal = AbortSignal.any([budget, AbortSignal.timeout(CLEANUP_READ_TIMEOUT_MS)]);
              const state = await this.options.client.getProvisionJob(assignment.attempt_id, job.job_id, signal)
                .catch((error: unknown) => {
                  const disconnected = error instanceof TypeError &&
                    (error.message === "fetch failed" || error.message === "terminated");
                  const isTimeoutError = error instanceof Error && error.name === "TimeoutError";
                  if (signal.aborted || disconnected || isTimeoutError) return null;
                  throw error;
                });
              if (state && state.job_id !== job.job_id) {
                throw new Error("Nieprawidłowy identyfikator zadania czyszczenia.");
              }
              if (state?.status === "ready") return;
              if (state?.status === "failed") {
                throw new Error(state.error || "Czyszczenie katalogu izolowanego nie powiodło się.");
              }
              const remaining = deadline - Date.now();
              if (budget.aborted || remaining <= 0) break;
              await new Promise((r) => setTimeout(r, Math.min(250, remaining)));
            }
          } catch (error) {
            if (!budget.aborted) throw error;
          }
          throw new Error("Przekroczono czas oczekiwania na potwierdzenie zwolnienia zasobów.");
        };

      const ctx: AttemptExecutionContext = {
        assignment,
        workDir,
        packageDir,
        outputDir,
        signal: abortController.signal,
        isCancelled: () => cancelled,
        isTimedOut: () => timedOut,
        setTargetExecutionId,
        emitEvent,
        updateStage,
        appendLog,
        appendLogs,
        flushLogs,
        pushLiveFrame,
        provisionFullmagCheckout,
        runRepoSuite,
        executeFullmagBackendPython,
        fetchFullmagBuildIdentity,
        runWithWarmupBudget,
        cleanupFullmagEphemeralDir,
        uploadArtifact,
        uploadFile,
      };

      await emitEvent({
        event_type: "attempt.started",
        message: `Rozpoczęto wykonanie próby ${assignment.attempt_id} (${assignment.version_id}) przez ${this.options.workerId}${assignment.allocated_gpu?.uuid ? ` na GPU ${assignment.allocated_gpu.uuid}` : ""}.`,
        payload: {
          worker_id: this.options.workerId,
          worker_type: this.options.workerType,
          node_id: assignment.allocated_node_id ?? this.effectiveNodeId,
          allocated_gpu_uuid: assignment.allocated_gpu?.uuid ?? null,
          allocated_gpu_model: assignment.allocated_gpu?.model ?? null,
          package_sha256: assignment.package_sha256,
        },
      });

      let outcome: AttemptExecutionResult;
      try {
        outcome = await this.options.executor(ctx);
      } finally {
        clearTimeout(claimTimer);
        clearInterval(logFlushTimer);
        await flushLogs();
      }

      clearInterval(hbTimer);
      clearTimeout(timeoutTimer);

      try {
        await retryTransientHubOp(
          () =>
            this.options.client.completeAttempt(assignment.attempt_id, {
              worker_id: this.options.workerId,
              lease_token: assignment.lease_token,
              lease_generation: assignment.lease_generation,
              status: cancelled ? "cancelled" : outcome.status,
              verdict: cancelled ? "cancelled" : timedOut ? "timed_out" : outcome.verdict,
              verify_artifacts: outcome.verifyArtifacts ?? true,
              solver_completed: outcome.solverCompleted,
              solver_exit_code: outcome.solverExitCode,
              target_confirmed_stopped: outcome.targetConfirmedStopped,
              resolved_profile: outcome.resolvedProfile,
              target_software_version: outcome.targetSoftwareVersion,
              executed_commit_sha: outcome.executedCommitSha,
              executed_commit_date: outcome.executedCommitDate,
              build_identity: outcome.buildIdentity,
              resolved_lane: outcome.resolvedLane,
              resolved_solver_spec: outcome.resolvedSolverSpec,
              fidelity_status: outcome.fidelityStatus,
              fidelity_checks: outcome.fidelityChecks,
              unsupported_reason: outcome.unsupportedReason,
              target_execution_id:
                outcome.targetExecutionId !== undefined
                  ? outcome.targetExecutionId
                  : (currentTargetExecutionId ?? null),
              execution_node_id:
                outcome.executionNodeId ?? assignment.allocated_node_id ?? this.effectiveNodeId,
              confirmed_gpu_uuid: outcome.confirmedGpuUuid ?? null,
              confirmed_gpu_model: outcome.confirmedGpuModel ?? null,
              solver_duration_ms: outcome.solverDurationMs,
              evidence: outcome.evidence,
              cases: outcome.cases,
              telemetry: outcome.telemetry,
              ...(outcome.stagesProvenance !== undefined || outcome.stages_provenance !== undefined
                ? { stages_provenance: outcome.stagesProvenance ?? outcome.stages_provenance }
                : {}),
              ...(outcome.femGpuReceipt !== undefined || outcome.fem_gpu_receipt !== undefined
                ? { fem_gpu_receipt: outcome.femGpuReceipt ?? outcome.fem_gpu_receipt }
                : {}),
              ...(outcome.fdmGpuReceipt !== undefined || outcome.fdm_gpu_receipt !== undefined
                ? { fdm_gpu_receipt: outcome.fdmGpuReceipt ?? outcome.fdm_gpu_receipt }
                : {}),
              ...(outcome.functionalVerdict !== undefined || outcome.functional_verdict !== undefined
                ? { functional_verdict: outcome.functionalVerdict ?? outcome.functional_verdict }
                : {}),
              ...(outcome.visualHygiene !== undefined || outcome.visual_hygiene !== undefined
                ? { visual_hygiene: outcome.visualHygiene ?? outcome.visual_hygiene }
                : {}),
              ...(outcome.guardianSummary !== undefined || outcome.guardian_summary !== undefined
                ? { guardian_summary: outcome.guardianSummary ?? outcome.guardian_summary }
                : {}),
              message: outcome.message,
            }),
          { attempts: COMPLETE_ATTEMPT_RETRY_ATTEMPTS, baseDelayMs: 2_000 },
        );
      } catch (completeErr) {
        // Never fall through to the executor exception handler and overwrite a finished
        // outcome (e.g. verdict='passed') with a synthetic infra_error completion.
        this.log({
          event: "testlab.worker.complete_attempt_failed",
          workerId: this.options.workerId,
          attemptId: assignment.attempt_id,
          status: cancelled ? "cancelled" : outcome.status,
          verdict: cancelled ? "cancelled" : timedOut ? "timed_out" : (outcome.verdict ?? null),
          error: completeErr instanceof Error ? completeErr.message : String(completeErr),
        });
      }
    } catch (error) {
      clearInterval(hbTimer);
      clearTimeout(timeoutTimer);

      const errMsg = error instanceof Error ? error.message : String(error);
      this.log({
        event: "testlab.worker.attempt_exception",
        workerId: this.options.workerId,
        attemptId: assignment.attempt_id,
        error: errMsg,
      });

      try {
        await retryTransientHubOp(
          () =>
            this.options.client.completeAttempt(assignment.attempt_id, {
              worker_id: this.options.workerId,
              lease_token: assignment.lease_token,
              lease_generation: assignment.lease_generation,
              status: cancelled ? "cancelled" : "failed",
              verdict: cancelled ? "cancelled" : timedOut ? "timed_out" : "infra_error",
              verify_artifacts: true,
              target_confirmed_stopped: false,
              target_execution_id: currentTargetExecutionId ?? null,
              execution_node_id: assignment.allocated_node_id ?? this.effectiveNodeId,
              message: `Błąd wykonawcy ${this.options.workerId}: ${errMsg}`,
            }),
          { attempts: COMPLETE_ATTEMPT_RETRY_ATTEMPTS, baseDelayMs: 2_000 },
        );
      } catch {
        // Portal may already have reconciled the attempt.
      }
    } finally {
      clearInterval(hbTimer);
      clearTimeout(timeoutTimer);
      try {
        // Restore write permissions on read-only package files before cleanup
        if (existsSync(packageDir)) {
          chmodSync(packageDir, 0o700);
        }
        rmSync(workDir, { recursive: true, force: true });
      } catch {
        // Best-effort cleanup.
      }
    }
  }
}

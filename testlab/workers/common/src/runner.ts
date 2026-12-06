import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

import type {
  AttemptArtifactRecord,
  AttemptEvidenceRecord,
  AttemptLogStream,
  AttemptStageKey,
  AttemptStageStatus,
  AttemptTelemetrySummary,
  ScenarioMode,
  Verdict,
  WorkerClaimAssignment,
  WorkerEventInput,
  WorkerLogLineInput,
  WorkerType,
} from "@testlab/contracts";

import { WorkerProtocolClient } from "./index.js";

export interface ProvisionedTargetResult {
  readonly targetUrl: string;
  readonly backendApiUrl: string | null;
  readonly hostUrl: string | null;
  readonly checkoutId: string;
  readonly branch: string;
  readonly commitSha: string;
  readonly composeProject: string;
  readonly reusedRunningGroup: boolean;
  readonly backendContainer: string | null;
  readonly ephemeralDir: string | null;
  readonly resultsDir: string | null;
  readonly tempDir: string | null;
  readonly attachedNetwork: string | null;
  readonly attachedContainer: string | null;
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
    mode?: "reuse_or_build" | "rebuild";
    gpuAccess?: "auto" | "disabled" | "required";
    stageKey?: AttemptStageKey;
  }) => Promise<ProvisionedTargetResult>;
  readonly cleanupFullmagEphemeralDir: (options: {
    checkoutId: string;
    backendContainer?: string | null;
    ephemeralDir?: string | null;
    attachedNetwork?: string | null;
    attachedContainer?: string | null;
    stageKey?: AttemptStageKey;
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
  readonly targetExecutionId?: string | null;
  readonly solverDurationMs?: number | null;
  readonly evidence?: readonly Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[];
  readonly telemetry?: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null;
  readonly message?: string;
}

export type AttemptExecutor = (ctx: AttemptExecutionContext) => Promise<AttemptExecutionResult>;

export interface WorkerRunnerLoopOptions {
  readonly client: WorkerProtocolClient;
  readonly workerId: string;
  readonly workerType: WorkerType;
  readonly supportedModes: readonly ScenarioMode[];
  readonly capabilities: readonly string[];
  readonly environmentIds?: readonly string[];
  readonly leaseTtlS?: number;
  readonly pollIntervalMs?: number;
  readonly heartbeatIntervalMs?: number;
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

export class WorkerRunnerLoop {
  private readonly options: WorkerRunnerLoopOptions;
  private readonly log: (entry: Record<string, unknown>) => void;
  private running = false;
  private stopRequested = false;

  constructor(options: WorkerRunnerLoopOptions) {
    this.options = options;
    this.log = options.logger ?? defaultLogger;
  }

  async register(): Promise<void> {
    await this.options.client.register({
      worker_id: this.options.workerId,
      worker_type: this.options.workerType,
      supported_modes: this.options.supportedModes,
      capabilities: this.options.capabilities,
      environment_ids: this.options.environmentIds,
    });
  }

  /**
   * Claims and executes at most one queued attempt.
   * Returns `true` if an attempt was claimed and processed, `false` if queue had no matching work.
   */
  async runOnce(): Promise<boolean> {
    const assignment = await this.options.client.claimNext({
      worker_id: this.options.workerId,
      worker_type: this.options.workerType,
      supported_modes: this.options.supportedModes,
      capabilities: this.options.capabilities,
      environment_ids: this.options.environmentIds,
      lease_ttl_s: this.options.leaseTtlS ?? 120,
    });

    if (!assignment) {
      return false;
    }

    await this.executeAssignment(assignment);
    return true;
  }

  async start(): Promise<void> {
    this.running = true;
    this.stopRequested = false;
    const pollMs = Math.max(200, this.options.pollIntervalMs ?? 1500);

    this.log({
      event: "testlab.worker.started",
      workerId: this.options.workerId,
      workerType: this.options.workerType,
      supportedModes: this.options.supportedModes,
      capabilities: this.options.capabilities,
    });

    let lastRegisterAt = 0;
    while (!this.stopRequested) {
      try {
        const now = Date.now();
        if (now - lastRegisterAt >= 15_000) {
          await this.register();
          lastRegisterAt = now;
        }
        const didWork = await this.runOnce();
        if (!didWork && !this.stopRequested) {
          await new Promise((resolve) => setTimeout(resolve, pollMs));
        }
      } catch (error) {
        this.log({
          event: "testlab.worker.loop_error",
          workerId: this.options.workerId,
          workerType: this.options.workerType,
          error: error instanceof Error ? error.message : String(error),
        });
        if (!this.stopRequested) {
          await new Promise((resolve) => setTimeout(resolve, pollMs));
        }
      }
    }
    this.running = false;
  }

  stop(): void {
    this.stopRequested = true;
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

    const leaseTtlS = this.options.leaseTtlS ?? 120;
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

    // Allow up to 20 minutes extra when provisioning/building a Fullmag checkout container,
    // while keeping strict assignment.timeout_s for ordinary non-provisioning attempts.
    const needsProvisionBudget =
      Boolean(assignment.target_checkout) ||
      assignment.environment.capabilities.includes("fullmag-checkout-provision");
    const effectiveTimeoutMs =
      (assignment.timeout_s + (needsProvisionBudget ? 1200 : 0)) * 1000;
    const timeoutTimer = setTimeout(() => {
      timedOut = true;
      abortController.abort(new Error("ATTEMPT_TIMED_OUT"));
    }, effectiveTimeoutMs);
    timeoutTimer.unref();

    const hbTimer = setInterval(() => {
      void sendHeartbeat();
    }, heartbeatIntervalMs);
    hbTimer.unref();

    try {
      await sendHeartbeat();

      // Stage pinned package read-only
      const pkg = await this.options.client.fetchPackage(assignment.package_sha256);
      for (const [relPath, content] of Object.entries(pkg.files)) {
        const clean = path.posix.normalize(relPath.replace(/\\/g, "/"));
        if (!clean || clean.startsWith("..") || clean.startsWith("/")) {
          throw new Error(`Invalid package path '${relPath}'`);
        }
        const target = path.resolve(packageDir, clean);
        if (!target.startsWith(`${path.resolve(packageDir)}${path.sep}`)) {
          throw new Error(`Package path escapes sandbox: '${relPath}'`);
        }
        mkdirSync(path.dirname(target), { recursive: true });
        writeFileSync(target, content, "utf8");
        try {
          chmodSync(target, 0o444);
        } catch {
          // Best-effort read-only flag.
        }
      }

      const emitEvent = async (event: WorkerEventInput): Promise<void> => {
        await this.options.client.postEvents(assignment.attempt_id, {
          worker_id: this.options.workerId,
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          events: [event],
        });
      };

      const uploadArtifact = async (
        relativePath: string,
        content: Buffer | string,
        contentType?: string,
        producer: "worker" | "observer" = "worker",
      ): Promise<AttemptArtifactRecord> => {
        const buf = Buffer.isBuffer(content) ? content : Buffer.from(content, "utf8");
        return await this.options.client.uploadArtifact(assignment.attempt_id, {
          worker_id: this.options.workerId,
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          relative_path: relativePath,
          content_type: contentType ?? guessContentType(relativePath),
          content_base64: buf.toString("base64"),
          producer,
        });
      };

      const uploadFile = async (
        relativePath: string,
        sourcePath: string,
        contentType?: string,
        producer: "worker" | "observer" = "worker",
      ): Promise<AttemptArtifactRecord> => {
        const buf = readFileSync(sourcePath);
        return await uploadArtifact(relativePath, buf, contentType, producer);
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
        await this.options.client.updateStage(assignment.attempt_id, {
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
        });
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

      const provisionFullmagCheckout: AttemptExecutionContext["provisionFullmagCheckout"] = async (
        options,
      ) => {
        const stageKey = options.stageKey ?? "checkout_build";
        appendLog(
          stageKey,
          `Zlecanie przygotowania checkoutu Fullmag '${options.checkoutId}' (tryb: ${options.mode ?? "reuse_or_build"}) do hostowego agenta provisionera...`,
          "system",
        );
        await flushLogs();

        const job = await this.options.client.requestProvision(assignment.attempt_id, {
          worker_id: this.options.workerId,
          checkout_id: options.checkoutId,
          mode: options.mode ?? "reuse_or_build",
          gpu_access: options.gpuAccess ?? "auto",
        });

        while (!abortController.signal.aborted) {
          const state = await this.options.client.getProvisionJob(
            assignment.attempt_id,
            job.job_id,
          );
          if (state.status === "failed") {
            throw new Error(state.error || "Provisioner Fullmaga zgłosił niepowodzenie.");
          }
          if (state.status === "ready" && state.result) {
            const evt = state.result;
            const ready: ProvisionedTargetResult = {
              targetUrl: String(evt.target_url ?? ""),
              backendApiUrl:
                typeof evt.backend_api_url === "string" ? evt.backend_api_url : null,
              hostUrl: typeof evt.host_url === "string" ? evt.host_url : null,
              checkoutId: String(evt.checkout_id ?? options.checkoutId),
              branch: String(evt.branch ?? options.checkoutId),
              commitSha: String(evt.commit_sha ?? ""),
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
            if (!ready.targetUrl) {
              throw new Error("Provisioner nie zwrócił docelowego adresu URL kontenera Fullmag.");
            }
            return ready;
          }
          await new Promise((r) => setTimeout(r, 400));
        }
        throw new Error("Anulowano lub przekroczono czas oczekiwania na provisioner Fullmaga.");
      };

      // Unconditional cleanup runs even when the attempt aborted/timed out/failed.
      const cleanupFullmagEphemeralDir: AttemptExecutionContext["cleanupFullmagEphemeralDir"] =
        async (options) => {
          const job = await this.options.client.requestProvision(assignment.attempt_id, {
            worker_id: this.options.workerId,
            checkout_id: options.checkoutId,
            mode: "cleanup",
            backend_container: options.backendContainer ?? null,
            ephemeral_dir: options.ephemeralDir ?? null,
            attached_network: options.attachedNetwork ?? null,
            attached_container: options.attachedContainer ?? null,
          });
          const deadline = Date.now() + 20_000;
          while (Date.now() < deadline) {
            const state = await this.options.client.getProvisionJob(
              assignment.attempt_id,
              job.job_id,
            );
            if (state.status === "ready") {
              return;
            }
            if (state.status === "failed") {
              throw new Error(state.error || "Czyszczenie katalogu izolowanego nie powiodło się.");
            }
            await new Promise((r) => setTimeout(r, 250));
          }
          throw new Error("Przekroczono czas oczekiwania na czyszczenie katalogu izolowanego.");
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
        cleanupFullmagEphemeralDir,
        uploadArtifact,
        uploadFile,
      };

      await emitEvent({
        event_type: "attempt.started",
        message: `Rozpoczęto wykonanie próby ${assignment.attempt_id} (${assignment.version_id}) przez ${this.options.workerId}.`,
        payload: {
          worker_id: this.options.workerId,
          worker_type: this.options.workerType,
          package_sha256: assignment.package_sha256,
        },
      });

      let outcome: AttemptExecutionResult;
      try {
        outcome = await this.options.executor(ctx);
      } finally {
        clearInterval(logFlushTimer);
        await flushLogs();
      }

      clearInterval(hbTimer);
      clearTimeout(timeoutTimer);

      await this.options.client.completeAttempt(assignment.attempt_id, {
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
        target_execution_id:
          outcome.targetExecutionId !== undefined
            ? outcome.targetExecutionId
            : (currentTargetExecutionId ?? null),
        solver_duration_ms: outcome.solverDurationMs,
        evidence: outcome.evidence,
        telemetry: outcome.telemetry,
        message: outcome.message,
      });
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
        await this.options.client.completeAttempt(assignment.attempt_id, {
          worker_id: this.options.workerId,
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          status: cancelled ? "cancelled" : "failed",
          verdict: cancelled ? "cancelled" : timedOut ? "timed_out" : "infra_error",
          verify_artifacts: true,
          target_confirmed_stopped: false,
          target_execution_id: currentTargetExecutionId ?? null,
          message: `Błąd wykonawcy ${this.options.workerId}: ${errMsg}`,
        });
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

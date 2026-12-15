import { randomUUID } from "node:crypto";

import type { GpuQuarantineRecord, TestLabStore } from "@testlab/orchestration";

export type WebhookAlertKind =
  | "gpu_quarantined"
  | "master_consecutive_infra_failures"
  | "all_workers_offline";

export interface WebhookAlertPayload {
  readonly alert_id: string;
  readonly dedup_key: string;
  readonly kind: WebhookAlertKind;
  readonly severity: "critical" | "warning";
  readonly title: string;
  readonly message: string;
  readonly text: string;
  readonly created_at: string;
  readonly details: Record<string, unknown>;
}

export interface WebhookAlertDispatcherOptions {
  readonly webhookUrl?: string | null;
  readonly dispatchImpl?: ((payload: WebhookAlertPayload) => Promise<void> | void) | null;
  readonly fetchImpl?: typeof fetch;
  readonly timeoutMs?: number;
}

export function buildGpuQuarantinedAlert(record: GpuQuarantineRecord): WebhookAlertPayload {
  const createdAt = new Date().toISOString();
  const title = `GPU Quarantined (${record.gpu_uuid})`;
  const message = `Karta GPU ${record.gpu_uuid} na węźle ${record.node_id ?? "unknown"} została objęta kwarantanną po ${record.consecutive_failures} kolejnych błędach sprzętowych (${record.last_error}).`;
  return {
    alert_id: `alrt_${randomUUID().replace(/-/g, "").slice(0, 16)}`,
    dedup_key: `gpu_quarantined:${record.gpu_uuid.toLowerCase()}:${record.quarantined_at}`,
    kind: "gpu_quarantined",
    severity: "critical",
    title,
    message,
    text: `[FullMagValid CRITICAL] ${title}: ${message}`,
    created_at: createdAt,
    details: {
      gpu_uuid: record.gpu_uuid,
      node_id: record.node_id,
      consecutive_failures: record.consecutive_failures,
      last_error: record.last_error,
      quarantined_at: record.quarantined_at,
      last_attempt_id: record.last_attempt_id,
    },
  };
}

export class WebhookAlertDispatcher {
  private readonly webhookUrl: string | null;
  private readonly dispatchImpl: ((payload: WebhookAlertPayload) => Promise<void> | void) | null;
  private readonly fetchImpl: typeof fetch;
  private readonly timeoutMs: number;
  private readonly deliveredDedupKeys = new Set<string>();

  constructor(options: WebhookAlertDispatcherOptions = {}) {
    const trimmedUrl =
      typeof options.webhookUrl === "string" && options.webhookUrl.trim().length > 0
        ? options.webhookUrl.trim()
        : null;
    this.webhookUrl = trimmedUrl;
    this.dispatchImpl = options.dispatchImpl ?? null;
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch;
    this.timeoutMs =
      typeof options.timeoutMs === "number" && Number.isFinite(options.timeoutMs) && options.timeoutMs > 0
        ? Math.trunc(options.timeoutMs)
        : 8_000;
  }

  get configured(): boolean {
    return this.webhookUrl !== null || this.dispatchImpl !== null;
  }

  hasDelivered(dedupKey: string): boolean {
    return this.deliveredDedupKeys.has(dedupKey);
  }

  async dispatch(payload: WebhookAlertPayload): Promise<boolean> {
    if (payload.dedup_key && this.deliveredDedupKeys.has(payload.dedup_key)) {
      return false;
    }

    let delivered = false;

    if (this.dispatchImpl) {
      await this.dispatchImpl(payload);
      delivered = true;
    }

    if (this.webhookUrl) {
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), this.timeoutMs);
      timer.unref?.();
      try {
        const res = await this.fetchImpl(this.webhookUrl, {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Accept: "application/json",
            "User-Agent": "FullMagValid-AlertDispatcher/4.0",
          },
          body: JSON.stringify(payload),
          signal: controller.signal,
        });
        if (!res.ok) {
          throw new Error(`Alert webhook HTTP ${res.status}`);
        }
        delivered = true;
      } finally {
        clearTimeout(timer);
      }
    }

    if (delivered && payload.dedup_key) {
      this.deliveredDedupKeys.add(payload.dedup_key);
    }
    return delivered;
  }
}

export interface ReconcileSupervisorLoopOptions {
  readonly store: TestLabStore;
  readonly alertDispatcher?: WebhookAlertDispatcher | null;
  readonly webhookUrl?: string | null;
  readonly onAlert?: ((payload: WebhookAlertPayload) => Promise<void> | void) | null;
  readonly alertDispatchImpl?: ((payload: unknown) => Promise<void>) | null;
  readonly intervalMs?: number;
  readonly masterFailureStreakThreshold?: number;
  readonly gpuHardwareFailureThreshold?: number;
  readonly suppressPreexistingQuarantineAlerts?: boolean;
}

export interface ReconcileSupervisorTickResult {
  readonly dispatched_reconcile_jobs: number;
  readonly quarantined_gpus: string[];
  readonly alerts_sent: number;
}

export class ReconcileSupervisorLoop {
  private readonly store: TestLabStore;
  private readonly alertDispatcher: WebhookAlertDispatcher;
  private readonly onAlert: ((payload: WebhookAlertPayload) => Promise<void> | void) | null;
  private readonly intervalMs: number;
  private readonly masterFailureStreakThreshold: number;
  private readonly gpuHardwareFailureThreshold: number;

  private timer: ReturnType<typeof setInterval> | null = null;
  private activeTick: Promise<ReconcileSupervisorTickResult> | null = null;
  private readonly alertedQuarantinedGpuKeys = new Set<string>();
  private lastAlertedMasterStreakHeadRunId: string | null = null;
  private allWorkersOfflineEpisodeActive = false;

  constructor(options: ReconcileSupervisorLoopOptions) {
    this.store = options.store;
    this.onAlert = options.onAlert ?? null;
    this.alertDispatcher =
      options.alertDispatcher ??
      new WebhookAlertDispatcher({
        webhookUrl: options.webhookUrl ?? null,
        dispatchImpl: options.alertDispatchImpl
          ? async (payload) => {
              await options.alertDispatchImpl!(payload);
            }
          : null,
      });
    this.intervalMs =
      typeof options.intervalMs === "number" && Number.isFinite(options.intervalMs) && options.intervalMs >= 50
        ? Math.trunc(options.intervalMs)
        : 30_000;
    this.masterFailureStreakThreshold =
      typeof options.masterFailureStreakThreshold === "number" &&
      Number.isFinite(options.masterFailureStreakThreshold) &&
      options.masterFailureStreakThreshold >= 1
        ? Math.trunc(options.masterFailureStreakThreshold)
        : 3;
    this.gpuHardwareFailureThreshold =
      typeof options.gpuHardwareFailureThreshold === "number" &&
      Number.isFinite(options.gpuHardwareFailureThreshold) &&
      options.gpuHardwareFailureThreshold >= 1
        ? Math.trunc(options.gpuHardwareFailureThreshold)
        : 3;
    if (options.suppressPreexistingQuarantineAlerts) {
      for (const existing of this.store.listQuarantinedGpus()) {
        this.alertedQuarantinedGpuKeys.add(
          `${existing.gpu_uuid.toLowerCase()}:${existing.quarantined_at}`,
        );
      }
    }
  }

  start(): void {
    if (this.timer !== null) return;
    this.timer = setInterval(() => {
      this.tickOnce().catch((err) => {
        console.error(
          JSON.stringify({
            event: "fullmagvalid.reconcile_supervisor.tick_error",
            message: err instanceof Error ? err.message : String(err),
          }),
        );
      });
    }, this.intervalMs);
    this.timer.unref?.();
  }

  stop(): void {
    if (this.timer !== null) {
      clearInterval(this.timer);
      this.timer = null;
    }
  }

  private async emitAlert(payload: WebhookAlertPayload): Promise<boolean> {
    let sent = false;
    if (this.onAlert && !this.alertDispatcher.hasDelivered(payload.dedup_key)) {
      await this.onAlert(payload);
      sent = true;
    }
    if (this.alertDispatcher.configured) {
      try {
        const dispatched = await this.alertDispatcher.dispatch(payload);
        sent = sent || dispatched;
      } catch (err) {
        console.error(
          JSON.stringify({
            event: "fullmagvalid.reconcile_supervisor.webhook_error",
            kind: payload.kind,
            message: err instanceof Error ? err.message : String(err),
          }),
        );
      }
    }
    return sent;
  }

  async tickOnce(referenceNowIso?: string): Promise<ReconcileSupervisorTickResult> {
    if (this.activeTick) {
      return this.activeTick;
    }
    const run = this.runTickInternal(referenceNowIso);
    this.activeTick = run;
    try {
      return await run;
    } finally {
      if (this.activeTick === run) {
        this.activeTick = null;
      }
    }
  }

  private async runTickInternal(referenceNowIso?: string): Promise<ReconcileSupervisorTickResult> {
    this.store.transitionExpiredLeasesToReconciling(referenceNowIso);
    const expiredProvision = this.store.expireStaleProvisionLeases(referenceNowIso);
    this.store.enqueueLateSolverCheckoutCleanup();

    let dispatchedReconcileJobs = expiredProvision.spawned_reconcile_jobs.length;
    let alertsSent = 0;

    // 1. Dispatch high-priority reconcile jobs for open held_reconciling reservations without an active reconcile job
    const heldReservations = this.store.listHeldReconcilingReservations();
    const onlineNodes = this.store.listRunnerNodes().filter((n) => n.status === "online");
    const defaultOnlineNodeId = onlineNodes[0]?.node_id ?? "local-node";
    const seenAttemptGpuKeys = new Set<string>();

    for (const res of heldReservations) {
      const dedupTargetKey = `${res.attempt_id}::${(res.gpu_uuid ?? res.resource_kind).toLowerCase()}`;
      if (seenAttemptGpuKeys.has(dedupTargetKey)) continue;
      seenAttemptGpuKeys.add(dedupTargetKey);

      if (this.store.hasActiveReconcileProvisionJob(res.attempt_id, res.gpu_uuid)) {
        continue;
      }

      const activeTarget = this.store.getActiveAttemptProvisionTarget(res.attempt_id);
      const targetNodeId =
        res.node_id ?? activeTarget?.node_id ?? res.allocated_node_id ?? defaultOnlineNodeId;

      this.store.enqueueProvisionJob({
        attempt_id: res.attempt_id,
        node_id: targetNodeId,
        lane: "reconcile",
        priority: 100,
        slot_id: activeTarget?.slot_id ?? null,
        requested_commit_sha: res.requested_commit_sha,
        payload: {
          mode: "reconcile",
          reason: "HELD_RECONCILING_RESERVATION",
          attempt_id: res.attempt_id,
          lab_run_id: res.lab_run_id,
          reservation_id: res.reservation_id,
          resource_kind: res.resource_kind,
          node_id: targetNodeId,
          gpu_uuid: res.gpu_uuid,
          gpu_model: res.gpu_model,
          target_execution_id: res.target_execution_id,
          slot_id: activeTarget?.slot_id ?? null,
          backend_container: activeTarget?.backend_container ?? null,
          ephemeral_dir: activeTarget?.ephemeral_dir ?? null,
          attached_network: activeTarget?.attached_network ?? null,
          attached_container: activeTarget?.attached_container ?? null,
        },
      });
      dispatchedReconcileJobs += 1;
    }

    // 2. Inspect recent GPU hardware faults (Xid / CUDA_ERROR_ECC) and emit quarantine alerts
    const recentFaults = this.store.listRecentGpuHardwareFaultAttempts();
    for (const fault of recentFaults) {
      this.store.recordGpuHardwareOutcome({
        gpu_uuid: fault.gpu_uuid,
        node_id: fault.node_id,
        attempt_id: fault.attempt_id,
        hardware_error: fault.hardware_error,
        threshold: this.gpuHardwareFailureThreshold,
      });
    }

    const quarantinedRecords = this.store.listQuarantinedGpus();
    const quarantinedGpus = quarantinedRecords.map((q) => q.gpu_uuid);

    for (const q of quarantinedRecords) {
      const qKey = `${q.gpu_uuid.toLowerCase()}:${q.quarantined_at}`;
      if (this.alertedQuarantinedGpuKeys.has(qKey)) continue;
      this.alertedQuarantinedGpuKeys.add(qKey);
      const sent = await this.emitAlert(buildGpuQuarantinedAlert(q));
      if (sent) {
        alertsSent += 1;
      }
    }

    // 3. Detect consecutive infra_error / timed_out streak on master
    const recentMasterRuns = this.store.listRecentMasterRunOutcomes(this.masterFailureStreakThreshold);
    if (
      recentMasterRuns.length >= this.masterFailureStreakThreshold &&
      recentMasterRuns
        .slice(0, this.masterFailureStreakThreshold)
        .every((r) => r.verdict === "infra_error" || r.verdict === "timed_out")
    ) {
      const headRun = recentMasterRuns[0]!;
      if (this.lastAlertedMasterStreakHeadRunId !== headRun.lab_run_id) {
        this.lastAlertedMasterStreakHeadRunId = headRun.lab_run_id;
        const streakRuns = recentMasterRuns.slice(0, this.masterFailureStreakThreshold);
        const createdAt = new Date().toISOString();
        const title = `Master Consecutive Infra/Timeout Streak (${streakRuns.length} runs)`;
        const message = `Ostatnie ${streakRuns.length} przebiegi na gałęzi master zakończyły się werdyktem infra_error/timed_out (${streakRuns.map((r) => `${r.lab_run_id}:${r.verdict}`).join(", ")}).`;
        const sent = await this.emitAlert({
          alert_id: `alrt_${randomUUID().replace(/-/g, "").slice(0, 16)}`,
          dedup_key: `master_infra_streak:${headRun.lab_run_id}`,
          kind: "master_consecutive_infra_failures",
          severity: "critical",
          title,
          message,
          text: `[FullMagValid CRITICAL] ${title}: ${message}`,
          created_at: createdAt,
          details: {
            streak_count: streakRuns.length,
            latest_lab_run_id: headRun.lab_run_id,
            runs: streakRuns,
          },
        });
        if (sent) {
          alertsSent += 1;
        }
      }
    } else if (
      recentMasterRuns.length > 0 &&
      recentMasterRuns[0]!.verdict !== "infra_error" &&
      recentMasterRuns[0]!.verdict !== "timed_out"
    ) {
      this.lastAlertedMasterStreakHeadRunId = null;
    }

    // 4. Detect expiration of all registered workers (offline)
    const workers = this.store.listWorkers();
    if (workers.length > 0 && workers.every((w) => w.status === "offline")) {
      if (!this.allWorkersOfflineEpisodeActive) {
        this.allWorkersOfflineEpisodeActive = true;
        const createdAt = new Date().toISOString();
        const workerIds = workers.map((w) => w.worker_id);
        const title = `All Workers Offline (${workers.length})`;
        const message = `Wszyscy zarejestrowani wykonawcy FullMagValid utracili heartbeat i są w stanie offline (${workerIds.join(", ")}).`;
        const latestHb = workers
          .map((w) => w.last_heartbeat_at)
          .sort()
          .at(-1) ?? "none";
        const sent = await this.emitAlert({
          alert_id: `alrt_${randomUUID().replace(/-/g, "").slice(0, 16)}`,
          dedup_key: `all_workers_offline:${workerIds.sort().join(",")}:${latestHb}`,
          kind: "all_workers_offline",
          severity: "critical",
          title,
          message,
          text: `[FullMagValid CRITICAL] ${title}: ${message}`,
          created_at: createdAt,
          details: {
            offline_worker_count: workers.length,
            worker_ids: workerIds,
            last_heartbeat_at: latestHb,
          },
        });
        if (sent) {
          alertsSent += 1;
        }
      }
    } else if (workers.some((w) => w.status !== "offline")) {
      this.allWorkersOfflineEpisodeActive = false;
    }

    return {
      dispatched_reconcile_jobs: dispatchedReconcileJobs,
      quarantined_gpus: quarantinedGpus,
      alerts_sent: alertsSent,
    };
  }
}

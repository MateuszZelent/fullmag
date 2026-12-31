"use client";

import {
  AlertTriangle,
  Cpu,
  FlaskConical,
  GitFork,
  Gpu,
  Layers,
  Play,
  RotateCcw,
  Sparkles,
} from "lucide-react";
import { useEffect, useId, useState } from "react";

import type {
  MicroLabPoolPartition,
  MicroLabRequestedDevice,
  PcssEngineDefaults,
  StudySweepDagPlanPreview,
  StudySweepDagRunResponse,
} from "@/kernel/api/apiTypes";
import { MicroLabProjectPicker } from "@/kernel/remote/MicroLabProjectPicker";
import type { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import {
  formatInvalidationScopeLabel,
  MAX_SWEEP_WORKERS,
} from "@/shared/domain/study/sweepLoopModel";
import {
  PCSS_DEFAULT_MEMORY_GB,
  PCSS_DEFAULT_NUM_CPUS,
  PCSS_MINIMUM_MEMORY_GB,
  PCSS_MINIMUM_NUM_CPUS,
} from "@/shared/compute/pcssResourceLimits";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

import {
  buildSubmitStudySweepDagRequest,
  computeStudySweepPoolPreview,
  isValidSlurmTimeLimit,
  validateGpuPartitionChoice,
  type ActiveStudySweepSummary,
} from "./computeEngineModel";
import type { useEngineProjects } from "./useEngineProjects";

const PLAN_DEBOUNCE_MS = 150;

function parseNumericInput(raw: string): number {
  const trimmed = raw.trim();
  if (!trimmed) return 0;
  const parsed = Number(trimmed);
  return Number.isFinite(parsed) ? parsed : 0;
}

function formatWallDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "—";
  if (seconds < 60) return `${Math.round(seconds)}s`;
  const mins = Math.floor(seconds / 60);
  const remS = Math.round(seconds % 60);
  if (mins < 60) return remS > 0 ? `${mins}m ${remS}s` : `${mins}m`;
  const hours = Math.floor(mins / 60);
  const remM = mins % 60;
  return remM > 0 ? `${hours}h ${remM}m` : `${hours}h`;
}

function formatStatePolicyHeading(kind: ActiveStudySweepSummary["statePolicyKind"]): string {
  switch (kind) {
    case "independent":
      return "Independent";
    case "continuation":
      return "Continuation (serial)";
    case "pipelined_continuation":
      return "Pipelined Continuation";
  }
}

export interface StudySweepPoolSectionProps {
  readonly sweep: ActiveStudySweepSummary;
  readonly distributedStudy: boolean;
  readonly sessionId?: string;
  readonly signedIn: boolean;
  readonly defaults: PcssEngineDefaults;
  readonly catalog: ReturnType<typeof useEngineProjects>;
  readonly engine: ReturnType<typeof useRemoteEngine>;
  readonly onConnect: () => void;
  readonly onOpenMicroLab: () => void;
}

export function StudySweepPoolSection({
  sweep,
  distributedStudy,
  sessionId,
  signedIn,
  defaults,
  catalog,
  engine,
  onConnect,
  onOpenMicroLab,
}: StudySweepPoolSectionProps) {
  const projectPickerId = useId();
  const [projectId, setProjectId] = useState<number | null>(defaults.project_id ?? null);
  const [partition, setPartition] = useState<MicroLabPoolPartition>(defaults.partition);
  const [requestedDevice, setRequestedDevice] = useState<MicroLabRequestedDevice>(
    defaults.requested_device,
  );
  const [maxWorkers, setMaxWorkers] = useState<number>(
    sweep.defaultMaxWorkers || defaults.pool_max_workers || 4,
  );
  const [numCpus, setNumCpus] = useState<number>(Number.isInteger(defaults.num_cpus)
    ? Math.max(PCSS_MINIMUM_NUM_CPUS, defaults.num_cpus)
    : PCSS_DEFAULT_NUM_CPUS);
  const [memoryGb, setMemoryGb] = useState<number>(Number.isInteger(defaults.memory_gb)
    ? Math.max(PCSS_MINIMUM_MEMORY_GB, defaults.memory_gb)
    : PCSS_DEFAULT_MEMORY_GB);
  const [timeLimit, setTimeLimit] = useState<string>(defaults.per_compute_time_limit);

  const [serverPlanState, setServerPlanState] = useState<{
    readonly key: string;
    readonly plan: StudySweepDagPlanPreview;
  } | null>(null);
  const [planErrorState, setPlanErrorState] = useState<{
    readonly key: string;
    readonly message: string;
  } | null>(null);
  const [activeRun, setActiveRun] = useState<StudySweepDagRunResponse | null>(null);
  const [actionBusy, setActionBusy] = useState<"pilot" | "launch" | "retry" | null>(null);

  const availablePartitions: readonly MicroLabPoolPartition[] =
    catalog.partitions.length > 0
      ? (catalog.partitions as MicroLabPoolPartition[])
      : (["proxima", "proxima-cpu", "standard"] as const);

  const retryResourceProblem =
    !Number.isInteger(maxWorkers) || maxWorkers < 1 || maxWorkers > MAX_SWEEP_WORKERS
      ? `Parallel workers must be between 1 and ${MAX_SWEEP_WORKERS}.`
      : !Number.isInteger(memoryGb) || memoryGb < 1 || memoryGb > 2048
        ? "Choose 1 to 2048 GB of memory per worker."
        : !isValidSlurmTimeLimit(timeLimit)
          ? "Use HH:MM:SS or D-HH:MM:SS (up to 7-00:00:00)."
          : null;

  const gpuPartitionProblem = validateGpuPartitionChoice(requestedDevice, partition);
  const mpiProblem = distributedStudy || defaults.cpu_mpi
    ? "Sweep workers cannot run MPI studies. Select a single-host study and allocation to use this pool."
    : null;
  const validationProblem = mpiProblem ?? (!signedIn
    ? "Sign in to MicroLab to plan and launch PCSS study sweep pools."
    : catalog.loading
      ? "Loading your PCSS projects…"
      : catalog.error
        ? catalog.error
        : !sessionId
          ? "Open a committed Fullmag session before launching a study sweep pool."
          : sweep.sceneRevision === null
            ? "Commit or reload the scene so the sweep pool can pin a scene revision."
            : !projectId
              ? "Select a PCSS project to store sweep pool scratch and Zarr outputs."
              : catalog.projects.length > 0 && !catalog.projects.some((p) => p.id === projectId)
                ? "The selected project is unavailable. Choose an available PCSS project."
                : catalog.partitions.length > 0 && !catalog.partitions.includes(partition)
                  ? "Select an available PCSS partition."
                  : gpuPartitionProblem
                    ? gpuPartitionProblem
                    : !Number.isInteger(numCpus) || numCpus < PCSS_MINIMUM_NUM_CPUS || numCpus > 256
                      ? `Allocate ${PCSS_MINIMUM_NUM_CPUS} to 256 CPU cores per worker.`
                      : !Number.isInteger(memoryGb) || memoryGb < PCSS_MINIMUM_MEMORY_GB || memoryGb > 2048
                        ? `Choose ${PCSS_MINIMUM_MEMORY_GB} to 2048 GB RAM per worker.`
                      : retryResourceProblem);

  const planSweep = engine.planStudySweep;
  const launchSweep = engine.launchStudySweep;
  const getSweepRun = engine.getStudySweepRun;
  const retrySweepCases = engine.retryStudySweepCases;

  const planRequestKey = JSON.stringify([
    sessionId ?? null,
    sweep.sceneRevision,
    sweep.sweepNodeId,
    projectId,
    partition,
    requestedDevice,
    maxWorkers,
    numCpus,
    memoryGb,
    timeLimit.trim(),
    defaults.output_directory ?? null,
  ]);

  useEffect(() => {
    if (
      !signedIn ||
      !sessionId ||
      sweep.sceneRevision === null ||
      !projectId ||
      validationProblem ||
      typeof planSweep !== "function"
    ) {
      return;
    }
    const controller = new AbortController();
    const request = buildSubmitStudySweepDagRequest({
      sessionId,
      sceneRevision: sweep.sceneRevision,
      projectId,
      partition,
      requestedDevice,
      maxWorkers,
      numCpus,
      memoryGb,
      timeLimit,
      pilotOnly: false,
      sweepNodeId: sweep.sweepNodeId,
      outputDirectory: defaults.output_directory,
    });
    const timer = window.setTimeout(() => {
      void Promise.resolve(planSweep(request, controller.signal))
        .then((preview) => {
          if (controller.signal.aborted) return;
          setServerPlanState(preview ? { key: planRequestKey, plan: preview } : null);
          setPlanErrorState(null);
        })
        .catch((cause) => {
          if (controller.signal.aborted) return;
          setServerPlanState(null);
          setPlanErrorState({
            key: planRequestKey,
            message:
              cause instanceof Error ? cause.message : "Could not validate study sweep plan.",
          });
        });
    }, PLAN_DEBOUNCE_MS);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [
    signedIn,
    sessionId,
    sweep.sceneRevision,
    sweep.sweepNodeId,
    projectId,
    partition,
    requestedDevice,
    maxWorkers,
    numCpus,
    memoryGb,
    timeLimit,
    defaults.output_directory,
    validationProblem,
    planSweep,
    planRequestKey,
  ]);

  const activePoolId = activeRun?.pool_id ?? null;
  const activePoolStatus = activeRun?.pool.status ?? null;
  const activeRunNonTerminal =
    activePoolStatus === "provisioning" ||
    activePoolStatus === "running" ||
    activePoolStatus === "paused";

  useEffect(() => {
    if (!activePoolId || !activeRunNonTerminal || typeof getSweepRun !== "function") return;
    const controller = new AbortController();
    let inFlight = false;
    const timer = window.setInterval(() => {
      if (inFlight) return;
      inFlight = true;
      void Promise.resolve(getSweepRun(activePoolId, controller.signal))
        .then((next) => {
          if (!controller.signal.aborted && next) {
            setActiveRun(next);
          }
        })
        .catch(() => undefined)
        .finally(() => {
          inFlight = false;
        });
    }, 3_500);
    return () => {
      window.clearInterval(timer);
      controller.abort();
    };
  }, [activePoolId, activeRunNonTerminal, getSweepRun]);

  const serverPlan =
    !validationProblem && serverPlanState?.key === planRequestKey
      ? serverPlanState.plan
      : null;
  const planError =
    !validationProblem && planErrorState?.key === planRequestKey
      ? planErrorState.message
      : null;

  const preview = computeStudySweepPoolPreview({
    sweep,
    requestedMaxWorkers: maxWorkers,
    partition,
    requestedDevice,
    serverPlan,
  });

  function handleDeviceChange(next: MicroLabRequestedDevice) {
    setRequestedDevice(next);
    if (next === "gpu" && availablePartitions.includes("proxima")) {
      setPartition("proxima");
    } else if (next === "cpu" && partition === "proxima") {
      const cpuPart = availablePartitions.find((p) => p !== "proxima");
      if (cpuPart) setPartition(cpuPart);
    }
  }

  async function handleLaunch(pilotOnly: boolean) {
    if (
      validationProblem ||
      !sessionId ||
      sweep.sceneRevision === null ||
      !projectId ||
      typeof launchSweep !== "function"
    ) {
      return;
    }
    setActionBusy(pilotOnly ? "pilot" : "launch");
    try {
      const request = buildSubmitStudySweepDagRequest({
        sessionId,
        sceneRevision: sweep.sceneRevision,
        projectId,
        partition,
        requestedDevice,
        maxWorkers,
        numCpus,
        memoryGb,
        timeLimit,
        pilotOnly,
        sweepNodeId: sweep.sweepNodeId,
        outputDirectory: defaults.output_directory,
      });
      const response = await launchSweep(request);
      if (response) {
        setActiveRun(response);
      }
    } finally {
      setActionBusy(null);
    }
  }

  async function handleRetryFailed() {
    if (!activeRun || mpiProblem || retryResourceProblem || typeof retrySweepCases !== "function") return;
    setActionBusy("retry");
    try {
      const response = await retrySweepCases(activeRun.pool_id, {
        memory_gb: memoryGb,
        time_limit: timeLimit.trim(),
        max_workers: maxWorkers,
      });
      if (response) {
        setActiveRun(response);
      }
    } finally {
      setActionBusy(null);
    }
  }

  function applyPilotSizing() {
    const sizing = activeRun?.pilot_sizing;
    if (!sizing) return;
    setMemoryGb(Math.max(PCSS_MINIMUM_MEMORY_GB, sizing.recommended_memory_gb));
    setTimeLimit(sizing.recommended_time_limit);
    setMaxWorkers(Math.max(1, Math.min(MAX_SWEEP_WORKERS, sizing.recommended_workers)));
  }

  const busy = actionBusy !== null || Boolean(engine.busyAction);
  const canLaunch = !busy && !validationProblem && typeof launchSweep === "function";
  const activeRunFailedCount = activeRun?.pool.failed_tasks ?? 0;
  const activeRunTerminal =
    activeRun !== null &&
    (activeRun.pool.status === "completed" ||
      activeRun.pool.status === "failed" ||
      activeRun.pool.status === "cancelled");

  return (
    <section
      aria-label="Parametric Study Sweep — PCSS Parallel Pool"
      className="fm-ce__sweep"
    >
      <div className="fm-ce__sweep-head">
        <div className="fm-ce__sweep-title">
          <GitFork size={16} aria-hidden="true" />
          <div>
            <strong>Parametric Study Sweep — PCSS Parallel Pool</strong>
            <p>
              {sweep.label} · {sweep.axesSummary}
            </p>
          </div>
        </div>
        <Badge variant={preview.isSequentialContinuation ? "warning" : "accent"}>
          {formatStatePolicyHeading(preview.statePolicy)}
        </Badge>
      </div>

      {/* Live Execution Plan Preview */}
      <div
        className="fm-ce__sweep-preview"
        data-clamped={preview.isSequentialContinuation || undefined}
        role="status"
      >
        <div className="fm-ce__sweep-preview-row">
          <Layers size={14} aria-hidden="true" />
          <strong>{preview.headline}</strong>
        </div>
        <div className="fm-ce__sweep-badges">
          <Badge variant="secondary">
            {formatInvalidationScopeLabel(preview.invalidationScope)}
          </Badge>
          {preview.sharedMeshPinned && (
            <Badge variant="secondary">Shared mesh pinned once</Badge>
          )}
          <Badge variant="secondary">
            {preview.totalDagShards} DAG {preview.totalDagShards === 1 ? "shard" : "shards"}
          </Badge>
        </div>
        {preview.clampingExplanation && (
          <p className="fm-ce__sweep-clamp-note">
            <AlertTriangle size={13} aria-hidden="true" />
            <span>{preview.clampingExplanation}</span>
          </p>
        )}
      </div>

      {!signedIn ? (
        <div className="fm-ce__results">
          <div>
            <strong>Connect MicroLab for parallel sweep pools</strong>
            <p>Sign in to PCSS MicroLab to run Pilot (#0) sizing and parallel Slurm pools.</p>
          </div>
          <Button onClick={onConnect} type="button">
            Open settings
          </Button>
        </div>
      ) : (
        <>
          {catalog.projects.length > 0 && (
            <MicroLabProjectPicker
              id={projectPickerId}
              projects={catalog.projects}
              select={setProjectId}
              value={projectId}
            />
          )}

          {/* Device & Partition Selector */}
          <div className="fm-ce__grid">
            <fieldset className="fm-ce__field">
              <legend>Requested device</legend>
              <div className="fm-ce__toggle">
                {(
                  [
                    { id: "gpu", label: "GPU", icon: Gpu },
                    { id: "auto", label: "Auto", icon: Sparkles },
                    { id: "cpu", label: "CPU", icon: Cpu },
                  ] as const
                ).map(({ id, label, icon: Icon }) => (
                  <label key={id}>
                    <input
                      checked={requestedDevice === id}
                      disabled={busy}
                      name={`${projectPickerId}-device`}
                      onChange={() => handleDeviceChange(id)}
                      type="radio"
                      value={id}
                    />
                    <Icon size={13} aria-hidden="true" />
                    {label}
                  </label>
                ))}
              </div>
            </fieldset>

            <label className="fm-ce__field">
              PCSS partition
              <select
                aria-label="Sweep PCSS partition"
                disabled={busy}
                onChange={(e) => setPartition(e.currentTarget.value as MicroLabPoolPartition)}
                value={partition}
              >
                {availablePartitions.map((part) => (
                  <option key={part} value={part}>
                    {part === "proxima"
                      ? "proxima (H100 GPU)"
                      : part === "proxima-cpu"
                        ? "proxima-cpu (CPU)"
                        : "standard (CPU)"}
                  </option>
                ))}
              </select>
            </label>
          </div>

          {/* Pool Worker & Per-Worker Resource Topology */}
          <div className="fm-ce__sweep-resources">
            <label className="fm-ce__field">
              Max workers
              <input
                aria-label="Sweep max workers"
                disabled={busy || preview.isSequentialContinuation}
                max={MAX_SWEEP_WORKERS}
                min={1}
                onChange={(e) => setMaxWorkers(parseNumericInput(e.currentTarget.value))}
                type="number"
                value={preview.isSequentialContinuation ? 1 : maxWorkers || ""}
              />
            </label>
            <label className="fm-ce__field">
              CPUs / worker
              <input
                aria-label="Sweep CPUs per worker"
                disabled={busy}
                max={256}
                min={PCSS_MINIMUM_NUM_CPUS}
                onChange={(e) => setNumCpus(parseNumericInput(e.currentTarget.value))}
                type="number"
                value={numCpus || ""}
              />
            </label>
            <label className="fm-ce__field">
              RAM (GB)
              <input
                aria-label="Sweep RAM per worker"
                disabled={busy}
                max={2048}
                min={PCSS_MINIMUM_MEMORY_GB}
                onChange={(e) => setMemoryGb(parseNumericInput(e.currentTarget.value))}
                type="number"
                value={memoryGb || ""}
              />
            </label>
            <label className="fm-ce__field">
              Walltime
              <input
                aria-label="Sweep walltime"
                disabled={busy}
                onChange={(e) => setTimeLimit(e.currentTarget.value)}
                placeholder="HH:MM:SS"
                type="text"
                value={timeLimit}
              />
            </label>
          </div>

          {(validationProblem || planError) && (
            <p className="fm-ce__notice" role="alert">
              {validationProblem ?? planError}
            </p>
          )}

          {/* Pilot (#0) + Launch Sweep Pool Actions */}
          <div className="fm-ce__sweep-actions">
            <Button
              disabled={!canLaunch}
              onClick={() => void handleLaunch(true)}
              size="sm"
              type="button"
              variant="secondary"
            >
              <FlaskConical size={14} aria-hidden="true" data-icon="inline-start" />
              {actionBusy === "pilot" ? "Starting Pilot…" : "Run Pilot (#0)"}
            </Button>
            <Button
              disabled={!canLaunch}
              onClick={() => void handleLaunch(false)}
              size="sm"
              type="button"
              variant="primary"
            >
              <Play size={14} aria-hidden="true" data-icon="inline-start" />
              {actionBusy === "launch" ? "Launching Pool…" : "Launch Sweep Pool"}
            </Button>
          </div>

          {/* Active Sweep Run Telemetry, Pilot Sizing Recommendation & Selective Retry */}
          {activeRun && (
            <div className="fm-ce__activity fm-ce__sweep-run">
              <div className="fm-ce__line">
                <strong>
                  {activeRun.plan.pilot_only ? "Pilot (#0) Run" : "Active Sweep Pool"} ·{" "}
                  {activeRun.pool.completed_tasks}/{activeRun.pool.total_tasks} shards
                </strong>
                <span className="fm-ce__status" data-state={activeRun.pool.status}>
                  {activeRun.pool.status}
                </span>
              </div>
              <progress
                aria-label="Study sweep shard progress"
                max={Math.max(1, activeRun.pool.total_tasks)}
                value={activeRun.pool.completed_tasks}
              />
              {activeRun.pilot_sizing && (
                <div className="fm-ce__sweep-sizing">
                  <div>
                    <strong>Pilot (#0) sizing recommendation</strong>
                    <p>
                      Measured {formatWallDuration(activeRun.pilot_sizing.measured_wall_ms / 1000)}{" "}
                      → suggest {activeRun.pilot_sizing.recommended_memory_gb} GB RAM,{" "}
                      {activeRun.pilot_sizing.recommended_time_limit}, up to{" "}
                      {activeRun.pilot_sizing.recommended_workers} workers (est. full sweep{" "}
                      {formatWallDuration(activeRun.pilot_sizing.estimated_full_sweep_wall_s)}).
                    </p>
                  </div>
                  <Button
                    disabled={busy}
                    onClick={applyPilotSizing}
                    size="sm"
                    type="button"
                    variant="secondary"
                  >
                    Apply sizing
                  </Button>
                </div>
              )}
              <div className="fm-ce__line">
                {activeRunFailedCount > 0 && (
                  <Button
                    disabled={
                      busy ||
                      !activeRunTerminal ||
                      Boolean(mpiProblem || retryResourceProblem) ||
                      typeof retrySweepCases !== "function"
                    }
                    onClick={() => void handleRetryFailed()}
                    size="sm"
                    type="button"
                    variant="secondary"
                  >
                    <RotateCcw size={13} aria-hidden="true" data-icon="inline-start" />
                    {actionBusy === "retry"
                      ? "Retrying…"
                      : `Retry Failed Cases (${activeRunFailedCount})`}
                  </Button>
                )}
                <Button onClick={onOpenMicroLab} size="sm" type="button" variant="ghost">
                  Open MicroLab monitor
                </Button>
              </div>
            </div>
          )}
        </>
      )}
    </section>
  );
}

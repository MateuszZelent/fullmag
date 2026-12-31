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
import { useMeshSharedDomainManifestResource } from "@/kernel/resources/geometryLifecycleResources";
import type { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import { useStudySweepFmrMapResource } from "@/kernel/resources/useStudySweepFmrMapResource";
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
import { FmrMapView } from "./FmrMapView";

const PLAN_DEBOUNCE_MS = 150;

function getFmrBands(plan: StudySweepDagPlanPreview | null | undefined) {
  return plan?.fmr_frequency_bands ?? [];
}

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
  readonly sessionId?: string;
  readonly signedIn: boolean;
  readonly defaults: PcssEngineDefaults;
  readonly catalog: ReturnType<typeof useEngineProjects>;
  readonly engine: ReturnType<typeof useRemoteEngine>;
  readonly onConnect: () => void;
  readonly onOpenMicroLab: () => void;
  readonly initialLocal?: boolean;
}

export function StudySweepPoolSection({
  sweep,
  sessionId,
  signedIn,
  defaults,
  catalog,
  engine,
  onConnect,
  onOpenMicroLab,
  initialLocal = false,
}: StudySweepPoolSectionProps) {
  const projectPickerId = useId();
  const [local, setLocal] = useState(initialLocal);
  const [activeRunLocal, setActiveRunLocal] = useState(false);
  const [resumeId, setResumeId] = useState("");
  const [resumeError, setResumeError] = useState<string | null>(null);
  const [pollError, setPollError] = useState<string | null>(null);
  const [meshNodes, setMeshNodes] = useState("");
  const [maxBandSize, setMaxBandSize] = useState("");
  const [projectId, setProjectId] = useState<number | null>(defaults.project_id ?? null);
  const [partition, setPartition] = useState<MicroLabPoolPartition>(
    initialLocal ? (defaults.requested_device === "gpu" ? "proxima" : "proxima-cpu") : defaults.partition,
  );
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
  const meshManifest = useMeshSharedDomainManifestResource({ enabled: Boolean(sweep.isFmrFieldMap) });
  const manifestRevision = meshManifest.data?.validated_for_scene_revision ??
    meshManifest.data?.source_scene_revision;
  const publishedNodes = manifestRevision === sweep.sceneRevision
    ? meshManifest.data?.topology_counts?.node_count : undefined;
  const effectiveMeshNodes = meshNodes.trim() ? Number(meshNodes) : publishedNodes;

  const [serverPlanState, setServerPlanState] = useState<{
    readonly key: string;
    readonly plan: StudySweepDagPlanPreview;
  } | null>(null);
  const [planErrorState, setPlanErrorState] = useState<{
    readonly key: string;
    readonly message: string;
  } | null>(null);
  const [activeRun, setActiveRun] = useState<StudySweepDagRunResponse | null>(null);
  const [actionBusy, setActionBusy] = useState<"pilot" | "launch" | "retry" | "cancel" | "refresh" | null>(null);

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
  const fmrInputProblem = !sweep.isFmrFieldMap ? null
    : meshNodes.trim() && (!Number.isSafeInteger(Number(meshNodes)) || Number(meshNodes) < 1)
      ? "Mesh nodes must be a positive integer."
      : maxBandSize.trim() && (!Number.isInteger(Number(maxBandSize)) || Number(maxBandSize) < 1 || Number(maxBandSize) > 252)
        ? "Frequency band size must be an integer from 1 to 252." : null;
  const validationProblem = !local && !signedIn
    ? "Sign in to MicroLab to plan and launch PCSS study sweep pools."
    : !local && catalog.loading ? "Loading your PCSS projects…"
    : !local && catalog.error ? catalog.error
    : !sessionId ? "Open a committed Fullmag session before launching a study sweep pool."
    : sweep.sceneRevision === null ? "Commit or reload the scene so the sweep pool can pin a scene revision."
    : !local && !projectId ? "Select a PCSS project to store sweep pool scratch and Zarr outputs."
    : !local && catalog.projects.length > 0 && !catalog.projects.some(p => p.id === projectId)
      ? "The selected project is unavailable. Choose an available PCSS project."
    : !local && catalog.partitions.length > 0 && !catalog.partitions.includes(partition)
      ? "Select an available PCSS partition."
    : gpuPartitionProblem ?? fmrInputProblem ?? (
      sweep.isFmrFieldMap && (!Number.isInteger(memoryGb) || memoryGb < 1 || memoryGb > 2048)
        ? "Choose 1 to 2048 GiB for the FMR worker memory budget."
      :
      !local && (!Number.isInteger(numCpus) || numCpus < PCSS_MINIMUM_NUM_CPUS || numCpus > 256)
        ? `Allocate ${PCSS_MINIMUM_NUM_CPUS} to 256 CPU cores per worker.`
        : !local && (!Number.isInteger(memoryGb) || memoryGb < PCSS_MINIMUM_MEMORY_GB || memoryGb > 2048)
          ? `Choose ${PCSS_MINIMUM_MEMORY_GB} to 2048 GB RAM per worker.`
          : retryResourceProblem
    );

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
    local,
    meshNodes,
    maxBandSize,
    effectiveMeshNodes,
  ]);

  useEffect(() => {
    if (
      (!local && !signedIn) ||
      !sessionId ||
      sweep.sceneRevision === null ||
      (!local && !projectId) ||
      validationProblem ||
      typeof planSweep !== "function"
    ) {
      return;
    }
    const controller = new AbortController();
    const request = buildSubmitStudySweepDagRequest({
      sessionId,
      sceneRevision: sweep.sceneRevision,
      projectId: local ? 0 : projectId!,
      partition,
      requestedDevice,
      maxWorkers,
      numCpus,
      memoryGb,
      timeLimit,
      pilotOnly: false,
      sweepNodeId: sweep.sweepNodeId,
      outputDirectory: local ? undefined : defaults.output_directory,
      local,
      fmrMeshNodes: sweep.isFmrFieldMap ? effectiveMeshNodes : undefined,
      fmrMaxBandSize: sweep.isFmrFieldMap && maxBandSize.trim() ? Number(maxBandSize) : undefined,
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
    local,
    meshNodes,
    maxBandSize,
    effectiveMeshNodes,
    sweep.isFmrFieldMap,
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
  const fmrBands = getFmrBands(activeRun?.plan);
  const activeRunFmr = fmrBands.length > 0;
  const workers = activeRun?.pool.workers ?? [];
  const fmrReleaseUnconfirmed = activeRunFmr && workers.some(worker => worker.status === "release_unconfirmed");
  const fmrSubmissionUnconfirmed = activeRunFmr && workers.some(worker => worker.status === "submission_unconfirmed");
  const fmrIntervention = fmrReleaseUnconfirmed || fmrSubmissionUnconfirmed;
  const fmrCanRetryCancel = fmrReleaseUnconfirmed &&
    workers.some(worker => worker.status === "release_unconfirmed" && worker.task_id != null);
  const fmrWorkersClosed = workers.every(worker =>
    worker.status === "released" || worker.status === "cancelled" ||
    (worker.status === "failed" && worker.task_id == null));
  const shards = activeRun?.pool.shards ?? [];
  const fmrShardsClosed = Boolean(activeRun && shards.length === activeRun.pool.total_tasks) &&
    shards.every(shard => shard.status === "completed" || shard.status === "failed" || shard.status === "cancelled");
  const fmrMissingCount = activeRunFmr && activeRun
    ? Math.max(0, activeRun.pool.total_tasks - activeRun.pool.completed_tasks) : 0;
  const fmrDraining = activeRunFmr && (!fmrWorkersClosed || !fmrShardsClosed);
  const shouldPoll = !fmrIntervention && (activeRunNonTerminal || fmrDraining);
  const mapResource = useStudySweepFmrMapResource(
    fmrBands.length && !fmrSubmissionUnconfirmed ? activePoolId : null,
    activeRun?.pool.completed_tasks ?? 0,
    activeRunLocal,
    engine.getStudySweepFmrMap,
  );

  useEffect(() => {
    if (!sessionId || typeof getSweepRun !== "function") return;
    let saved: { id?: unknown; local?: unknown } | null = null;
    try {
      const value = sessionStorage.getItem(`fullmag:fmr-pool:${sessionId}:${sweep.sweepNodeId}`);
      saved = value ? JSON.parse(value) : null;
    } catch { return; }
    if (!saved || typeof saved.id !== "string" || (!saved.local && !signedIn)) return;
    const controller = new AbortController();
    const isLocal = saved.local === true;
    void Promise.resolve(isLocal
      ? getSweepRun(saved.id, controller.signal, true)
      : getSweepRun(saved.id, controller.signal)).then(run => {
      if (controller.signal.aborted || !run || run.plan.sweep_node_id !== sweep.sweepNodeId) return;
      setActiveRun(run);
      setActiveRunLocal(isLocal);
      setLocal(isLocal);
      setPartition(run.plan.partition);
      setRequestedDevice(run.plan.requested_device);
    }).catch(() => undefined);
    return () => controller.abort();
  }, [sessionId, sweep.sweepNodeId, signedIn, getSweepRun]);

  useEffect(() => {
    if (!activePoolId || !shouldPoll || typeof getSweepRun !== "function") return;
    const controller = new AbortController();
    let inFlight = false;
    const timer = window.setInterval(() => {
      if (inFlight) return;
      inFlight = true;
      void Promise.resolve(activeRunLocal
        ? getSweepRun(activePoolId, controller.signal, true)
        : getSweepRun(activePoolId, controller.signal))
        .then((next) => {
          if (!controller.signal.aborted && next) {
            setActiveRun(next);
            setPollError(null);
          }
        })
        .catch(cause => {
          if (!controller.signal.aborted) setPollError(cause instanceof Error ? cause.message : "Could not refresh the sweep.");
        })
        .finally(() => {
          inFlight = false;
        });
    }, 3_500);
    return () => {
      window.clearInterval(timer);
      controller.abort();
    };
  }, [activePoolId, shouldPoll, activeRunLocal, getSweepRun]);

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
    if (local) {
      setPartition(next === "gpu" ? "proxima" : "proxima-cpu");
      return;
    }
    if (next === "gpu" && availablePartitions.includes("proxima")) {
      setPartition("proxima");
    } else if (next === "cpu" && partition === "proxima") {
      const cpuPart = availablePartitions.find((p) => p !== "proxima");
      if (cpuPart) setPartition(cpuPart);
    }
  }

  async function handleResume() {
    if (!resumeId.trim() || typeof getSweepRun !== "function") return;
    setResumeError(null);
    try {
      const run = await getSweepRun(resumeId.trim(), undefined, local);
      if (!run || run.plan.sweep_node_id !== sweep.sweepNodeId) {
        setResumeError("The pool is unavailable or belongs to another sweep.");
        return;
      }
      setActiveRun(run);
      setActiveRunLocal(local);
      if (sessionId) {
        try {
          sessionStorage.setItem(`fullmag:fmr-pool:${sessionId}:${sweep.sweepNodeId}`, JSON.stringify({ id: run.pool_id, local }));
        } catch { /* Storage may be unavailable. */ }
      }
    } catch (cause) {
      setResumeError(cause instanceof Error ? cause.message : "Could not resume the sweep.");
    }
  }

  async function handleLaunch(pilotOnly: boolean) {
    if (
      fmrIntervention ||
      validationProblem ||
      !sessionId ||
      sweep.sceneRevision === null ||
      (!local && !projectId) ||
      typeof launchSweep !== "function"
    ) {
      return;
    }
    setActionBusy(pilotOnly ? "pilot" : "launch");
    try {
      const request = buildSubmitStudySweepDagRequest({
        sessionId,
        sceneRevision: sweep.sceneRevision,
        projectId: local ? 0 : projectId!,
        partition,
        requestedDevice,
        maxWorkers,
        numCpus,
        memoryGb,
        timeLimit,
        pilotOnly,
        sweepNodeId: sweep.sweepNodeId,
      outputDirectory: local ? undefined : defaults.output_directory,
        local,
        fmrMeshNodes: sweep.isFmrFieldMap ? effectiveMeshNodes : undefined,
        fmrMaxBandSize: sweep.isFmrFieldMap && maxBandSize.trim() ? Number(maxBandSize) : undefined,
      });
      const response = await launchSweep(request);
      if (response) {
        setActiveRun(response);
        setActiveRunLocal(local);
        setPollError(null);
        try {
          sessionStorage.setItem(`fullmag:fmr-pool:${sessionId}:${sweep.sweepNodeId}`, JSON.stringify({ id: response.pool_id, local }));
        } catch { /* Storage may be unavailable. */ }
      }
    } finally {
      setActionBusy(null);
    }
  }

  async function handleRefreshStatus() {
    if (!activePoolId || typeof getSweepRun !== "function") return;
    setActionBusy("refresh");
    try {
      const next = await (activeRunLocal ? getSweepRun(activePoolId, undefined, true) : getSweepRun(activePoolId));
      if (next) setActiveRun(next);
      setPollError(null);
    } catch (cause) {
      setPollError(cause instanceof Error ? cause.message : "Could not refresh the sweep.");
    } finally {
      setActionBusy(null);
    }
  }

  async function handleRetryFailed() {
    if (!activeRun || retryResourceProblem || typeof retrySweepCases !== "function" ||
        (activeRunFmr && (fmrIntervention || !fmrWorkersClosed || !fmrShardsClosed ||
          !activeRun.pool.status || !["completed", "failed", "cancelled"].includes(activeRun.pool.status) ||
          fmrMissingCount === 0))) return;
    setActionBusy("retry");
    try {
      const request = {
        memory_gb: memoryGb,
        time_limit: timeLimit.trim(),
        max_workers: maxWorkers,
      };
      const response = await (activeRunLocal
        ? retrySweepCases(activeRun.pool_id, request, true)
        : retrySweepCases(activeRun.pool_id, request));
      if (response) {
        setActiveRun(response);
        if (sessionId) {
          try {
            sessionStorage.setItem(`fullmag:fmr-pool:${sessionId}:${sweep.sweepNodeId}`, JSON.stringify({ id: response.pool_id, local: activeRunLocal }));
          } catch { /* Storage may be unavailable. */ }
        }
      }
    } finally {
      setActionBusy(null);
    }
  }

  async function handleCancel() {
    if (!activeRun || (!activeRunNonTerminal && !fmrCanRetryCancel) ||
        typeof engine.cancelStudySweepRun !== "function") return;
    setActionBusy("cancel");
    try {
      const response = await (activeRunLocal
        ? engine.cancelStudySweepRun(activeRun.pool_id, true)
        : engine.cancelStudySweepRun(activeRun.pool_id));
      if (response) setActiveRun(response);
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
  const fmrPlanMismatch = Boolean(sweep.isFmrFieldMap && serverPlan && !getFmrBands(serverPlan).length);
  const canLaunch = !busy && !fmrIntervention && !validationProblem && !planError && !fmrPlanMismatch &&
    (!sweep.isFmrFieldMap || Boolean(serverPlan)) && typeof launchSweep === "function";
  const activeRunFailedCount = activeRun?.pool.failed_tasks ?? 0;
  const activeRunTerminal =
    activeRun !== null &&
    (activeRun.pool.status === "completed" ||
      activeRun.pool.status === "failed" ||
      activeRun.pool.status === "cancelled");
  const retryCount = activeRunFmr ? fmrMissingCount : activeRunFailedCount;
  const retryReady = activeRunTerminal && (!activeRunFmr || (fmrWorkersClosed && fmrShardsClosed && !fmrIntervention));

  return (
    <section
      aria-label="Parametric Study Sweep"
      className="fm-ce__sweep"
    >
      <div className="fm-ce__sweep-head">
        <div className="fm-ce__sweep-title">
          <GitFork size={16} aria-hidden="true" />
          <div>
            <strong>{local ? "Parametric Study Sweep — Local" : "Parametric Study Sweep — PCSS Parallel Pool"}</strong>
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
        {getFmrBands(serverPlan).map(band => (
          <p key={band.start_index}>
            Band {band.start_index + 1}–{band.end_index_exclusive} of {band.total_count}
            {" · "}{band.first_hz / 1e9}–{band.last_hz / 1e9} GHz
          </p>
        ))}
      </div>

      <label className="fm-ce__field">
        Execution location
        <select aria-label="Sweep execution location" value={local ? "local" : "pcss"} disabled={actionBusy !== null}
          onChange={event => {
            const nextLocal = event.target.value === "local";
            setLocal(nextLocal);
            if (nextLocal) setPartition(requestedDevice === "gpu" ? "proxima" : "proxima-cpu");
          }}>
          <option value="local">Local</option>
          <option value="pcss" disabled={initialLocal}>PCSS parallel pool</option>
        </select>
      </label>

      {fmrPlanMismatch && (
        <p role="alert">The server did not produce FMR frequency bands. Check that the sweep contains Relax followed by a driven frequency response.</p>
      )}
      {sweep.isFmrFieldMap && (
        <fieldset className="fm-ce__sweep-resources">
          <legend>FMR frequency bands</legend>
          <label className="fm-ce__field">
            Mesh nodes for memory estimate
            <input type="number" min={1} step={1} value={meshNodes}
              placeholder={publishedNodes ? `Published mesh: ${publishedNodes}` : "Unknown"}
              onChange={event => setMeshNodes(event.target.value)} />
          </label>
          {local && <label className="fm-ce__field">
            Worker memory budget (GiB)
            <input type="number" min={1} max={2048} step={1} value={memoryGb || ""}
              onChange={event => setMemoryGb(parseNumericInput(event.target.value))} />
          </label>}
          {(typeof effectiveMeshNodes !== "number" || !Number.isSafeInteger(effectiveMeshNodes) || effectiveMeshNodes < 1) && (
            <p role="status">Mesh size is unknown. Automatic bands use the frequency limit only, without a memory estimate. Enter the node count or publish a current mesh to apply the memory budget.</p>
          )}
          {effectiveMeshNodes && Number.isSafeInteger(effectiveMeshNodes) && effectiveMeshNodes > 0 && (
            <p>Approximate uncompressed magnetization arrays for all visits, assuming three float64 values per node
              {" · "}{(24 * effectiveMeshNodes * sweep.totalCases / 1024 ** 3).toFixed(2)} GiB.</p>
          )}
          <label className="fm-ce__field">
            Maximum frequencies per band
            <input type="number" min={1} max={252} step={1} value={maxBandSize} placeholder="Automatic"
              onChange={event => setMaxBandSize(event.target.value)} />
          </label>
          <p>Each field visit relaxes once. Frequency bands reuse that equilibrium. Smaller bands reduce peak memory and increase shard count. Stored equilibrium fields grow with mesh size and field count.</p>
        </fieldset>
      )}

      <div className="fm-ce__field">
        <label>Resume an existing pool
          <input value={resumeId} onChange={event => setResumeId(event.target.value)} placeholder="Pool ID" />
        </label>
        <Button type="button" size="sm" variant="secondary" disabled={!resumeId.trim() || (!local && !signedIn)}
          onClick={() => void handleResume()}>Resume</Button>
        {resumeError && <p role="alert">{resumeError}</p>}
      </div>

      {!local && !signedIn ? (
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
          {!local && catalog.projects.length > 0 && (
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

            {!local && <label className="fm-ce__field">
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
            </label>}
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
            {!local && <label className="fm-ce__field">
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
            </label>}
            {!local && <label className="fm-ce__field">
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
            </label>}
            {!local && <label className="fm-ce__field">
              Walltime
              <input
                aria-label="Sweep walltime"
                disabled={busy}
                onChange={(e) => setTimeLimit(e.currentTarget.value)}
                placeholder="HH:MM:SS"
                type="text"
                value={timeLimit}
              />
            </label>}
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
              <p>Pool ID {activeRun.pool_id}</p>
              <p>Output directory · <code>{activeRun.pool.output_directory}</code></p>
              {activeRun.fmr_map_directory && (
                <p>FMR map directory (relative to output) · <code>{activeRun.fmr_map_directory}</code></p>
              )}
              {pollError && <p role="alert">{pollError}</p>}
              {fmrReleaseUnconfirmed && <p role="alert">Worker release is unconfirmed. Retry cancellation to confirm release before retrying shards.</p>}
              {fmrSubmissionUnconfirmed && <p role="alert">Worker submission is unconfirmed. Reconcile the task with the queue before retrying.</p>}
              {activeRunFmr && !fmrIntervention && activeRunTerminal && fmrDraining && (
                <p role="status">Waiting for shards and workers to finish stopping.</p>
              )}
              {mapResource.error && <p role="alert">FMR map unavailable · {mapResource.error.message}</p>}
              {mapResource.data && <FmrMapView map={mapResource.data} />}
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
                {((activeRunNonTerminal && !fmrSubmissionUnconfirmed) || fmrCanRetryCancel) && (
                  <Button disabled={busy} onClick={() => void handleCancel()} size="sm" type="button" variant="secondary">
                    {actionBusy === "cancel" ? "Cancelling…" : fmrCanRetryCancel ? "Retry cancellation" : "Cancel pool"}
                  </Button>
                )}
                {fmrIntervention && (
                  <Button disabled={busy || typeof getSweepRun !== "function"} onClick={() => void handleRefreshStatus()}
                    size="sm" type="button" variant="secondary">
                    Refresh status
                  </Button>
                )}
                {retryCount > 0 && !fmrSubmissionUnconfirmed && (
                  <Button
                    disabled={
                      busy ||
                      !retryReady ||
                      Boolean(retryResourceProblem) ||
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
                      : activeRunFmr ? `Retry missing shards (${retryCount})` : `Retry Failed Cases (${retryCount})`}
                  </Button>
                )}
                {!activeRunLocal && <Button onClick={onOpenMicroLab} size="sm" type="button" variant="ghost">
                  Open MicroLab monitor
                </Button>}
              </div>
            </div>
          )}
        </>
      )}
    </section>
  );
}

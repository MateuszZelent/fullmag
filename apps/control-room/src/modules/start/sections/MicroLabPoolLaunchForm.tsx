"use client";

import {
  ArrowRight,
  Cpu,
  FileUp,
  GitFork,
  Gpu,
  Layers,
  Sparkles,
  Trash2,
} from "lucide-react";
import { useEffect, useId, useState, type ChangeEvent, type FormEvent } from "react";

import type {
  MicroLabCreatePoolRequest,
  MicroLabPoolDetail,
  MicroLabPoolFailurePolicy,
  MicroLabPoolInputFile,
  MicroLabPoolPartition,
  MicroLabPoolTaskSpec,
  MicroLabRequestedDevice,
} from "@/kernel/api/apiTypes";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { DisabledReason } from "@/shared/ui/DisabledReason";
import { Input } from "@/shared/ui/Input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Textarea } from "@/shared/ui/Textarea";

import type { Catalog } from "./microLabActivity";
import { partitions as listCatalogPartitions, validTime } from "./microLabPreferences";
import { MicroLabProjectPicker } from "@/kernel/remote/MicroLabProjectPicker";
import {
  PCSS_DEFAULT_MEMORY_GB,
  PCSS_DEFAULT_NUM_CPUS,
  PCSS_MINIMUM_MEMORY_GB,
  PCSS_MINIMUM_NUM_CPUS,
} from "@/shared/compute/pcssResourceLimits";

const DEFAULT_POOL_SCRIPT_TEMPLATE = `import fullmag as fm

# Shard {{SHARD_ID}} · B_ext = {{B_EXT_T}} T
b_ext_t = {{B_EXT_T}}
# Stage your canonical ProblemIR / FemEigen calculation for this bias field point:
print(f"Solving shard {{SHARD_ID}} at B_ext={b_ext_t:.6f} T")
`;

function arrayBufferToBase64(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  let binary = "";
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

export function buildLinearSweepTasks(options: {
  readonly bStart: number;
  readonly bEnd: number;
  readonly points: number;
  readonly scriptTemplate: string;
}): MicroLabPoolTaskSpec[] {
  const count = Math.max(1, Math.min(1000, Math.floor(options.points)));
  const tasks: MicroLabPoolTaskSpec[] = [];
  for (let idx = 0; idx < count; idx++) {
    const ratio = count === 1 ? 0 : idx / (count - 1);
    const bVal = options.bStart + (options.bEnd - options.bStart) * ratio;
    const formattedB = Number(bVal.toFixed(6));
    const shardId = `shard_${String(idx).padStart(3, "0")}`;
    const scriptSource = options.scriptTemplate
      .replaceAll("{{B_EXT_T}}", String(formattedB))
      .replaceAll("{{SHARD_ID}}", shardId)
      .replaceAll("{{SHARD_INDEX}}", String(idx));
    tasks.push({
      shard_id: shardId,
      label: `B_ext = ${formattedB.toFixed(4)} T`,
      script_source: scriptSource,
      parameters: {
        b_ext_t: formattedB,
        shard_index: idx,
      },
    });
  }
  return tasks;
}

export interface MicroLabPoolLaunchFormProps {
  readonly catalog: Catalog;
  readonly pending: boolean;
  readonly poolError: string | null;
  readonly onCreatePool: (req: MicroLabCreatePoolRequest) => Promise<MicroLabPoolDetail | null>;
  readonly onCreated: (detail: MicroLabPoolDetail) => void;
  readonly onOpenComputeEngine?: () => void;
  readonly onDirtyChange?: (dirty: boolean) => void;
}

export function MicroLabPoolLaunchForm({
  catalog,
  pending,
  poolError,
  onCreatePool,
  onCreated,
  onOpenComputeEngine,
  onDirtyChange,
}: MicroLabPoolLaunchFormProps) {
  const projectPickerId = useId();
  const fileInputId = useId();
  const availablePartitions = listCatalogPartitions(catalog) as MicroLabPoolPartition[];
  const hasProximaGpu = availablePartitions.includes("proxima");

  const [name, setName] = useState("B_ext Eigenmode Pool");
  const [projectId, setProjectId] = useState<number | null>(
    catalog.projects.length === 1 ? catalog.projects[0]!.id : null,
  );
  const [requestedDevice, setRequestedDevice] = useState<MicroLabRequestedDevice>(
    hasProximaGpu ? "gpu" : "auto",
  );
  const [partition, setPartition] = useState<MicroLabPoolPartition | null>(
    hasProximaGpu ? "proxima" : (availablePartitions[0] ?? null),
  );
  const [maxWorkers, setMaxWorkers] = useState(4);
  const [numCpus, setNumCpus] = useState(PCSS_DEFAULT_NUM_CPUS);
  const [memoryGb, setMemoryGb] = useState(PCSS_DEFAULT_MEMORY_GB);
  const [timeLimit, setTimeLimit] = useState("02:00:00");
  const [failurePolicy, setFailurePolicy] =
    useState<MicroLabPoolFailurePolicy>("continue_independent");

  const [bStart, setBStart] = useState("0.05");
  const [bEnd, setBEnd] = useState("0.50");
  const [points, setPoints] = useState(10);
  const [scriptTemplate, setScriptTemplate] = useState(DEFAULT_POOL_SCRIPT_TEMPLATE);
  const [sharedFiles, setSharedFiles] = useState<MicroLabPoolInputFile[]>([]);
  const [attempted, setAttempted] = useState(false);

  const settings = { name, projectId, requestedDevice, partition, maxWorkers, numCpus, memoryGb, timeLimit, failurePolicy, bStart, bEnd, points };
  const [initialSettings] = useState(settings);
  const isDirty = sharedFiles.length > 0 || scriptTemplate !== DEFAULT_POOL_SCRIPT_TEMPLATE ||
    (Object.keys(settings) as (keyof typeof settings)[]).some((key) => settings[key] !== initialSettings[key]);

  useEffect(() => {
    onDirtyChange?.(isDirty);
  }, [isDirty, onDirtyChange]);

  function handleDeviceChange(next: MicroLabRequestedDevice) {
    setRequestedDevice(next);
    if (next === "gpu" && hasProximaGpu) {
      setPartition("proxima");
    }
  }

  async function handleAttachSharedFiles(event: ChangeEvent<HTMLInputElement>) {
    const files = Array.from(event.target.files ?? []);
    if (!files.length) return;
    const encoded: MicroLabPoolInputFile[] = [];
    for (const file of files) {
      const safeName = file.name.replace(/[^A-Za-z0-9_.-]/g, "_");
      const buffer = await file.arrayBuffer();
      encoded.push({
        remote_name: safeName,
        content_base64: arrayBufferToBase64(buffer),
      });
    }
    setSharedFiles((prev) => {
      const byName = new Map(prev.map((f) => [f.remote_name, f]));
      for (const f of encoded) byName.set(f.remote_name, f);
      return [...byName.values()];
    });
    event.target.value = "";
  }

  const parsedStart = Number(bStart);
  const parsedEnd = Number(bEnd);
  const selectedProject = catalog.projects.find((p) => p.id === projectId) ?? null;

  const validationError = !selectedProject
    ? "Choose a project with available scratch storage."
    : !name.trim()
      ? "Enter a sweep pool name."
      : requestedDevice === "gpu" && !hasProximaGpu
        ? "Proxima GPU partition is unavailable for this account. Switch requested device to Auto or CPU."
        : !partition
          ? "Choose a PCSS partition."
          : requestedDevice === "gpu" && partition !== "proxima"
            ? "Forced GPU execution requires the Proxima GPU partition."
            : !Number.isInteger(maxWorkers) || maxWorkers < 1 || maxWorkers > 32
              ? "Parallel workers (N) must be between 1 and 32."
              : !Number.isInteger(numCpus) || numCpus < PCSS_MINIMUM_NUM_CPUS || numCpus > 128
                ? `CPUs per worker must be between ${PCSS_MINIMUM_NUM_CPUS} and 128.`
                : !Number.isInteger(memoryGb) || memoryGb < PCSS_MINIMUM_MEMORY_GB || memoryGb > 1024
                  ? `RAM per worker must be between ${PCSS_MINIMUM_MEMORY_GB} and 1024 GB.`
                  : !validTime(timeLimit)
                    ? "Use HH:MM:SS between 00:00:01 and 168:00:00."
                    : !Number.isFinite(parsedStart) || !Number.isFinite(parsedEnd)
                      ? "Enter valid numeric B_start and B_end field values in Tesla."
                      : !Number.isInteger(points) || points < 1 || points > 1000
                        ? "Shard count (M) must be an integer between 1 and 1000."
                        : !scriptTemplate.trim()
                          ? "Enter a Python simulation script template."
                          : null;

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending) return;
    if (validationError || !selectedProject || !partition) {
      setAttempted(true);
      return;
    }
    setAttempted(false);
    const tasks = buildLinearSweepTasks({
      bStart: parsedStart,
      bEnd: parsedEnd,
      points,
      scriptTemplate,
    });
    const created = await onCreatePool({
      name: name.trim(),
      project_id: selectedProject.id,
      partition,
      max_workers: Math.min(maxWorkers, tasks.length),
      num_cpus: numCpus,
      memory_gb: memoryGb,
      time_limit: timeLimit,
      requested_device: requestedDevice,
      failure_policy: failurePolicy,
      shared_files: sharedFiles.length > 0 ? sharedFiles : undefined,
      tasks,
    });
    if (created) {
      onCreated(created);
    }
  }

  const effectiveWorkers = Math.max(1, Math.min(maxWorkers || 1, points || 1));

  return (
    <div className="fm-ml-pool-launch-stack">
      <section aria-label="Study Sweep DAG parallel pool" className="fm-ml-sweep-dag-callout">
        <div className="fm-ml-sweep-dag-callout__head">
          <div className="fm-ml-sweep-dag-callout__title">
            <GitFork aria-hidden="true" size={16} />
            <strong>Study Sweep DAG (recommended)</strong>
          </div>
          <Badge variant="accent">Simulation → Compute Engine</Badge>
        </div>
        <p className="fm-ml-hint">
          Author a Sweep Loop directly in your Study tree, then open{" "}
          <strong>Simulation → Compute Engine</strong> to preview worker parallelism, run Pilot (#0)
          sizing, pin a shared mesh once, preserve Pipelined Continuation causality, and stream
          results into a unified parametric Zarr cube.
        </p>
        {onOpenComputeEngine && (
          <div className="fm-ml-sweep-dag-callout__actions">
            <Button
              disabled={pending}
              onClick={onOpenComputeEngine}
              size="sm"
              type="button"
              variant="primary"
            >
              Open Compute Engine
              <ArrowRight aria-hidden="true" size={14} />
            </Button>
          </div>
        )}
      </section>

      <details className="fm-ml-legacy-pool-details">
        <summary>Advanced manual script template (legacy)</summary>
        <form aria-busy={pending} className="fm-queue-form fm-ml-pool-form" noValidate onSubmit={(e) => void handleSubmit(e)}>
      <fieldset disabled={pending}>
        <div className="fm-ml-line">
          <MicroLabProjectPicker
            id={projectPickerId}
            projects={catalog.projects}
            select={setProjectId}
            value={projectId}
          />
          <label className="fm-ml-field">
            Pool name
            <Input
              maxLength={100}
              name="pool_name"
              onChange={(event) => setName(event.target.value)}
              required
              value={name}
            />
          </label>
        </div>

        {/* Execution Device & Fail-Closed GPU Partition Lock */}
        <div className="fm-ml-field">
          <div className="fm-ml-label">
            <span>Execution lane &amp; PCSS partition</span>
            <Badge variant={requestedDevice === "gpu" ? "accent" : "secondary"}>
              {requestedDevice === "gpu"
                ? "Strict GPU lane (no CPU fallback)"
                : requestedDevice === "cpu"
                  ? "CPU lane"
                  : "Auto lane"}
            </Badge>
          </div>
          <div aria-label="Requested device" className="fm-ml-device-strip" role="group">
            {(
              [
                { id: "gpu", label: "GPU (forced)", icon: Gpu },
                { id: "auto", label: "Auto", icon: Sparkles },
                { id: "cpu", label: "CPU", icon: Cpu },
              ] as const
            ).map((item) => {
              const Icon = item.icon;
              return (
                <Button
                  aria-pressed={requestedDevice === item.id}
                  key={item.id}
                  onClick={() => handleDeviceChange(item.id)}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  <Icon aria-hidden="true" size={14} />
                  {item.label}
                </Button>
              );
            })}
          </div>

          <div aria-label="Pool partition" className="fm-ml-pool-partitions" role="group">
            {availablePartitions.map((part) => {
              const isCpuOnly = part !== "proxima";
              const lockedOut = requestedDevice === "gpu" && isCpuOnly;
              const selected = partition === part;
              const tile = (
                <button
                  aria-pressed={selected}
                  className="fm-ml-partition-tile"
                  data-selected={selected || undefined}
                  disabled={lockedOut || pending}
                  key={part}
                  onClick={() => setPartition(part)}
                  type="button"
                >
                  {part === "proxima" ? (
                    <Gpu aria-hidden="true" size={16} />
                  ) : (
                    <Cpu aria-hidden="true" size={16} />
                  )}
                  <strong>{part === "standard" ? "Standard" : part === "proxima-cpu" ? "Proxima CPU" : "Proxima GPU"}</strong>
                  <small>{part === "proxima" ? "1 × H100 GPU" : "CPU only"}</small>
                </button>
              );
              return lockedOut ? (
                <DisabledReason
                  key={part}
                  reason="Forced GPU execution requires the Proxima GPU partition (silent GPU→CPU fallback is forbidden)."
                >
                  {tile}
                </DisabledReason>
              ) : (
                tile
              );
            })}
          </div>
        </div>

        {/* Worker Pool Topology */}
        <div className="fm-ml-pool-grid-4">
          <label className="fm-ml-field">
            Workers (N)
            <Input
              aria-label="Parallel workers"
              max={32}
              min={1}
              name="max_workers"
              onChange={(event) => setMaxWorkers(Number(event.target.value))}
              required
              type="number"
              value={maxWorkers || ""}
            />
          </label>
          <label className="fm-ml-field">
            CPUs / worker
            <Input
              aria-invalid={attempted && (!Number.isInteger(numCpus) || numCpus < PCSS_MINIMUM_NUM_CPUS || numCpus > 128) ? "true" : undefined}
              max={128}
              min={PCSS_MINIMUM_NUM_CPUS}
              name="num_cpus"
              onChange={(event) => setNumCpus(Number(event.target.value))}
              required
              type="number"
              value={numCpus || ""}
            />
          </label>
          <label className="fm-ml-field">
            RAM (GB)
            <Input
              aria-invalid={attempted && (!Number.isInteger(memoryGb) || memoryGb < PCSS_MINIMUM_MEMORY_GB || memoryGb > 1024) ? "true" : undefined}
              max={1024}
              min={PCSS_MINIMUM_MEMORY_GB}
              name="memory_gb"
              onChange={(event) => setMemoryGb(Number(event.target.value))}
              required
              type="number"
              value={memoryGb || ""}
            />
          </label>
          <label className="fm-ml-field">
            Walltime
            <Input
              maxLength={9}
              name="time_limit"
              onChange={(event) => setTimeLimit(event.target.value)}
              placeholder="HH:MM:SS"
              required
              value={timeLimit}
            />
          </label>
        </div>

        <div className="fm-ml-field">
          <span>Shard failure policy</span>
          <Select
            onValueChange={(val) => setFailurePolicy(val as MicroLabPoolFailurePolicy)}
            value={failurePolicy}
          >
            <SelectTrigger aria-label="Shard failure policy">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="continue_independent">
                Continue independent shards (collect all valid points)
              </SelectItem>
              <SelectItem value="stop_on_first_error">
                Stop pool on first deterministic shard error
              </SelectItem>
            </SelectContent>
          </Select>
        </div>

        {/* Parametric B_ext Sweep Builder */}
        <div className="fm-ml-pool-sweep-box">
          <div className="fm-ml-label">
            <span>Parametric B_ext sweep shards</span>
            <Badge variant="secondary">
              <Layers aria-hidden="true" size={11} />
              {points || 0} shards → {effectiveWorkers} workers
            </Badge>
          </div>
          <div className="fm-ml-resources">
            <label className="fm-ml-field">
              B_start (T)
              <Input
                aria-label="B_start (T)"
                onChange={(event) => setBStart(event.target.value)}
                required
                value={bStart}
              />
            </label>
            <label className="fm-ml-field">
              B_end (T)
              <Input
                aria-label="B_end (T)"
                onChange={(event) => setBEnd(event.target.value)}
                required
                value={bEnd}
              />
            </label>
            <label className="fm-ml-field">
              Points (M)
              <Input
                aria-label="Points (M)"
                max={1000}
                min={1}
                onChange={(event) => setPoints(Number(event.target.value))}
                required
                type="number"
                value={points || ""}
              />
            </label>
          </div>

          <label className="fm-ml-field">
            <span className="fm-ml-label">
              <span>Python shard template</span>
              <span className="fm-ml-mono">{"{{B_EXT_T}} · {{SHARD_ID}}"}</span>
            </span>
            <Textarea
              aria-label="Python shard template"
              onChange={(event) => setScriptTemplate(event.target.value)}
              required
              rows={5}
              value={scriptTemplate}
            />
          </label>

          <div className="fm-ml-field">
            <div className="fm-ml-label">
              <span>Shared relaxed state / mesh files (optional)</span>
              <label className="fm-ml-file-upload-btn" htmlFor={fileInputId}>
                <FileUp aria-hidden="true" size={13} />
                Attach .zarr.zip / .msh…
              </label>
              <input
                accept=".zip,.msh,.stl,.py,.json"
                className="sr-only"
                id={fileInputId}
                multiple
                onChange={(event) => void handleAttachSharedFiles(event)}
                type="file"
              />
            </div>
            {sharedFiles.length > 0 ? (
              <ul className="fm-ml-attached-files">
                {sharedFiles.map((f) => (
                  <li key={f.remote_name}>
                    <span className="fm-ml-mono">{f.remote_name}</span>
                    <Button
                      aria-label={`Remove ${f.remote_name}`}
                      onClick={() =>
                        setSharedFiles((prev) =>
                          prev.filter((item) => item.remote_name !== f.remote_name),
                        )
                      }
                      size="icon"
                      type="button"
                      variant="ghost"
                    >
                      <Trash2 aria-hidden="true" size={12} />
                    </Button>
                  </li>
                ))}
              </ul>
            ) : (
              <span className="fm-ml-hint">
                Uploaded once per warm worker session with SHA-256 verification (e.g. certified pre-relaxed equilibrium bundle).
              </span>
            )}
          </div>
        </div>

        {attempted && validationError && <p id={`${projectPickerId}-validation`} role="alert">{validationError}</p>}
        {poolError && <p role="alert">{poolError}</p>}
      </fieldset>

      <footer>
        <span className="fm-ml-hint">
          Work-stealing begins as soon as the first Slurm worker connects.
        </span>
        <Button disabled={pending} type="submit" variant="primary">
          {pending ? "Launching pool…" : `Launch ${points || 1}-shard pool`}
          <ArrowRight aria-hidden="true" size={15} />
        </Button>
      </footer>
        </form>
      </details>
    </div>
  );
}

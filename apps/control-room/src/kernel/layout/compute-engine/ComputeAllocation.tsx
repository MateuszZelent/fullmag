"use client";

import { microLabMessage } from "@/kernel/remote/microLabDisplay";
import { Clock3, Cpu, Gpu, HardDrive, Repeat2, Zap } from "lucide-react";
import { useId } from "react";

import type { MicroLabMpiMode, PcssEngineDefaults } from "@/kernel/api/apiTypes";
import { MAX_CPU_MPI_NODES, maxRanksPerNode } from "@/kernel/resources/cpuMpiTopology";
import { describeRunnerPartition, runnerImageIdentity, type RunnerSummary } from "@/kernel/api/microLabRunners";
import { RunnerCapabilityGroups } from "@/shared/compute/RunnerCapabilityGroups";
import { RunnerImageIdentity } from "@/shared/compute/RunnerImageIdentity";
import { PCSS_MINIMUM_MEMORY_GB, PCSS_MINIMUM_NUM_CPUS } from "@/shared/compute/pcssResourceLimits";
import { Button } from "@/shared/ui/Button";

import {
  type RemoteTarget, RESERVED_DURATION_PRESETS,
} from "./computeEngineModel";
import type { useEngineProjects } from "./useEngineProjects";
import { mpiLaunchMode, mpiModeNeedsProject } from "./allocationRules";

type Projects = ReturnType<typeof useEngineProjects>;

const MPI_MODES: readonly { value: MicroLabMpiMode; label: string }[] = [
  { value: "pcss_per_compute", label: "Remote Solver · On demand" },
  { value: "pcss_reserved", label: "Remote Solver · Keep reserved" },
  { value: "pcss_runner", label: "Shared Runner" },
  { value: "headless", label: "Headless" },
  { value: "remote-controlled", label: "Remote Controlled" },
  { value: "remote", label: "Remote" },
  { value: "pool", label: "Pool" },
];

interface Props {
  data: PcssEngineDefaults;
  catalog: Projects;
  target: RemoteTarget;
  change: (patch: Partial<PcssEngineDefaults>, target?: RemoteTarget) => void;
  runners?: readonly RunnerSummary[];
  selectedRunner?: RunnerSummary;
  selectedRunnerId?: string;
  selectRunner?: (runnerId: string) => void;
  runnerLoading?: boolean;
  loadOlderRunners?: () => void;
  runnerError?: string | null;
  refreshRunners?: () => void;
  openMicroLab?: () => void;
  hasMatchingReservation?: boolean;
}

function runnerPartitionLabel(runner: RunnerSummary): string {
  return describeRunnerPartition(runner.configuration.partition);
}

function runnerProgress(runner: RunnerSummary): string {
  if (runner.busy) return "Processing queued work";
  if (runner.state === "ready") return "Ready for work";
  if (runner.state === "starting") return "Starting on MicroLab";
  return "Waiting for MicroLab";
}

function runnerRemainingLabel(seconds: number | null | undefined): string | null {
  if (seconds == null) return null;
  const minutes = Math.max(0, Math.ceil(seconds / 60));
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return hours ? `${hours}h ${rest}m remaining` : `${rest}m remaining`;
}

export function ComputeAllocation({
  data, catalog, target, change, runners = [], selectedRunner,
  selectedRunnerId = "", selectRunner, runnerLoading = false,
  runnerError, refreshRunners, openMicroLab, loadOlderRunners, hasMatchingReservation = false,
}: Props) {
  const id = useId();
  const reserved = target === "pcss_reserved";
  const shared = target === "pcss_runner";
  const automatic = shared && !selectedRunnerId;
  const gpu = data.partition === "proxima";
  const mpi = data.cpu_mpi;
  const launchMode = mpiLaunchMode(data, target);
  const projectMode = !!mpi && mpiModeNeedsProject(launchMode);
  const options = RESERVED_DURATION_PRESETS;
  const selectedImage = selectedRunner
    ? runnerImageIdentity({ release: selectedRunner.release, sif_sha256: selectedRunner.sif_sha256 })
    : null;
  return (
    <section className="fm-ce__allocation" aria-label="MicroLab resources">
      {(!shared || mpi) && <div className="fm-ce__grid">
        <div className="fm-ce__project">
          {projectMode ? (
            <label className="fm-ce__field">MicroLab project
              <select value={data.project_id ?? ""} onChange={event => change({
                project_id: event.currentTarget.value ? Number(event.currentTarget.value) : undefined,
              })}>
                <option value="">Select a project</option>
                {catalog.projects.map(project => <option key={project.id} value={project.id}>{project.name}</option>)}
              </select>
            </label>
          ) : data.project_id == null ? <p>Personal MicroLab allocation · results sync locally.</p> : (
            <><p>Saved MicroLab project {data.project_id}</p>
              <Button size="sm" type="button" onClick={() => change({ project_id: undefined })}>Use personal allocation</Button></>
          )}
          {catalog.error && <Button size="sm" type="button" onClick={catalog.retry}>Retry</Button>}
        </div>
        <label className="fm-ce__field">
          Partition
          <span className="fm-ce__with-icon">
            {gpu ? <Gpu size={15} aria-hidden /> : <Cpu size={15} aria-hidden />}
            <select value={data.partition} onChange={event => {
              const partition = event.target.value as PcssEngineDefaults["partition"];
              change({ partition, requested_device: partition === "proxima" ? "gpu" : "cpu",
                ...(partition === "proxima" && mpi ? { cpu_mpi: undefined } : {}) });
            }}>
              <option disabled={!catalog.partitions.includes("standard")} value="standard">CPU · standard</option>
              <option disabled={!catalog.partitions.includes("proxima-cpu")} value="proxima-cpu">CPU · proxima-cpu</option>
              <option disabled={!catalog.partitions.includes("proxima")} value="proxima">GPU · proxima (H100)</option>
            </select>
          </span>
        </label>
      </div>}
      {mpi ? <fieldset className="fm-ce__field">
        <legend>MPI launch</legend>
        <label className="fm-ce__field">MicroLab mode
          <select value={launchMode} onChange={event => {
            const mode = event.currentTarget.value as MicroLabMpiMode;
            change({ cpu_mpi: { ...mpi, mode }, ...(mpiModeNeedsProject(mode) ? {} : { project_id: undefined }) }, "pcss_per_compute");
          }}>
            {MPI_MODES.map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
          </select>
        </label>
        <p>CPU MPI supports a linear sequence of Run stages with default magnetization continuation for verified FEM or FDM models. Groups, macros and sweeps are unavailable.</p>
        <p>MicroLab manages the allocation and returns verified results. Project modes require an authorized project.</p>
        {(launchMode === "pcss_reserved" || launchMode === "pcss_runner") &&
          <p>Each Compute opens and releases its own MPI allocation. Reuse across Compute calls is unavailable.</p>}
        {target !== "pcss_per_compute" && <Button type="button" size="sm" onClick={() =>
          change({ cpu_mpi: { ...mpi, mode: launchMode } }, "pcss_per_compute")}>Update MPI routing</Button>}
      </fieldset> : <fieldset className="fm-ce__field">
        <legend>Allocation</legend>
        <div className="fm-ce__toggle fm-ce__allocation-toggle">
          <label>
            <input type="radio" name={id + "-allocation"} checked={!reserved && !shared}
              onChange={() => change({}, "pcss_per_compute")} />
            <Zap size={14} aria-hidden />On demand
          </label>
          <label>
            <input type="radio" name={id + "-allocation"} checked={reserved}
              onChange={() => change({}, "pcss_reserved")} />
            <Repeat2 size={14} aria-hidden />Keep reserved
          </label>
          <label>
            <input type="radio" name={id + "-allocation"} checked={shared}
              onChange={() => change({}, "pcss_runner")} />
            <Cpu size={14} aria-hidden />Shared runner
          </label>
        </div>
        <p>{reserved
          ? "Keep the allocation between runs. Idle time counts toward the allocation."
          : shared
            ? "Queue this study on a runner you already reserved from HOME. No new Slurm allocation is created."
            : "Compute queues a task when needed. Fullmag releases it after copying results."}</p>
      </fieldset>}
      {shared && !mpi && (
        <div className="fm-ce__runner-select">
          <label className="fm-ce__field">
            Existing MicroLab runner
            <select name="shared-runner" value={selectedRunnerId}
              disabled={runnerLoading || runners.length === 0}
              onChange={event => selectRunner?.(event.currentTarget.value)}>
              <option value="">{runnerLoading ? "Loading runners…" : "Automatic · idle runner matching resources"}</option>
              {runners.map(runner => (
                <option key={runner.runner_id} value={runner.runner_id}>
                  {runner.name} · task {runner.task_id} · {runnerPartitionLabel(runner)} · {runner.state}
                </option>
              ))}
            </select>
          </label>
          {automatic && <div className="fm-ce__grid">
            <div className="fm-ce__project">
              {data.project_id == null ? <p>Personal MicroLab runner</p> : (
                <><p>Saved MicroLab project {data.project_id}</p>
                  <Button size="sm" type="button" onClick={() => change({ project_id: undefined })}>Use personal runner</Button></>
              )}
            </div>
            <label className="fm-ce__field">Runner partition
              <select value={data.partition} onChange={event => change({
                partition: event.target.value as PcssEngineDefaults["partition"],
                requested_device: "auto",
              })}>
                <option value="standard">CPU · standard</option>
                <option value="proxima-cpu">CPU · proxima-cpu</option>
                <option value="proxima">GPU · proxima (H100)</option>
              </select>
            </label>
          </div>}
          {selectedRunner ? (
            <div className="fm-ce__runner-summary" role="status">
              {!selectedRunnerId && <p>Automatic selection · Apply pins this study to the runner shown below.</p>}
              <strong>{selectedRunner.name} · task {selectedRunner.task_id}</strong>
              <p>{selectedRunner.project_id == null ? "No MicroLab project · results sync locally" : `Project ${selectedRunner.project_id}`} · {runnerPartitionLabel(selectedRunner)} · {selectedRunner.configuration.num_cpus} CPU · {selectedRunner.configuration.memory_gb} GB · {selectedRunner.configuration.time_limit}</p>
              <RunnerImageIdentity compact image={selectedImage} />
              <p>{runnerProgress(selectedRunner)} · {selectedRunner.ready_count} waiting · {selectedRunner.staging_count} preparing · {selectedRunner.pending_deliveries} {selectedRunner.pending_deliveries === 1 ? "result" : "results"} to collect{runnerRemainingLabel(selectedRunner.remaining_seconds) ? ` · ${runnerRemainingLabel(selectedRunner.remaining_seconds)}` : ""}</p>
              <RunnerCapabilityGroups
                lanes={selectedRunner.lanes}
                partition={selectedRunner.configuration.partition}
              />
              <p>Each simulation selects its solver, precision and device. Auto uses {selectedRunner.configuration.partition === "proxima" ? "GPU" : "CPU"}.</p>
            </div>
          ) : runnerError ? (
            <div className="fm-ce__results fm-ce__runner-empty" role="alert">
              <div><strong>Could not load shared runners</strong><p>{microLabMessage(runnerError)}</p></div>
              <Button type="button" size="sm" variant="secondary" onClick={refreshRunners}>Retry</Button>
            </div>
          ) : !runnerLoading && runners.length === 0 ? (
            <div className="fm-ce__results fm-ce__runner-empty">
              <div><strong>No available shared runner</strong>
                <p>Reserve a runner from HOME. It can accept work for this session and others.</p>
              </div>
              <Button type="button" size="sm" onClick={openMicroLab}>Open MicroLab HOME</Button>
              <Button type="button" size="sm" variant="secondary" onClick={refreshRunners}>Refresh</Button>
            </div>
          ) : null}
          {loadOlderRunners && (
            <Button type="button" disabled={runnerLoading} size="sm" variant="secondary" onClick={loadOlderRunners}>
              Look for older runners
            </Button>
          )}
        </div>
      )}
      {(!gpu || mpi) && <fieldset className="fm-ce__field">
        <legend>CPU distribution</legend>
        <label>
          <input type="checkbox" checked={!!mpi} onChange={event => change(event.target.checked
            ? { requested_device: "cpu", project_id: undefined, cpu_mpi: { nodes: 2, ranks_per_node: 1, fabric: "infiniband_required", mode: launchMode } }
            : { cpu_mpi: undefined }, "pcss_per_compute")} /> MPI over InfiniBand
        </label>
        {mpi && <div className="fm-ce__grid">
          <label className="fm-ce__field">Nodes
            <select value={mpi.nodes} onChange={event => {
              const nodes = Number(event.target.value);
              change({ cpu_mpi: { ...mpi, nodes, ranks_per_node: Math.min(mpi.ranks_per_node, maxRanksPerNode(nodes)) } });
            }}>
              {Array.from({ length: MAX_CPU_MPI_NODES }, (_, i) => <option key={i} value={i + 1}>{i + 1}</option>)}
            </select>
          </label>
          <label className="fm-ce__field">MPI ranks per node
            <select value={mpi.ranks_per_node} disabled={maxRanksPerNode(mpi.nodes) === 1}
              onChange={e => change({ cpu_mpi: { ...mpi, ranks_per_node: Number(e.target.value) } })}>
              <option value={1}>1</option>
              {maxRanksPerNode(mpi.nodes) === 2 && <option value={2}>2</option>}
            </select>
          </label>
          <p>MicroLab reserves four additional CPU cores per node for services.</p>
        </div>}
      </fieldset>}
      {(!shared || automatic || mpi) && <div className="fm-ce__grid fm-ce__resources">
        <label className="fm-ce__field">{mpi ? "Solver CPUs per node" : "CPU cores"}
          <input type="number" min={mpi ? 6 : hasMatchingReservation ? Math.min(data.num_cpus, PCSS_MINIMUM_NUM_CPUS) : PCSS_MINIMUM_NUM_CPUS} max={mpi ? 124 : 128} required value={data.num_cpus || ""}
            onChange={e => change({ num_cpus: e.currentTarget.valueAsNumber })} />
        </label>
        <label className="fm-ce__field">{mpi ? "Memory per node (GiB)" : "Memory (GB)"}
          <input type="number" min={hasMatchingReservation ? Math.min(data.memory_gb, PCSS_MINIMUM_MEMORY_GB) : PCSS_MINIMUM_MEMORY_GB} max={1024} required value={data.memory_gb || ""}
            onChange={e => change({ memory_gb: e.currentTarget.valueAsNumber })} />
        </label>
        <label className="fm-ce__field">{(mpi ? launchMode === "pcss_reserved" || launchMode === "pcss_runner" : reserved) ? "Reservation" : "Time limit"}
          {(mpi ? launchMode === "pcss_reserved" || launchMode === "pcss_runner" : reserved) ? (
            <select value={data.reserved_duration_minutes} onChange={event => {
              const minutes = Number(event.target.value);
              change({ reserved_duration_minutes: minutes,
                idle_auto_release_minutes: Math.min(minutes, data.idle_auto_release_minutes) });
            }}>
              {!options.some(p => p.minutes === data.reserved_duration_minutes) && (
                <option value={data.reserved_duration_minutes}>{data.reserved_duration_minutes} min</option>
              )}
              {options.map(p => <option key={p.minutes} value={p.minutes}>{p.shortLabel}</option>)}
            </select>
          ) : (
            <span className="fm-ce__with-icon">
              <Clock3 size={14} aria-hidden />
              <input required value={data.per_compute_time_limit} placeholder={mpi ? "HH:MM:00" : "HH:MM:SS"}
                onChange={e => change({ per_compute_time_limit: e.target.value })} />
            </span>
          )}
        </label>
      </div>}
      <div className="fm-ce__results">
        <HardDrive size={17} aria-hidden />
        <div>
          <strong>Results on this computer</strong>
          <p>MicroLab runs the solver in a temporary working directory. Fullmag verifies the results when it downloads them.</p>
        </div>
      </div>
    </section>
  );
}

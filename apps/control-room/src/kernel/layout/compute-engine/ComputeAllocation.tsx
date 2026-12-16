"use client";

import { Clock3, Cpu, Gpu, HardDrive, Repeat2, Zap } from "lucide-react";
import { useId } from "react";

import type { PcssEngineDefaults } from "@/kernel/api/apiTypes";
import { MicroLabProjectPicker } from "@/kernel/remote/MicroLabProjectPicker";
import { Button } from "@/shared/ui/Button";

import {
  type RemoteTarget, RESERVED_DURATION_PRESETS, validateGpuPartitionChoice,
} from "./computeEngineModel";
import type { useEngineProjects } from "./useEngineProjects";

type Projects = ReturnType<typeof useEngineProjects>;

export function allocationProblem(
  data: PcssEngineDefaults, target: RemoteTarget, catalog: Projects,
): string | null {
  if (catalog.loading) return "Loading your projects…";
  if (catalog.error) return catalog.error;
  if (!catalog.projects.length) return "You don’t have access to a project with PCSS storage.";
  if (!catalog.projects.some(project => project.id === data.project_id)) {
    return data.project_id ? "The saved project is unavailable. Choose another project."
      : "Select a project to use its PCSS allocation.";
  }
  if (!catalog.partitions.includes(data.partition)) {
    return "Select an available PCSS partition.";
  }
  const problem = validateGpuPartitionChoice(data.requested_device, data.partition);
  if (problem) return problem;
  if (!Number.isInteger(data.num_cpus) || data.num_cpus < 4 || data.num_cpus > 128) {
    return "Allocate 4 to 128 CPU cores.";
  }
  if (!Number.isInteger(data.memory_gb) || data.memory_gb < 1 || data.memory_gb > 1024) {
    return "Choose 1 to 1024 GB of memory.";
  }
  if (target === "pcss_reserved") {
    if (!Number.isInteger(data.reserved_duration_minutes) || data.reserved_duration_minutes < 30 ||
        data.reserved_duration_minutes > 10080) return "Reserve between 30 minutes and 7 days.";
    if (!Number.isInteger(data.idle_auto_release_minutes) || data.idle_auto_release_minutes < 0 ||
        data.idle_auto_release_minutes > data.reserved_duration_minutes) {
      return "Idle time must fit inside the reservation. Use 0 to turn off automatic release.";
    }
  } else {
    const [h,m,s] = data.per_compute_time_limit.split(":").map(Number);
    const seconds = h * 3600 + m * 60 + s;
    if (!/^\d{2,3}:[0-5]\d:[0-5]\d$/.test(data.per_compute_time_limit) ||
        seconds < 1 || seconds > 604800) return "Use HH:MM:SS for a time limit of up to 7 days.";
  }
  return null;
}

interface Props {
  data: PcssEngineDefaults;
  catalog: Projects;
  target: RemoteTarget;
  change: (patch: Partial<PcssEngineDefaults>, target?: RemoteTarget) => void;
}

export function ComputeAllocation({ data, catalog, target, change }: Props) {
  const id = useId();
  const reserved = target === "pcss_reserved";
  const gpu = data.partition === "proxima";
  const options = RESERVED_DURATION_PRESETS;
  return (
    <section className="fm-ce__allocation" aria-label="PCSS resources">
      <div className="fm-ce__grid">
        <div className="fm-ce__project">
          <MicroLabProjectPicker id={id} projects={catalog.projects}
            value={data.project_id ?? null} select={project_id => change({ project_id })} />
          {!catalog.loading && (catalog.error || !catalog.projects.length) && (
            <Button size="sm" type="button" onClick={catalog.retry}>Retry</Button>
          )}
        </div>
        <label className="fm-ce__field">
          Partition
          <span className="fm-ce__with-icon">
            {gpu ? <Gpu size={15} aria-hidden /> : <Cpu size={15} aria-hidden />}
            <select value={data.partition} onChange={event => {
              const partition = event.target.value as PcssEngineDefaults["partition"];
              change({ partition, requested_device: partition === "proxima" ? "gpu" : "cpu" });
            }}>
              <option disabled={!catalog.partitions.includes("standard")} value="standard">CPU · standard</option>
              <option disabled={!catalog.partitions.includes("proxima-cpu")} value="proxima-cpu">CPU · proxima-cpu</option>
              <option disabled={!catalog.partitions.includes("proxima")} value="proxima">GPU · proxima (H100)</option>
            </select>
          </span>
        </label>
      </div>
      <fieldset className="fm-ce__field">
        <legend>Allocation</legend>
        <div className="fm-ce__toggle">
          <label>
            <input type="radio" name={id + "-allocation"} checked={!reserved}
              onChange={() => change({}, "pcss_per_compute")} />
            <Zap size={14} aria-hidden />On demand
          </label>
          <label>
            <input type="radio" name={id + "-allocation"} checked={reserved}
              onChange={() => change({}, "pcss_reserved")} />
            <Repeat2 size={14} aria-hidden />Keep reserved
          </label>
        </div>
        <p>{reserved ? "Keep the allocation between runs. Idle time also uses your project budget."
          : "Compute queues a task when needed. Fullmag releases it after copying results."}</p>
      </fieldset>
      <div className="fm-ce__grid fm-ce__resources">
        <label className="fm-ce__field">CPU cores
          <input type="number" min={4} max={128} required value={data.num_cpus || ""}
            onChange={e => change({ num_cpus: Number(e.target.value) })} />
        </label>
        <label className="fm-ce__field">Memory (GB)
          <input type="number" min={1} max={1024} required value={data.memory_gb || ""}
            onChange={e => change({ memory_gb: Number(e.target.value) })} />
        </label>
        <label className="fm-ce__field">{reserved ? "Reservation" : "Time limit"}
          {reserved ? (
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
              <input required value={data.per_compute_time_limit} placeholder="HH:MM:SS"
                onChange={e => change({ per_compute_time_limit: e.target.value })} />
            </span>
          )}
        </label>
      </div>
      <div className="fm-ce__results">
        <HardDrive size={17} aria-hidden />
        <div>
          <strong>Results on this computer</strong>
          <p>PCSS uses temporary project scratch. Fullmag verifies the local files before removing the remote copy.</p>
        </div>
      </div>
    </section>
  );
}

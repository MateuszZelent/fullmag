import type { MicroLabMpiMode, PcssEngineDefaults, ReservedEngineLease } from "@/kernel/api/apiTypes";
import { validCpuMpiTopology } from "@/kernel/resources/cpuMpiTopology";

import { type RemoteTarget, validateGpuPartitionChoice } from "./computeEngineModel";
import type { useEngineProjects } from "./useEngineProjects";
import { PCSS_MINIMUM_MEMORY_GB, PCSS_MINIMUM_NUM_CPUS } from "@/shared/compute/pcssResourceLimits";

type Projects = ReturnType<typeof useEngineProjects>;

export function mpiLaunchMode(data: PcssEngineDefaults, target: RemoteTarget): MicroLabMpiMode {
  return data.cpu_mpi?.mode ?? target;
}

export function mpiModeNeedsProject(mode: MicroLabMpiMode) {
  return mode === "headless" || mode === "remote-controlled" || mode === "remote" || mode === "pool";
}

/** Validate the settings shared by the dialog and the ordinary Compute command. */
export function mpiComputeSettingsProblem(data: PcssEngineDefaults, target: RemoteTarget): string | null {
  const mpi = data.cpu_mpi;
  if (!mpi) return null;
  const mode = mpiLaunchMode(data, target);
  if (mpiModeNeedsProject(mode) && data.project_id == null)
    return "Select a MicroLab project for this launch mode.";
  if (!mpiModeNeedsProject(mode) && data.project_id != null)
    return "Use your personal allocation for this MPI launch mode.";
  if (target !== "pcss_per_compute")
    return "Select the MPI launch mode to update this saved routing.";
  if (data.requested_device !== "cpu" || data.partition === "proxima" || mpi.fabric !== "infiniband_required")
    return "CPU MPI needs a CPU partition and InfiniBand.";
  if (!validCpuMpiTopology(mpi.nodes, mpi.ranks_per_node))
    return "Select 1–15 nodes. Two ranks per node are available on 2 or 3 nodes.";
  if (!Number.isInteger(data.num_cpus) || data.num_cpus < 6 || data.num_cpus > 124 || data.num_cpus % mpi.ranks_per_node)
    return "Choose 6–124 solver CPUs per node, divided evenly between ranks.";
  if (!Number.isInteger(data.memory_gb) || data.memory_gb < 24 || data.memory_gb > 1024)
    return "Choose 24–1024 GiB per node.";
  if (mode === "remote" && (data.num_cpus + 4 > 48 || data.memory_gb > 700))
    return "Remote mode allows up to 48 allocated CPUs and 700 GiB per node.";
  if (data.output_directory?.trim())
    return "CPU MPI uses the default Fullmag results folder. Clear the custom output directory.";
  const match = /^(\d{2,3}):([0-5]\d):00$/.exec(data.per_compute_time_limit.trim());
  if (!match || Number(match[1]) * 60 + Number(match[2]) < 1 ||
      Number(match[1]) * 60 + Number(match[2]) > 10080)
    return "CPU MPI requires a whole-minute time limit in HH:MM:00 format, up to 7 days.";
  if (mode === "pcss_reserved" || mode === "pcss_runner") {
    if (!Number.isInteger(data.reserved_duration_minutes) || data.reserved_duration_minutes < 30 ||
        data.reserved_duration_minutes > 10080)
      return "Reserve between 30 minutes and 7 days.";
  }
  return null;
}

function fields(raw: unknown): Record<string, unknown> {
  return raw && typeof raw === "object" ? raw as Record<string, unknown> : {};
}

export function studyResources(scene: unknown) {
  const root = fields(scene);
  const study = fields(root.study ?? fields(root.scene).study ?? root);
  const resources = fields(study.compute_resources);
  const layout = fields(resources.parallelism);
  const ram = fields(resources.ram).reservation_bytes;
  const { ranks, ranks_per_node: perNode, threads_per_rank: threads } = layout;
  const nodes = typeof ranks === "number" && typeof perNode === "number" ? ranks / perNode : NaN;
  const gpu = study.requested_device === "gpu" || resources.gpu != null || Number(layout.gpus_per_rank ?? 0) > 0;
  const distributed = layout.kind === "distributed";
  const valid = distributed && !gpu && resources.schema_version === "compute_resources.v1"
    && fields(resources.target).kind === "pool" && typeof perNode === "number"
    && validCpuMpiTopology(nodes, perNode) && typeof threads === "number" && Number.isInteger(threads)
    && threads * perNode >= 6 && threads * perNode <= 124;
  const memory = typeof ram === "number" ? Math.ceil(ram / nodes / 1024 ** 3) : 0;
  return { study, gpu, distributed, memory, layout: valid
    ? { nodes, ranks_per_node: perNode, threads_per_rank: threads } : null };
}

/** Import an authored topology on the first move to PCSS. Keep explicit overrides visible. */
export function withStudyMpiDefaults(scene: unknown, p: PcssEngineDefaults): PcssEngineDefaults {
  const { layout, memory } = studyResources(scene);
  if (!layout || p.cpu_mpi) return p;
  return {
    ...p, project_id: undefined, requested_device: "cpu", partition: p.partition === "proxima" ? "standard" : p.partition,
    num_cpus: layout.ranks_per_node * layout.threads_per_rank,
    memory_gb: Math.max(PCSS_MINIMUM_MEMORY_GB, memory || p.memory_gb),
    cpu_mpi: { nodes: layout.nodes, ranks_per_node: layout.ranks_per_node, fabric: "infiniband_required" },
  };
}

export function studyMpiProblem(scene: unknown, p: PcssEngineDefaults): string | null {
  const { study, gpu, distributed, layout, memory } = studyResources(scene);
  const mpi = p.cpu_mpi;
  if (!mpi) return distributed ? "This study requires distributed execution. Select a matching MPI allocation." : null;
  if (gpu) return "This study requires a GPU. CPU MPI cannot run it.";
  if (study.compute_resources != null && !layout) return "The study's resource request is incompatible with CPU MPI.";
  if (layout && (layout.nodes !== mpi.nodes || layout.ranks_per_node !== mpi.ranks_per_node
      || layout.threads_per_rank * mpi.ranks_per_node !== p.num_cpus))
    return `This study requires ${layout.nodes} nodes, ${layout.ranks_per_node} ranks per node and ${layout.threads_per_rank} threads per rank.`;
  if (memory > p.memory_gb) return `This study needs at least ${memory} GiB of memory per node.`;
  if (study.requested_cpu_threads != null && study.requested_cpu_threads !== p.num_cpus / mpi.ranks_per_node)
    return "The simulation's CPU thread count must match the MPI threads per rank.";
  return null;
}

export function allocationProblem(
  data: PcssEngineDefaults, target: RemoteTarget, catalog: Projects,
  hasMatchingReservation = false,
): string | null {
  if (catalog.loading) return "Loading your projects…";
  if (catalog.error) return catalog.error;
  if (data.project_id != null && (!Number.isSafeInteger(data.project_id) || data.project_id < 1
      || !catalog.projects.some(project => project.id === data.project_id))) {
    return "The saved MicroLab project is unavailable. Use your personal allocation.";
  }
  if (!catalog.partitions.includes(data.partition)) {
    return "Select an available MicroLab partition.";
  }
  const problem = validateGpuPartitionChoice(data.requested_device, data.partition);
  if (problem) return problem;
  if (!Number.isInteger(data.num_cpus) || data.num_cpus < 1 || data.num_cpus > 128) {
    return "Allocate 1 to 128 CPU cores.";
  }
  if (!Number.isInteger(data.memory_gb) || data.memory_gb < 1 || data.memory_gb > 1024) {
    return "Choose 1 to 1024 GB of memory.";
  }
  const mpi = data.cpu_mpi;
  const mpiProblem = mpiComputeSettingsProblem(data, target);
  if (mpiProblem) return mpiProblem;
  if (!mpi && !hasMatchingReservation && data.num_cpus < PCSS_MINIMUM_NUM_CPUS) {
    return `New MicroLab allocations require at least ${PCSS_MINIMUM_NUM_CPUS} CPU cores.`;
  }
  if ((mpi || !hasMatchingReservation) && data.memory_gb < PCSS_MINIMUM_MEMORY_GB) {
    return `New MicroLab allocations require at least ${PCSS_MINIMUM_MEMORY_GB} GB RAM.`;
  }
  if ((mpi ? mpiLaunchMode(data, target) : target) === "pcss_reserved") {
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

export function matchesAllocation(
  lease: ReservedEngineLease, defaults: PcssEngineDefaults, receivedAt: number, sessionId?: string,
) {
  return !defaults.cpu_mpi && !["failed", "released"].includes(lease.status) &&
    (lease.project_id ?? null) === (defaults.project_id ?? null) && lease.partition === defaults.partition &&
    lease.requested_device === defaults.requested_device &&
    lease.num_cpus === defaults.num_cpus && lease.memory_gb === defaults.memory_gb &&
    (lease.expires_at_ms == null || lease.expires_at_ms > receivedAt) &&
    (defaults.share_reservation_across_projects || lease.attached_workspace_project_id === sessionId);
}

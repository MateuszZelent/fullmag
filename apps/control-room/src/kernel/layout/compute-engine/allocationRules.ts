import type { PcssEngineDefaults, ReservedEngineLease } from "@/kernel/api/apiTypes";

import { type RemoteTarget, validateGpuPartitionChoice } from "./computeEngineModel";
import type { useEngineProjects } from "./useEngineProjects";
import { PCSS_MINIMUM_MEMORY_GB, PCSS_MINIMUM_NUM_CPUS } from "@/shared/compute/pcssResourceLimits";

type Projects = ReturnType<typeof useEngineProjects>;

export function allocationProblem(
  data: PcssEngineDefaults, target: RemoteTarget, catalog: Projects,
  hasMatchingReservation = false,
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
  if (!Number.isInteger(data.num_cpus) || data.num_cpus < 1 || data.num_cpus > 128) {
    return "Allocate 1 to 128 CPU cores.";
  }
  if (!Number.isInteger(data.memory_gb) || data.memory_gb < 1 || data.memory_gb > 1024) {
    return "Choose 1 to 1024 GB of memory.";
  }
  if (!hasMatchingReservation && data.num_cpus < PCSS_MINIMUM_NUM_CPUS) {
    return `New PCSS allocations require at least ${PCSS_MINIMUM_NUM_CPUS} CPU cores.`;
  }
  if (!hasMatchingReservation && data.memory_gb < PCSS_MINIMUM_MEMORY_GB) {
    return `New PCSS allocations require at least ${PCSS_MINIMUM_MEMORY_GB} GB RAM.`;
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

export function matchesAllocation(
  lease: ReservedEngineLease, defaults: PcssEngineDefaults, receivedAt: number, sessionId?: string,
) {
  return !["failed", "released"].includes(lease.status) &&
    lease.project_id === defaults.project_id && lease.partition === defaults.partition &&
    lease.requested_device === defaults.requested_device &&
    lease.num_cpus === defaults.num_cpus && lease.memory_gb === defaults.memory_gb &&
    (lease.expires_at_ms == null || lease.expires_at_ms > receivedAt) &&
    (defaults.share_reservation_across_projects || lease.attached_workspace_project_id === sessionId);
}

"use client";

import { useEffect, useState } from "react";

import type { MicroLabQueueReply, PcssEngineDefaults } from "@/kernel/api/apiTypes";
import type { RemoteTarget } from "./computeEngineModel";
import { useKernel } from "@/kernel/KernelContext";

type Catalog = Extract<MicroLabQueueReply, { operation: "catalog" }>;
interface Selection {
  handle: string;
  generation: number;
  projects: Catalog["projects"];
  partitions: NonNullable<Catalog["partitions"]>;
  mpiLimit?: number;
  mpiBoxEnabled?: boolean;
  mpiStudyEnabled?: boolean;
  mpiModelV2Enabled?: boolean;
  error?: string;
}

export function useEngineProjects(handle: string | null) {
  const { api } = useKernel();
  const [generation, setGeneration] = useState(0);
  const [selection, setSelection] = useState<Selection | null>(null);
  useEffect(() => {
    if (!handle) return;
    const controller = new AbortController();
    const { signal } = controller;
    void api.microLab.queue(handle, { operation: "catalog" }, signal).then(reply => {
      if (signal.aborted) return;
      if (reply.operation !== "catalog" || !Array.isArray(reply.projects)) {
        throw new Error("MicroLab did not return a project list.");
      }
      if (reply.temporary_engine_protocol !== 1) {
        throw new Error("MicroLab needs an update to run temporary Compute Engine jobs. You can still use Local.");
      }
      if (!reply.enabled || !reply.partitions?.length) {
        throw new Error("No MicroLab partition is currently available for Fullmag.");
      }
      const verified = new Set(reply.temporary_engine_partitions);
      const partitions = reply.partitions.filter(p => verified.has(p));
      if (!partitions.length) {
        throw new Error("No MicroLab image has passed Compute Engine verification yet. You can still use Local.");
      }
      setSelection({ handle, generation, projects: reply.projects, partitions, mpiLimit: reply.cpu_mpi_max_nodes,
        mpiBoxEnabled: reply.cpu_mpi_box_solve_enabled,
        mpiStudyEnabled: "cpu_mpi_study_enabled" in reply && reply.cpu_mpi_study_enabled === true,
        mpiModelV2Enabled: reply.cpu_mpi_model_v2_enabled === true });
    }).catch(error => {
      if (signal.aborted) return;
      setSelection({ handle, generation, projects: [], partitions: [],
        error: error instanceof Error ? error.message : "Could not load MicroLab projects." });
    });
    return () => controller.abort();
  }, [api.microLab, handle, generation]);
  const current = selection?.handle === handle && selection.generation === generation ? selection : null;
  return {
    loading: !!handle && !current,
    projects: current?.projects ?? [],
    partitions: current?.partitions ?? [],
    mpiLimit: current?.mpiLimit,
    mpiBoxEnabled: current?.mpiBoxEnabled,
    mpiStudyEnabled: current?.mpiStudyEnabled,
    mpiModelV2Enabled: current?.mpiModelV2Enabled,
    error: current?.error,
    retry: () => setGeneration(n => n + 1),
  };
}

/** Resource planning is read-only. Study execution needs a separate capability. */
export function useStudyMpiPlan(handle: string | null, data: PcssEngineDefaults, target: RemoteTarget,
  catalog: Pick<Selection, "mpiLimit" | "mpiBoxEnabled" | "mpiStudyEnabled" | "mpiModelV2Enabled">,
  eligible: boolean) {
  const { api } = useKernel();
  const { cpu_mpi: mpi, partition, project_id, memory_gb, num_cpus } = data;
  const mode = mpi?.mode ?? target;
  const [result, setResult] = useState<{ handle: string; key: string; message: string; valid: boolean }>();
  const { mpiLimit: limit, mpiBoxEnabled, mpiStudyEnabled, mpiModelV2Enabled } = catalog;
  const key = JSON.stringify([mode, project_id, partition, mpi, memory_gb, num_cpus, limit,
    mpiBoxEnabled, mpiStudyEnabled, mpiModelV2Enabled]);
  const reason = mpiBoxEnabled === false ? "The MicroLab CPU MPI Solve gateway is disabled."
    : !limit ? "MicroLab has not enabled CPU MPI reservations on this account."
    : mpi && mpi.nodes > limit ? `This account allows up to ${limit} nodes.`
    : !mpiModelV2Enabled || !mpiStudyEnabled ? "MicroLab has not qualified MPI for full studies."
    : null;
  useEffect(() => {
    if (!eligible || !handle || !mpi || partition === "proxima" || limit === undefined) return;
    const controller = new AbortController();
    const { signal } = controller;
    const save = (message: string, valid: boolean) => {
      if (!signal.aborted) setResult({ handle, key, message, valid });
    };
    void api.microLab.queue(handle, {
      operation: "plan_cpu_mpi", mode, project_id: project_id ?? null, partition, max_workers: 1, num_gpus: 0,
      allocation: { nodes: mpi.nodes, ranks_per_node: mpi.ranks_per_node, fabric: mpi.fabric,
        schema: "fullmag.microlab.cpu_mpi.v1", threads_per_rank: num_cpus / mpi.ranks_per_node,
        memory_mib_per_node: memory_gb * 1024 },
    }, signal).then(reply => {
      if (reply.operation !== "plan_cpu_mpi" || (reply.project_id ?? null) !== (project_id ?? null) || reply.mode !== mode
        || reply.can_submit !== false || reply.reasons.length !== 1 || reply.reasons[0] !== "MPI_RUNTIME_UNQUALIFIED"
        || reply.allocation.schema !== "fullmag.microlab.cpu_mpi.v1"
        || reply.partition !== partition || reply.max_workers !== 1 || reply.allocation.nodes !== mpi.nodes
        || reply.allocation.ranks_per_node !== mpi.ranks_per_node || reply.allocation.fabric !== mpi.fabric
        || reply.allocation.threads_per_rank !== num_cpus / mpi.ranks_per_node
        || reply.allocation.memory_mib_per_node !== memory_gb * 1024
        || reply.budget.solver_cpus !== mpi.nodes * num_cpus
        || reply.budget.allocated_cpus !== mpi.nodes * (num_cpus + 4)
        || reply.budget.allocated_cpus_per_node !== num_cpus + 4
        || reply.budget.slurm_cpus_per_task !== (num_cpus + 4) / mpi.ranks_per_node
        || reply.budget.concurrent_nodes !== mpi.nodes || reply.budget.ranks !== mpi.nodes * mpi.ranks_per_node
        || reply.budget.memory_mib !== mpi.nodes * memory_gb * 1024)
        throw new Error("Unconfirmed MPI plan");
      const summary = `${reply.budget.solver_cpus} solver CPUs · ${reply.budget.allocated_cpus} allocated CPUs · ${reply.budget.memory_mib / 1024} GiB total. No nodes reserved.`;
      save(reason ? `${summary} ${reason}` : summary, !reason);
    }).catch(() => save("MicroLab could not confirm the requested MPI allocation. No nodes reserved.", false));
    return () => controller.abort();
  }, [api.microLab, handle, key, eligible, mode, project_id, partition, mpi, memory_gb, num_cpus, limit, reason]);
  if (!eligible || !mpi) return { issue: null, message: null };
  if (limit === undefined) return { issue: reason, message: null };
  if (result?.handle !== handle || result.key !== key) return { issue: "Checking CPU MPI resources with MicroLab…", message: null };
  return { issue: result.valid ? null : result.message, message: result.message };
}

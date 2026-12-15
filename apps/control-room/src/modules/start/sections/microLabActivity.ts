import type { MicroLabQueueReply, MicroLabWorkspaceResource } from "@/kernel/api/apiTypes";

export type Catalog = Extract<MicroLabQueueReply, { operation: "catalog" }>;
export type ActivityRecord = NonNullable<Catalog["activity"]>[number];
export type Phase = "Queued" | "Starting" | "Running" | "Finishing" | "Paused" | "Other" | "Ended";
export type Workload = {
  key: string;
  id: number;
  name: string;
  project: string;
  kind: "Remote" | "WebUI" | "Headless" | "With UI";
  slurm: string | null;
  phase: Phase;
  status: string;
  progress?: number | null;
  resources?: string;
  record?: ActivityRecord;
};

function normalize(text: string) {
  return text.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "").replaceAll("ł", "l");
}

export function matches(text: string, search: string) {
  const name = normalize(text);
  return normalize(search).trim().split(/\s+/).every(word => name.includes(word));
}

function phase(status: string): Phase {
  switch (status.toUpperCase()) {
    case "SUBMITTING": case "CREATED": case "PENDING": case "DISPATCHING": case "WAITING": case "SUBMITTED": return "Queued";
    case "CONFIGURING": case "ASSIGNED": return "Starting";
    case "RUNNING": return "Running";
    case "COMPLETING": return "Finishing";
    case "FROZEN": return "Paused";
    case "COMPLETED": case "CANCELLED": case "FAILED": case "ERROR": case "TIMEOUT":
    case "OUT_OF_MEMORY": case "NODE_FAIL": case "PREEMPTED": case "DEADLINE": case "REVOKED": return "Ended";
    default: return "Other";
  }
}

// A Remote worker also appears in /tasks. Container IDs live in a separate namespace.
export function activity(workspace: MicroLabWorkspaceResource | undefined, catalog: Catalog | null) {
  const projects = new Map(catalog?.projects.map(item => [item.id, item.name]));
  const project = (id: number | null) => id ? (projects.get(id) ?? `Project #${id}`) : "No project";
  const jobs = new Map<string, Workload>();
  for (const job of workspace?.sessions ?? []) {
    const key = "session:" + job.id;
    if (job.project_id && job.project_name) projects.set(job.project_id, job.project_name);
    jobs.set(key, {
      key, id: job.id, name: job.name, kind: "WebUI", status: job.status, phase: phase(job.status),
      project: job.project_name || project(job.project_id), slurm: job.slurm_job_id,
      resources: ["PCSS", job.partition, `${job.num_cpus} CPU`, job.num_gpus && `${job.num_gpus} GPU`,
        `${job.memory_gb} GB`, job.time_limit].filter(Boolean).join(" · "),
    });
  }
  for (const task of workspace?.tasks ?? []) {
    const key = "task:" + task.id;
    jobs.set(key, {
      key, id: task.id, name: task.name,
      kind: task.mode === "remote-controlled" ? "Remote" : task.mode === "ui" ? "With UI" : "Headless",
      status: task.status, phase: phase(task.status), slurm: task.slurm_job_id,
      project: project(task.project_id), progress: task.progress,
    });
  }
  for (const worker of catalog?.workers ?? []) {
    const key = "task:" + worker.id;
    jobs.set(key, {
      key, id: worker.id, name: worker.name, kind: "Remote", status: worker.status, phase: phase(worker.status),
      slurm: jobs.get(key)?.slurm ?? null, project: project(worker.project_id),
    });
  }
  for (const record of catalog?.activity ?? []) {
    const kind = record.mode === "remote" ? "WebUI" : record.mode === "remote-controlled" ? "Remote" : "Headless";
    const key = (kind === "WebUI" ? "session:" : "task:") + record.id;
    const existing = jobs.get(key);
    jobs.set(key, {
      key, kind, id: record.id, name: existing?.name ?? record.name, record,
      slurm: record.slurm_job_id, status: record.status, project: project(record.project_id),
      phase: record.next_retry_at && record.status === "ERROR" ? "Queued" : phase(record.status),
      resources: existing?.resources ?? [
        "PCSS", record.partition, record.partition === "proxima" ? "H100 GPU" : "CPU", record.time_limit,
      ].filter(Boolean).join(" · "),
      progress: existing?.progress,
    });
  }
  const created = (job: Workload) => Date.parse(job.record?.created_at ?? "") || 0;
  const all = [...jobs.values()].sort((a, b) => created(b) - created(a) || b.id - a.id);
  const recent = all.filter(job => job.phase === "Ended");
  return {
    active: all.filter(job => job.phase !== "Ended"),
    recent: recent.filter(job => job.kind === "Remote" || job.kind === "WebUI"),
    recentTasks: recent.filter(job => job.kind === "Headless" || job.kind === "With UI"),
    history: recent,
  };
}

import type {
  MicroLabQueueReply,
  MicroLabWorkspaceResource,
  MicroLabWorkspaceSession,
  MicroLabWorkspaceTask,
} from "@/kernel/api/apiTypes";

export type Catalog = Extract<MicroLabQueueReply, { operation: "catalog" }>;
export type ActivityRecord = import("@/kernel/api/apiTypes").MicroLabCatalogActivity;
export type Phase =
  | "Queued"
  | "Starting"
  | "Running"
  | "Finishing"
  | "Paused"
  | "Other"
  | "Ended";

export type WorkloadKind = "Remote" | "WebUI" | "Headless" | "With UI";
export type WorkloadSortColumn =
  | "updated"
  | "name"
  | "kind"
  | "project"
  | "resources"
  | "status"
  | "id";
export type SortDirection = "asc" | "desc";

export type Workload = {
  key: string;
  sourceKind: "session" | "task";
  id: number;
  name: string;
  project: string;
  projectId: number | null;
  kind: WorkloadKind;
  slurm: string | null;
  phase: Phase;
  status: string;
  progress?: number | null;
  resources?: string;
  partition: string | null;
  numCpus: number | null;
  numGpus: number | null;
  memoryGb: number | null;
  timeLimit: string | null;
  createdAtMs: number | null;
  startedAtMs: number | null;
  endedAtMs: number | null;
  updatedAtMs: number;
  exitCode: number | null;
  stateReason: string | null;
  errorSummary: string | null;
  errorDetails: string | null;
  scriptPath: string | null;
  accessUrl: string | null;
  isFailure: boolean;
  isCompleted: boolean;
  isTerminal: boolean;
  record?: ActivityRecord;
};

export interface ActivitySummary {
  readonly activeCount: number;
  readonly runningCount: number;
  readonly queuedCount: number;
  readonly failedHistoryCount: number;
  readonly totalGpus: number;
  readonly totalCpus: number;
}

const FAILURE_SET = new Set([
  "FAILED",
  "ERROR",
  "TIMEOUT",
  "OUT_OF_MEMORY",
  "NODE_FAIL",
  "BOOT_FAIL",
  "PREEMPTED",
]);

const naturalCollator = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});

function normalize(text: string) {
  return text
    .toLowerCase()
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replaceAll("ł", "l");
}

export function matches(text: string, search: string) {
  const trimmed = search.trim();
  if (!trimmed) return true;
  const name = normalize(text);
  return normalize(trimmed)
    .split(/\s+/)
    .every((word) => name.includes(word));
}

export function phaseFromStatus(status: string): Phase {
  switch (status.toUpperCase()) {
    case "SUBMITTING":
    case "CREATED":
    case "PENDING":
    case "DISPATCHING":
    case "WAITING":
    case "SUBMITTED":
    case "QUEUED":
      return "Queued";
    case "CONFIGURING":
    case "ASSIGNED":
    case "PROVISIONING":
    case "STARTING":
      return "Starting";
    case "RUNNING":
    case "READY":
      return "Running";
    case "COMPLETING":
      return "Finishing";
    case "FROZEN":
    case "SUSPENDED":
      return "Paused";
    case "COMPLETED":
    case "CANCELLED":
    case "FAILED":
    case "ERROR":
    case "TIMEOUT":
    case "OUT_OF_MEMORY":
    case "NODE_FAIL":
    case "BOOT_FAIL":
    case "PREEMPTED":
    case "DEADLINE":
    case "REVOKED":
      return "Ended";
    default:
      return "Other";
  }
}

function formatResources(
  partition: string | null | undefined,
  numCpus: number | null | undefined,
  numGpus: number | null | undefined,
  memoryGb: number | null | undefined,
  timeLimit: string | null | undefined,
): string | undefined {
  const parts = [
    partition || null,
    numCpus ? `${numCpus} CPU` : null,
    numGpus ? `${numGpus} GPU` : null,
    memoryGb ? `${memoryGb} GB` : null,
    timeLimit || null,
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : undefined;
}

function mapSession(
  job: MicroLabWorkspaceSession,
  resolveProject: (id: number | null) => string,
): Workload {
  const key = `session:${job.id}`;
  const upper = job.status.toUpperCase();
  const itemPhase = phaseFromStatus(job.status);
  const createdAtMs = job.created_at_ms ?? null;
  const startedAtMs = job.started_at_ms ?? null;
  const endedAtMs = job.ended_at_ms ?? null;
  return {
    key,
    sourceKind: "session",
    id: job.id,
    name: job.name,
    kind: "WebUI",
    status: job.status,
    phase: itemPhase,
    projectId: job.project_id,
    project: job.project_name || resolveProject(job.project_id),
    slurm: job.slurm_job_id,
    resources: formatResources(
      job.partition,
      job.num_cpus,
      job.num_gpus,
      job.memory_gb,
      job.time_limit,
    ),
    partition: job.partition ?? null,
    numCpus: job.num_cpus ?? null,
    numGpus: job.num_gpus ?? null,
    memoryGb: job.memory_gb ?? null,
    timeLimit: job.time_limit ?? null,
    createdAtMs,
    startedAtMs,
    endedAtMs,
    updatedAtMs: endedAtMs ?? startedAtMs ?? createdAtMs ?? 0,
    exitCode: null,
    stateReason: job.state_reason ?? null,
    errorSummary: job.error_summary ?? null,
    errorDetails: null,
    scriptPath: null,
    accessUrl: job.access_url ?? null,
    isFailure: FAILURE_SET.has(upper),
    isCompleted: upper === "COMPLETED",
    isTerminal: itemPhase === "Ended",
  };
}

function mapTask(
  task: MicroLabWorkspaceTask,
  resolveProject: (id: number | null) => string,
): Workload {
  const key = `task:${task.id}`;
  const upper = task.status.toUpperCase();
  const itemPhase = phaseFromStatus(task.status);
  const createdAtMs = task.created_at_ms ?? null;
  const startedAtMs = task.started_at_ms ?? null;
  const endedAtMs = task.ended_at_ms ?? null;
  return {
    key,
    sourceKind: "task",
    id: task.id,
    name: task.name,
    kind:
      task.mode === "remote-controlled"
        ? "Remote"
        : task.mode === "ui"
          ? "With UI"
          : "Headless",
    status: task.status,
    phase: itemPhase,
    slurm: task.slurm_job_id,
    projectId: task.project_id,
    project: resolveProject(task.project_id),
    progress: task.progress,
    resources: formatResources(
      task.partition,
      task.num_cpus,
      task.partition === "proxima" ? 1 : null,
      task.memory_gb,
      task.time_limit,
    ),
    partition: task.partition ?? null,
    numCpus: task.num_cpus ?? null,
    numGpus: task.partition === "proxima" ? 1 : null,
    memoryGb: task.memory_gb ?? null,
    timeLimit: task.time_limit ?? null,
    createdAtMs,
    startedAtMs,
    endedAtMs,
    updatedAtMs: endedAtMs ?? startedAtMs ?? createdAtMs ?? 0,
    exitCode: task.exit_code ?? null,
    stateReason: task.state_reason ?? null,
    errorSummary: task.error_summary ?? null,
    errorDetails: task.error_details ?? null,
    scriptPath: task.script_path ?? null,
    accessUrl: null,
    isFailure: FAILURE_SET.has(upper),
    isCompleted: upper === "COMPLETED",
    isTerminal: itemPhase === "Ended",
  };
}

// A Remote worker also appears in /tasks. Container IDs live in a separate namespace.
export function activity(workspace: MicroLabWorkspaceResource | undefined, catalog: Catalog | null) {
  const projects = new Map(catalog?.projects.map((item) => [item.id, item.name]));
  for (const job of workspace?.history_sessions ?? []) {
    if (job.project_id && job.project_name) projects.set(job.project_id, job.project_name);
  }
  for (const job of workspace?.sessions ?? []) {
    if (job.project_id && job.project_name) projects.set(job.project_id, job.project_name);
  }
  const resolveProject = (id: number | null) =>
    id ? (projects.get(id) ?? `Project #${id}`) : "No project";

  const jobs = new Map<string, Workload>();

  for (const job of workspace?.history_sessions ?? []) {
    const mapped = mapSession(job, resolveProject);
    jobs.set(mapped.key, mapped);
  }
  for (const job of workspace?.sessions ?? []) {
    const mapped = mapSession(job, resolveProject);
    jobs.set(mapped.key, mapped);
  }
  for (const task of workspace?.history_tasks ?? []) {
    const mapped = mapTask(task, resolveProject);
    jobs.set(mapped.key, mapped);
  }
  for (const task of workspace?.tasks ?? []) {
    const mapped = mapTask(task, resolveProject);
    jobs.set(mapped.key, mapped);
  }
  for (const worker of catalog?.workers ?? []) {
    const key = `task:${worker.id}`;
    const existing = jobs.get(key);
    const upper = worker.status.toUpperCase();
    const itemPhase = phaseFromStatus(worker.status);
    jobs.set(key, {
      key,
      sourceKind: "task",
      id: worker.id,
      name: worker.name,
      kind: "Remote",
      status: worker.status,
      phase: itemPhase,
      slurm: existing?.slurm ?? null,
      projectId: worker.project_id,
      project: resolveProject(worker.project_id),
      progress: existing?.progress,
      resources: existing?.resources,
      partition: existing?.partition ?? null,
      numCpus: existing?.numCpus ?? null,
      numGpus: existing?.numGpus ?? null,
      memoryGb: existing?.memoryGb ?? null,
      timeLimit: existing?.timeLimit ?? null,
      createdAtMs: existing?.createdAtMs ?? null,
      startedAtMs: existing?.startedAtMs ?? null,
      endedAtMs: existing?.endedAtMs ?? null,
      updatedAtMs: existing?.updatedAtMs ?? 0,
      exitCode: existing?.exitCode ?? null,
      stateReason: existing?.stateReason ?? null,
      errorSummary: existing?.errorSummary ?? null,
      errorDetails: existing?.errorDetails ?? null,
      scriptPath: existing?.scriptPath ?? null,
      accessUrl: existing?.accessUrl ?? null,
      isFailure: FAILURE_SET.has(upper),
      isCompleted: upper === "COMPLETED",
      isTerminal: itemPhase === "Ended",
    });
  }
  const parseDateMs = (iso: string | null | undefined): number | null => {
    if (!iso) return null;
    const ms = Date.parse(iso);
    return Number.isFinite(ms) ? ms : null;
  };
  for (const record of catalog?.activity ?? []) {
    const kind: WorkloadKind =
      record.mode === "remote"
        ? "WebUI"
        : record.mode === "remote-controlled"
          ? "Remote"
          : "Headless";
    const sourceKind: "session" | "task" = kind === "WebUI" ? "session" : "task";
    const key = `${sourceKind}:${record.id}`;
    const existing = jobs.get(key);
    const upper = record.status.toUpperCase();
    const itemPhase: Phase =
      record.next_retry_at && upper === "ERROR" ? "Queued" : phaseFromStatus(record.status);
    const createdAtMs = existing?.createdAtMs ?? parseDateMs(record.created_at) ?? parseDateMs(record.submitted_at);
    const startedAtMs = existing?.startedAtMs ?? parseDateMs(record.started_at);
    const endedAtMs = existing?.endedAtMs ?? parseDateMs(record.finished_at);
    const numGpus = existing?.numGpus ?? (record.partition === "proxima" ? 1 : null);
    jobs.set(key, {
      key,
      sourceKind,
      id: record.id,
      name: existing?.name ?? record.name,
      kind,
      status: record.status,
      phase: itemPhase,
      slurm: record.slurm_job_id ?? existing?.slurm ?? null,
      projectId: record.project_id,
      project: resolveProject(record.project_id),
      progress: existing?.progress,
      resources:
        existing?.resources ??
        [
          "PCSS",
          record.partition,
          record.partition === "proxima" ? "H100 GPU" : "CPU",
          record.time_limit,
        ]
          .filter(Boolean)
          .join(" · "),
      partition: record.partition || existing?.partition || null,
      numCpus: existing?.numCpus ?? null,
      numGpus,
      memoryGb: existing?.memoryGb ?? null,
      timeLimit: record.time_limit || existing?.timeLimit || null,
      createdAtMs,
      startedAtMs,
      endedAtMs,
      updatedAtMs: endedAtMs ?? startedAtMs ?? createdAtMs ?? existing?.updatedAtMs ?? 0,
      exitCode: record.exit_code ?? existing?.exitCode ?? null,
      stateReason: existing?.stateReason ?? record.error_code ?? null,
      errorSummary:
        existing?.errorSummary ??
        (record.error_code ? record.error_code.replaceAll("_", " ") : null),
      errorDetails: existing?.errorDetails ?? null,
      scriptPath: existing?.scriptPath ?? null,
      accessUrl: existing?.accessUrl ?? null,
      isFailure: itemPhase === "Ended" && FAILURE_SET.has(upper),
      isCompleted: upper === "COMPLETED",
      isTerminal: itemPhase === "Ended",
      record,
    });
  }

  const created = (job: Workload) => Date.parse(job.record?.created_at ?? "") || job.createdAtMs || 0;
  const all = [...jobs.values()].sort((a, b) => created(b) - created(a) || b.id - a.id);
  const active = all.filter((job) => job.phase !== "Ended");
  const history = all.filter((job) => job.phase === "Ended");
  const recent = history.filter((job) => job.kind === "Remote" || job.kind === "WebUI");
  const recentTasks = history.filter((job) => job.kind === "Headless" || job.kind === "With UI");

  let runningCount = 0;
  let queuedCount = 0;
  let totalGpus = 0;
  let totalCpus = 0;
  for (const row of active) {
    if (row.phase === "Running" || row.phase === "Finishing") {
      runningCount++;
    } else if (row.phase === "Queued" || row.phase === "Starting") {
      queuedCount++;
    }
    totalGpus += row.numGpus ?? 0;
    totalCpus += row.numCpus ?? 0;
  }

  const summary: ActivitySummary = {
    activeCount: active.length,
    runningCount,
    queuedCount,
    failedHistoryCount: history.filter((row) => row.isFailure).length,
    totalGpus,
    totalCpus,
  };

  return {
    all,
    active,
    history,
    recent,
    recentTasks,
    summary,
  };
}

function statusSeverityRank(row: Workload): number {
  if (row.isFailure) return 6;
  switch (row.phase) {
    case "Running":
      return 5;
    case "Finishing":
      return 4;
    case "Starting":
      return 3;
    case "Queued":
      return 2;
    case "Paused":
    case "Other":
      return 1;
    case "Ended":
      return row.isCompleted ? 0 : -1;
  }
}

function resourceWeight(row: Workload): number {
  return (row.numGpus ?? 0) * 10_000 + (row.numCpus ?? 0) * 100 + (row.memoryGb ?? 0);
}

export function sortWorkloads(
  rows: readonly Workload[],
  column: WorkloadSortColumn,
  direction: SortDirection,
): Workload[] {
  const factor = direction === "asc" ? 1 : -1;
  return [...rows].sort((a, b) => {
    let diff = 0;
    switch (column) {
      case "id":
        diff = a.id - b.id;
        break;
      case "updated": {
        const aScore = a.updatedAtMs > 0 ? a.updatedAtMs : a.id;
        const bScore = b.updatedAtMs > 0 ? b.updatedAtMs : b.id;
        diff = aScore - bScore;
        break;
      }
      case "name":
        diff = naturalCollator.compare(a.name, b.name);
        break;
      case "kind":
        diff = naturalCollator.compare(a.kind, b.kind);
        break;
      case "project":
        diff = naturalCollator.compare(a.project, b.project);
        break;
      case "resources": {
        diff = resourceWeight(a) - resourceWeight(b);
        if (diff === 0) {
          diff = naturalCollator.compare(a.resources ?? "", b.resources ?? "");
        }
        break;
      }
      case "status": {
        diff = statusSeverityRank(a) - statusSeverityRank(b);
        if (diff === 0) {
          diff = naturalCollator.compare(a.status, b.status);
        }
        break;
      }
    }
    if (diff !== 0) return diff * factor;
    return b.id - a.id;
  });
}

export function formatDurationMs(durationMs: number | null | undefined): string {
  if (durationMs == null || !Number.isFinite(durationMs) || durationMs < 0) return "—";
  const totalSeconds = Math.floor(durationMs / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  if (hours > 0) return `${hours}h ${String(minutes).padStart(2, "0")}m`;
  if (minutes > 0) return `${minutes}m ${String(seconds).padStart(2, "0")}s`;
  return `${seconds}s`;
}

export function formatRelativeAge(timestampMs: number | null | undefined, nowMs = Date.now()): string {
  if (!timestampMs || !Number.isFinite(timestampMs)) return "";
  const deltaSeconds = Math.max(0, Math.floor((nowMs - timestampMs) / 1000));
  if (deltaSeconds < 5) return "just now";
  if (deltaSeconds < 60) return `${deltaSeconds}s ago`;
  const minutes = Math.floor(deltaSeconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  return `${days}d ago`;
}

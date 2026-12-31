import type {
  MicroLabCommand,
  MicroLabQueueReply,
  MicroLabTaskDetailsReply,
} from "../api/apiTypes";
import type { RemoteTab } from "./microLabResume";
import { remoteBackends } from "../remote/remoteBackends";
import { copyFile, resolveCopyFolder } from "./microLabCopy";
import { checkedSolve, type CpuMpiSolveCommand } from "./microLabCpuMpiSolve";
export { parseCpuMpiBox, type CpuMpiBox, type CpuMpiSolveCommand, type CpuMpiSolveReply } from "./microLabCpuMpiSolve";
import type { MicroLabClient } from "./useMicroLabSession";

export type CpuMpiCommand = Extract<MicroLabCommand, {
  operation: "reserve_cpu_mpi" | "release_cpu_mpi" | "status_cpu_mpi";
}>;
export type CpuMpiSpec = Extract<CpuMpiCommand, { operation: "reserve_cpu_mpi" }>["spec"];
export type Enqueue = Extract<MicroLabCommand, { operation: "enqueue" }>;
type Catalog = Extract<MicroLabQueueReply, { operation: "catalog" }>;
type SessionTab = { slurmJobId: string; sessionId: string | null; tabId?: string };

export interface SyncedTaskSummary {
  readonly folderName: string;
  readonly files: readonly string[];
  readonly active: boolean;
  readonly verified: boolean;
  readonly error?: string;
}

export type MicroLabQueueEvent =
  | {
      readonly kind: "remote-ready";
      readonly taskId: number;
      readonly workerName: string;
      readonly connectionId: string;
    }
  | {
      readonly kind: "sync-completed";
      readonly taskId: number;
      readonly folderName: string;
      readonly fileCount: number;
    };

export type MicroLabQueueSnapshot = {
  joining: readonly number[];
  joined: readonly number[];
  joinError: { jobId: number; message: string } | null;
  catalog: Catalog | null;
  pending: boolean;
  waiting: readonly number[];
  lastRemoteId?: number;
  status: string | null;
  copying: string | null;
  paused: boolean;
  activeConnections: Readonly<Record<number, string>>;
  transfers: Readonly<Record<number, SyncedTaskSummary>>;
  detailsByTaskId: Readonly<Record<number, MicroLabTaskDetailsReply>>;
  detailsLoadingId: number | null;
};

type Transfer = {
  folder: FileSystemDirectoryHandle;
  copied: Map<string, string>;
  controller: AbortController;
  busy?: boolean;
  terminal?: boolean;
};

function isTerminalTask(status: string) {
  return [
    "COMPLETED", "CANCELLED", "FAILED", "ERROR", "TIMEOUT", "OUT_OF_MEMORY",
    "NODE_FAIL", "BOOT_FAIL", "PREEMPTED", "DEADLINE", "REVOKED",
  ].includes(status.toUpperCase());
}

const unavailable = "MicroLab queue unavailable. Refresh to try again.";
const initial: MicroLabQueueSnapshot = {
  joined: [],
  joining: [],
  joinError: null,
  waiting: [],
  catalog: null,
  pending: false,
  status: null,
  copying: null,
  paused: false,
  activeConnections: {},
  transfers: {},
  detailsByTaskId: {},
  detailsLoadingId: null,
};

function isAbortError(error: unknown): boolean {
  return Boolean(
    error &&
      typeof error === "object" &&
      "name" in error &&
      (error as { name?: unknown }).name === "AbortError",
  );
}

// Lives with the authenticated local API, independently of the visible tab.
export class MicroLabQueue {
  #state = initial;
  #waiting = new Set<number>();
  #tabs = new Map<number, string | null>();
  #restored = new Set<number>();
  #unsubscribe?: () => void;
  #active = new Map<number, string>();
  // WebUI job IDs and queue task IDs are independent sequences.
  #sessions = new Map<number, SessionTab>();
  #joining = new Set<number>();
  #transfers = new Map<number, Transfer>();
  #transferHistory = new Map<number, SyncedTaskSummary>();
  #details = new Map<number, MicroLabTaskDetailsReply>();
  #timer?: ReturnType<typeof setTimeout>;
  #listeners = new Set<() => void>();
  #running = false;
  #paused = false;
  #closed = false;
  #handle: string;
  #controller = new AbortController();

  constructor(
    private client: MicroLabClient,
    handle: string,
    private remember?: (tabs: RemoteTab[]) => void | Promise<void>,
    private onRequestError?: (error: unknown) => void,
    private onEvent?: (event: MicroLabQueueEvent) => void,
  ) {
    this.#handle = handle;
    this.#unsubscribe = remoteBackends.subscribe(this.#onTabsChanged);
  }

  #save() {
    return this.remember?.([
      ...Array.from(this.#tabs, ([taskId, sessionId]) => ({ taskId, sessionId })),
      ...Array.from(this.#sessions, ([jobId, { slurmJobId, sessionId }]) => ({ jobId, slurmJobId, sessionId })),
    ]);
  }

  #serializeActive(): Readonly<Record<number, string>> {
    const out: Record<number, string> = {};
    for (const [taskId, connId] of this.#active) {
      out[taskId] = connId;
    }
    return out;
  }

  #serializeTransfers(): Readonly<Record<number, SyncedTaskSummary>> {
    const out: Record<number, SyncedTaskSummary> = {};
    for (const [taskId, summary] of this.#transferHistory) {
      out[taskId] = summary;
    }
    for (const [taskId, transfer] of this.#transfers) {
      const prior = out[taskId];
      out[taskId] = {
        folderName: transfer.folder.name,
        files: [...transfer.copied.keys()],
        active: true,
        verified: Boolean(prior?.verified && transfer.copied.size > 0 && !transfer.busy),
        error: prior?.error,
      };
    }
    return out;
  }

  #serializeDetails(): Readonly<Record<number, MicroLabTaskDetailsReply>> {
    const out: Record<number, MicroLabTaskDetailsReply> = {};
    for (const [taskId, detail] of this.#details) {
      out[taskId] = detail;
    }
    return out;
  }

  #onTabsChanged = () => {
    if (this.#closed || !(this.#active.size || this.#sessions.size)) return;
    const { connections } = remoteBackends.getSnapshot();
    const byId = new Map(connections.map((tab) => [tab.id, tab]));
    let changed = false;
    for (const [taskId, id] of this.#active) {
      const tab = byId.get(id);
      if (!tab) {
        this.#active.delete(taskId);
        this.#waiting.delete(taskId);
        this.#tabs.delete(taskId);
        changed = true;
      } else if (this.#tabs.get(taskId) !== (tab.activeSessionId ?? null)) {
        this.#tabs.set(taskId, tab.activeSessionId ?? null);
        changed = true;
      }
    }
    for (const [jobId, entry] of this.#sessions) {
      if (!entry.tabId) continue;
      const tab = byId.get(entry.tabId);
      if (!tab) {
        this.#sessions.delete(jobId);
        changed = true;
      } else if (entry.sessionId !== (tab.activeSessionId ?? null)) {
        entry.sessionId = tab.activeSessionId ?? null;
        changed = true;
      }
    }
    if (changed) {
      this.#patch({});
      void this.#save();
    }
  };

  setPaused = (paused: boolean) => {
    if (this.#closed || this.#paused === paused) return;
    this.#paused = paused;
    if (paused) {
      clearTimeout(this.#timer);
      this.#timer = undefined;
      this.#patch({ paused: true });
    } else {
      this.#patch({ paused: false });
      if (this.#waiting.size || this.#transfers.size || this.#active.size || this.#sessions.size) {
        void this.refresh();
      }
    }
  };

  restore(tabs: RemoteTab[]) {
    if (this.#closed || !tabs.length) return;
    for (const tab of tabs) {
      if ("jobId" in tab) {
        this.#sessions.set(tab.jobId, { slurmJobId: tab.slurmJobId, sessionId: tab.sessionId });
        continue;
      }
      const { taskId, sessionId } = tab;
      this.#tabs.set(taskId, sessionId);
      this.#waiting.add(taskId);
      this.#restored.add(taskId);
    }
    this.#patch({ status: "Reconnecting to Remote…" });
    void this.refresh();
  }

  subscribe = (listener: () => void) => {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  };
  snapshot = () => this.#state;
  #patch(changes: Partial<MicroLabQueueSnapshot>) {
    if (this.#closed) return;
    this.#state = {
      ...this.#state,
      ...changes,
      paused: this.#paused,
      waiting: [...this.#waiting],
      joining: [...this.#joining],
      joined: [...this.#sessions].filter(([, entry]) => entry.tabId).map(([id]) => id),
      activeConnections: this.#serializeActive(),
      transfers: this.#serializeTransfers(),
      detailsByTaskId: this.#serializeDetails(),
    };
    for (const listener of this.#listeners) listener();
  }
  async #command(command: MicroLabCommand, extraSignal?: AbortSignal): Promise<MicroLabQueueReply> {
    const signal =
      extraSignal && typeof AbortSignal.any === "function"
        ? AbortSignal.any([this.#controller.signal, extraSignal])
        : this.#controller.signal;
    const reply = await this.client.queue(this.#handle, command, signal).catch((error: unknown) => {
      if (!this.#closed && !isAbortError(error)) this.onRequestError?.(error);
      throw error;
    });
    signal.throwIfAborted();
    if (
      reply &&
      typeof reply === "object" &&
      !("operation" in reply && (reply as { operation?: unknown }).operation !== undefined) &&
      (command.operation === "cancel" ||
        command.operation === "cancel_job" ||
        command.operation === "details")
    ) {
      return { ...(reply as Record<string, unknown>), operation: command.operation } as MicroLabQueueReply;
    }
    if (reply?.operation !== command.operation) throw new Error("Incorrect MicroLab reply");
    return reply;
  }
  async planCpuMpi(spec: CpuMpiSpec, signal: AbortSignal) {
    const reply = await this.#command({ operation: "plan_cpu_mpi", ...spec }, signal);
    if (reply.operation !== "plan_cpu_mpi") throw new Error("Missing CPU MPI plan");
    return reply;
  }

  async cpuMpiReservation(command: CpuMpiCommand, signal?: AbortSignal) {
    const reply = await this.#command(command, signal);
    if (!("reservations" in reply) || reply.request_id !== command.request_id)
      throw new Error("Incorrect CPU MPI reservation");
    return reply;
  }

  async cpuMpiSolve(command: CpuMpiSolveCommand, signal?: AbortSignal) {
    return checkedSolve(command, await this.#command(command, signal));
  }

  async readLog(target: "session" | "task", id: number, slurm: string | null) {
    const reply = await this.#command({ operation: "log", target, id, slurm_job_id: slurm });
    if (reply.operation !== "log" || reply.target !== target || reply.id !== id || reply.slurm_job_id !== slurm)
      throw new Error("Log identity changed");
    return reply;
  }

  async join({ jobId, slurmJobId, name }: { jobId: number; slurmJobId: string; name: string }) {
    if (this.#closed || this.#joining.has(jobId)) return;
    const entry = this.#sessions.get(jobId);
    if (entry && entry.slurmJobId !== slurmJobId) return;
    if (entry?.tabId) {
      remoteBackends.closeDialog();
      remoteBackends.activate(entry.tabId);
      return;
    }
    this.#joining.add(jobId);
    this.#patch({ joinError: null });
    try {
      const result = await this.#command({ operation: "connect_session", job_id: jobId, slurm_job_id: slurmJobId });
      if (result.operation !== "connect_session" || !result.token || result.slurm_job_id !== slurmJobId)
        throw new Error("Session allocation changed");
      if (this.#closed || (entry && !this.#sessions.has(jobId))) return;
      const sessionId = entry?.sessionId ?? null;
      const tab = remoteBackends.connect({
        kind: "microlab", microLabWorker: true, useCredentials: false,
        label: "Remote · " + name, baseUrl: result.base_url, authToken: result.token,
        activeSessionId: sessionId,
      });
      this.#sessions.set(jobId, { slurmJobId, tabId: tab.id, sessionId });
      this.#patch({ status: null });
      await this.#save();
      if (!this.#closed && !this.#running && !this.#timer)
        this.#timer = setTimeout(() => void this.refresh(), 30000);
    } catch {
      const message = 'Could not connect to WebUI #' + jobId + '. Check access and session status, then try again.';
      this.#patch({ joinError: { jobId, message }, status: null });
    } finally {
      this.#joining.delete(jobId);
      this.#patch({});
    }
  }

  enqueue = async (command: Enqueue, folder: FileSystemDirectoryHandle | null) => {
    if (this.#state.pending || this.#closed) return false;
    this.#patch({ pending: true, status: null });
    try {
      const result = await this.#command(command);
      if (
        result.operation !== "enqueue" ||
        result.ids.length !== (command.scripts.length || 1) ||
        result.ids.some((id) => !Number.isSafeInteger(id) || id < 1)
      )
        throw new Error("Invalid task count");
      if (command.mode === "remote-controlled") {
        this.#patch({ lastRemoteId: result.ids[0]! });
        await this.attach(result.ids[0]!, folder);
      } else {
        if (folder && result.ids.length === 1) {
          this.attach(result.ids[0]!, folder, { copyOnly: true });
        }
        this.#patch({
          status: `Queued ${result.ids.length} ${result.ids.length === 1 ? "task" : "independent tasks"}. MicroLab IDs: ${result.ids.slice(0, 4).join(", ")}${result.ids.length > 4 ? "…" : ""}`,
        });
      }
      return true;
    } catch {
      this.#patch({
        status:
          "Submission not confirmed. Check the queue, project scratch, script paths and quotas. Retry unchanged to reuse the request ID.",
      });
      return false;
    } finally {
      this.#patch({ pending: false });
    }
  };

  cancelTask = async (taskId: number): Promise<boolean> => {
    if (this.#closed) return false;
    try {
      await this.#command({ operation: "cancel", task_id: taskId });
      this.#waiting.delete(taskId);
      const tab = this.#active.get(taskId);
      this.#active.delete(taskId);
      if (this.#tabs.delete(taskId)) void this.#save();
      if (tab) remoteBackends.remove(tab);
      this.#patch({ status: `Cancellation requested for task #${taskId}.` });
      void this.refresh();
      return true;
    } catch {
      this.#patch({ status: `Could not cancel task #${taskId}. Refresh and check its state.` });
      return false;
    }
  };

  cancelJob = async (jobId: number): Promise<boolean> => {
    if (this.#closed) return false;
    try {
      await this.#command({ operation: "cancel_job", job_id: jobId });
      this.#patch({ status: `Cancellation requested for session #${jobId}.` });
      void this.refresh();
      return true;
    } catch {
      this.#patch({ status: `Could not cancel session #${jobId}. Refresh and check its state.` });
      return false;
    }
  };

  fetchTaskDetails = async (
    taskId: number,
    signal?: AbortSignal,
  ): Promise<MicroLabTaskDetailsReply | null> => {
    if (this.#closed) return null;
    // A retried task can keep its ID while its allocation and outcome change.
    this.#details.delete(taskId);
    this.#patch({ detailsLoadingId: taskId });
    try {
      const reply = await this.#command({ operation: "details", task_id: taskId }, signal);
      signal?.throwIfAborted();
      if (reply.operation !== "details" || reply.task_id !== taskId) {
        this.#patch({ detailsLoadingId: null });
        return null;
      }
      this.#details.set(taskId, reply);
      this.#patch({ detailsLoadingId: null });
      return reply;
    } catch (error) {
      if (!isAbortError(error)) {
        this.#patch({ detailsLoadingId: null });
      }
      return null;
    }
  };

  attach = (
    taskId: number,
    folder: FileSystemDirectoryHandle | null,
    options?: { copyOnly: true; terminal?: boolean },
  ) => {
    if (this.#closed) return;
    const onlyCopy = options?.copyOnly;
    if (folder) {
      this.#transfers.get(taskId)?.controller.abort();
      this.#transfers.set(taskId, {
        folder, copied: new Map(), controller: new AbortController(), terminal: options?.terminal,
      });
      this.#patch({ copying: `Checking #${taskId} for completed results → ${folder.name}` });
    }
    const existingConn = !onlyCopy ? this.#active.get(taskId) : undefined;
    if (existingConn && remoteBackends.getSnapshot().connections.some((c) => c.id === existingConn)) {
      if (folder) void this.refresh();
      remoteBackends.closeDialog();
      remoteBackends.activate(existingConn);
      return;
    }
    let saved: Promise<void> | void = undefined;
    if (!onlyCopy) {
      this.#waiting.add(taskId);
      if (!this.#tabs.has(taskId)) {
        this.#tabs.set(taskId, null);
        saved = this.#save();
      }
      this.#patch({ status: `Queued Remote #${taskId}. The tab will open when the worker is ready.` });
    }
    void this.refresh();
    return saved;
  };

  async #connect(worker: Catalog["workers"][number]) {
    const prior = this.#active.get(worker.id);
    if (prior && remoteBackends.getSnapshot().connections.some((c) => c.id === prior)) {
      this.#waiting.delete(worker.id);
      this.#patch({ status: `Connected to Remote #${worker.id}.` });
      remoteBackends.closeDialog();
      remoteBackends.activate(prior);
      return;
    }
    const result = await this.#command({ operation: "connect", task_id: worker.id });
    if (result.operation !== "connect" || !result.ready || !result.token) {
      this.#patch({ status: `Remote #${worker.id} is running. Waiting for the connection…` });
      return;
    }
    const connection = remoteBackends.connect({
      kind: "microlab",
      microLabWorker: true,
      activeSessionId: this.#tabs.get(worker.id) ?? null,
      label: "Remote · " + worker.name,
      baseUrl: result.base_url,
      authToken: result.token,
      useCredentials: false,
    });
    this.#active.set(worker.id, connection.id);
    this.#waiting.delete(worker.id);
    this.#patch({ status: `Connected to Remote #${worker.id}.` });
    this.onEvent?.({
      kind: "remote-ready",
      taskId: worker.id,
      workerName: worker.name,
      connectionId: connection.id,
    });
  }

  async #resultPage(taskId: number, cursor: number, signal: AbortSignal) {
    signal.throwIfAborted();
    const result = await this.#command({ operation: "results", task_id: taskId, cursor }, signal);
    signal.throwIfAborted();
    if (
      result.operation !== "results" ||
      !Array.isArray(result.files) ||
      (result.next_cursor !== null &&
        (!Number.isSafeInteger(result.next_cursor) || result.next_cursor <= cursor))
    ) {
      throw new Error("Invalid result page");
    }
    return result;
  }

  // Inspect one page only. This never attaches a transfer or opens a worker.
  async publishedFiles(taskId: number, signal: AbortSignal) {
    const page = await this.#resultPage(taskId, 0, signal);
    return { count: page.files.length, more: page.next_cursor !== null };
  }

  async #copy(id: number, transfer: Transfer) {
    let cursor: number | null = 0;
    const { controller, folder, copied } = transfer;
    const signal = controller.signal;
    let newlyCopied = 0;
    let job: FileSystemDirectoryHandle | undefined;
    do {
      const result = await this.#resultPage(id, cursor, signal);
      for (const file of result.files) {
        if (copied.get(file.path) === file.version) continue;
        this.#patch({ copying: `Copying #${id} · ${file.path} → ${folder.name}` });
        job ??= await resolveCopyFolder(folder, id);
        await copyFile(
          job,
          id,
          file,
          (request) => this.client.chunk(this.#handle, request, signal),
          signal,
        );
        copied.set(file.path, file.version);
        newlyCopied++;
      }
      cursor = result.next_cursor;
    } while (cursor !== null);
    this.#transferHistory.set(id, {
      folderName: folder.name,
      files: [...copied.keys()],
      active: false,
      verified: copied.size > 0,
    });
    this.#patch({
      copying: copied.size
        ? `Workload #${id} · ${copied.size} files verified in ${folder.name}.`
        : `No published files for #${id}.`,
    });
    if (newlyCopied > 0) {
      this.onEvent?.({
        kind: "sync-completed",
        taskId: id,
        folderName: folder.name,
        fileCount: copied.size,
      });
    }
  }
  // A large download must not delay connections to other workers.
  async #syncResults(id: number, transfer: Transfer, terminal: boolean) {
    if (transfer.busy) return;
    transfer.busy = true;
    try {
      await this.#copy(id, transfer);
      if (terminal && this.#transfers.get(id) === transfer) {
        this.#transfers.delete(id);
        this.#patch({});
      }
    } catch {
      if (!transfer.controller.signal.aborted) {
        this.#transferHistory.set(id, {
          folderName: transfer.folder.name,
          files: [...transfer.copied.keys()],
          active: true,
          verified: false,
          error: "Copy paused. Retrying in the background.",
        });
        this.#patch({
          copying:
            "Copy paused. Retrying in the background. Select the same folder after signing in again, or an empty folder if a file changed.",
        });
      }
    } finally {
      transfer.busy = false;
    }
  }

  refresh = async () => {
    if (this.#closed || this.#running) return;
    clearTimeout(this.#timer);
    this.#timer = undefined;
    this.#running = true;
    try {
      const result = await this.#command({ operation: "catalog" });
      if (result.operation !== "catalog") return;
      this.#patch({
        catalog: result,
        status: this.#state.status === unavailable ? null : this.#state.status,
      });
      let tabsChanged = false;
      const connecting: Promise<void>[] = [];
      const seenWorkerIds = new Set<number>();
      const sessions = new Map(
        result.activity?.filter((row) => row.mode === "remote").map((row) => [row.id, row]),
      );
      for (const [jobId, entry] of this.#sessions) {
        const job = sessions.get(jobId);
        if (!job || job.slurm_job_id !== entry.slurmJobId || job.status !== "RUNNING") {
          this.#sessions.delete(jobId);
          if (entry.tabId) remoteBackends.remove(entry.tabId);
          this.#patch({ status: "WebUI #" + jobId + " is no longer available on this allocation." });
          tabsChanged = true;
        } else if (!entry.tabId) {
          connecting.push(this.join({ jobId, slurmJobId: entry.slurmJobId, name: job.name }));
        }
      }
      const retrying = new Set(
        result.activity
          ?.filter((row) => row.mode === "remote-controlled" && row.next_retry_at)
          .map((row) => row.id),
      );
      for (const worker of result.workers) {
        seenWorkerIds.add(worker.id);
        this.#restored.delete(worker.id);
        const terminal = !retrying.has(worker.id) && isTerminalTask(worker.status);
        if (this.#waiting.has(worker.id)) {
          if (worker.status === "RUNNING") connecting.push(this.#connect(worker));
          if (terminal) {
            this.#waiting.delete(worker.id);
            this.#patch({ status: `Remote #${worker.id} finished with status ${worker.status}.` });
          }
        }
        if (terminal) {
          const tab = this.#active.get(worker.id);
          this.#active.delete(worker.id);
          if (this.#tabs.delete(worker.id)) tabsChanged = true;
          if (tab) remoteBackends.remove(tab);
        }
        const transfer = this.#transfers.get(worker.id);
        if (!transfer || !(terminal || worker.status === "RUNNING")) continue;
        void this.#syncResults(worker.id, transfer, terminal);
      }
      for (const [taskId, transfer] of this.#transfers) {
        if (seenWorkerIds.has(taskId)) continue;
        // A history-only task need not appear in workers. Never end a scheduled retry.
        const row = result.activity?.find((item) => item.mode !== "remote" && item.id === taskId);
        const terminal = row
          ? isTerminalTask(row.status) && !row.next_retry_at
          : transfer.terminal === true;
        void this.#syncResults(taskId, transfer, terminal);
      }
      for (const taskId of this.#restored) {
        this.#waiting.delete(taskId);
        if (this.#tabs.delete(taskId)) tabsChanged = true;
        this.#patch({ status: `Remote #${taskId} is no longer available to this account.` });
      }
      this.#restored.clear();
      if (tabsChanged) this.#save();
      const connections = await Promise.allSettled(connecting);
      if (connections.some((c) => c.status === "rejected"))
        this.#patch({ status: "Could not connect to a worker. Retrying…" });
    } catch {
      this.#patch({ status: unavailable });
    } finally {
      this.#running = false;
      if (
        !this.#closed &&
        !this.#paused &&
        (this.#waiting.size || this.#transfers.size || this.#active.size || this.#sessions.size)
      ) {
        this.#timer = setTimeout(() => void this.refresh(), this.#waiting.size ? 6000 : 30000);
      }
    }
  };

  close() {
    this.#closed = true;
    this.#unsubscribe?.();
    this.#tabs.clear();
    this.#restored.clear();
    this.#controller.abort();
    this.#handle = "";
    clearTimeout(this.#timer);
    for (const { tabId } of this.#sessions.values()) if (tabId) remoteBackends.remove(tabId);
    this.#sessions.clear();
    this.#joining.clear();
    for (const id of this.#active.values()) remoteBackends.remove(id);
    for (const transfer of this.#transfers.values()) transfer.controller.abort();
    this.#active.clear();
    this.#transfers.clear();
    this.#transferHistory.clear();
    this.#details.clear();
    this.#waiting.clear();
  }
}

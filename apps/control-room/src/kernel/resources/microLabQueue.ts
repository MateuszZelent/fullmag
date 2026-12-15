import type { MicroLabCommand, MicroLabQueueReply } from "../api/apiTypes";
import type { RemoteTab } from "./microLabResume";
import { remoteBackends } from "../remote/remoteBackends";
import { copyFile } from "./microLabCopy";
import type { MicroLabClient } from "./useMicroLabSession";

export type Enqueue = Extract<MicroLabCommand, { operation: "enqueue" }>;
type Catalog = Extract<MicroLabQueueReply, { operation: "catalog" }>;
type Snapshot = {
  catalog: Catalog | null;
  pending: boolean;
  waiting: readonly number[];
  lastRemoteId?: number;
  status: string | null;
  copying: string | null;
};
type Transfer = {
  folder: FileSystemDirectoryHandle;
  copied: Map<string, string>;
  controller: AbortController;
  busy?: boolean;
};
const unavailable = "MicroLab queue unavailable. Refresh to try again.";
const initial: Snapshot = { waiting: [], catalog: null, pending: false, status: null, copying: null };

// Lives with the authenticated local API, independently of the visible tab.
export class MicroLabQueue {
  #state = initial;
  #waiting = new Set<number>();
  #tabs = new Map<number, string | null>();
  #restored = new Set<number>();
  #unsubscribe?: () => void;
  #active = new Map<number, string>();
  #transfers = new Map<number, Transfer>();
  #timer?: ReturnType<typeof setTimeout>;
  #listeners = new Set<() => void>();
  #running = false;
  #closed = false;
  #handle: string;
  #controller = new AbortController();
  constructor(
    private client: MicroLabClient,
    handle: string,
    private remember?: (tabs: RemoteTab[]) => void | Promise<void>,
    private onRequestError?: (error: unknown) => void,
  ) {
    this.#handle = handle;
    this.#unsubscribe = remoteBackends.subscribe(this.#onTabsChanged);
  }

  #save() {
    return this.remember?.(Array.from(this.#tabs, ([taskId, sessionId]) => ({ taskId, sessionId })));
  }

  #onTabsChanged = () => {
    if (this.#closed || !this.#active.size) return;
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
    if (changed) this.#save();
  };

  restore(tabs: RemoteTab[]) {
    if (this.#closed || !tabs.length) return;
    for (const { taskId, sessionId } of tabs) {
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
  #patch(changes: Partial<Snapshot>) {
    if (this.#closed) return;
    this.#state = { ...this.#state, ...changes, waiting: [...this.#waiting] };
    for (const listener of this.#listeners) listener();
  }
  async #command(command: MicroLabCommand) {
    const reply = await this.client.queue(this.#handle, command, this.#controller.signal).catch((error: unknown) => {
      if (!this.#closed) this.onRequestError?.(error);
      throw error;
    });
    this.#controller.signal.throwIfAborted();
    if (reply?.operation !== command.operation) throw new Error("Incorrect MicroLab reply");
    return reply;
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
      } else
        this.#patch({
          status: `Queued ${result.ids.length} ${result.ids.length === 1 ? "task" : "independent tasks"}. MicroLab IDs: ${result.ids.slice(0, 4).join(", ")}${result.ids.length > 4 ? "…" : ""}`,
        });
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

  attach = (taskId: number, folder: FileSystemDirectoryHandle | null, onlyCopy = false) => {
    if (this.#closed) return;
    if (folder) {
      this.#transfers.get(taskId)?.controller.abort();
      this.#transfers.set(taskId, { folder, copied: new Map(), controller: new AbortController() });
      this.#patch({ copying: `Watching #${taskId} for completed results → ${folder.name}` });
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
  }

  async #copy(id: number, transfer: Transfer) {
    let cursor: number | null = 0;
    const { controller, folder, copied } = transfer;
    const signal = controller.signal;
    do {
      const result: MicroLabQueueReply = await this.#command({ operation: "results", task_id: id, cursor });
      signal.throwIfAborted();
      if (result.operation !== "results" || (result.next_cursor !== null && result.next_cursor <= cursor))
        throw new Error("Invalid result page");
      for (const file of result.files) {
        if (copied.get(file.path) === file.version) continue;
        this.#patch({ copying: `Copying #${id} · ${file.path} → ${folder.name}` });
        await copyFile(
          folder,
          id,
          file,
          (request) => this.client.chunk(this.#handle, request, signal),
          signal,
        );
        copied.set(file.path, file.version);
      }
      cursor = result.next_cursor;
    } while (cursor !== null);
    this.#patch({
      copying: `Remote #${id} · ${copied.size} files verified in ${folder.name}. PCSS copy retained.`,
    });
  }
  // A large download must not delay connections to other workers.
  async #syncResults(id: number, transfer: Transfer, terminal: boolean) {
    if (transfer.busy) return;
    transfer.busy = true;
    try {
      await this.#copy(id, transfer);
      if (terminal && this.#transfers.get(id) === transfer) this.#transfers.delete(id);
    } catch {
      if (!transfer.controller.signal.aborted)
        this.#patch({
          copying:
            "Copy paused. Retrying in the background. Select the same folder after signing in again, or an empty folder if a file changed.",
        });
    } finally {
      transfer.busy = false;
    }
  }

  refresh = async () => {
    if (this.#closed || this.#running) return;
    clearTimeout(this.#timer);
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
      for (const worker of result.workers) {
        this.#restored.delete(worker.id);
        const terminal = [
          "COMPLETED",
          "CANCELLED",
          "FAILED",
          "ERROR",
          "TIMEOUT",
          "OUT_OF_MEMORY",
          "NODE_FAIL",
        ].includes(worker.status);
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
      if (!this.#closed && (this.#waiting.size || this.#transfers.size || this.#active.size)) {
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
    for (const id of this.#active.values()) remoteBackends.remove(id);
    for (const transfer of this.#transfers.values()) transfer.controller.abort();
    this.#active.clear();
    this.#transfers.clear();
    this.#waiting.clear();
  }
}

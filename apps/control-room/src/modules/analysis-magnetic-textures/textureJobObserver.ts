import type {
  TextureAnalysisJobAcceptedV2,
  TextureAnalysisJobStatusResourceV2,
} from "@/kernel/api/apiTypes";

type Job = TextureAnalysisJobAcceptedV2;
type Status = TextureAnalysisJobStatusResourceV2;
export type ObservedTextureJob = Job & {readonly sessionScopeKey: string | null};
const jobKey = (id: string, scope: string | null) => JSON.stringify([scope, id]);
type Listener = () => void;

interface Waiter {
  resolve: (status: Status) => void;
  reject: (error: Error) => void;
  detach: () => void;
}

/** Shares one resource subscription for each outstanding job, including batch members. */
export class TextureJobObserver {
  private readonly jobs = new Map<string, {job: ObservedTextureJob; waiters: Set<Waiter>}>();
  private readonly listeners = new Set<Listener>();
  private snapshot: readonly ObservedTextureJob[] = [];

  readonly subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  readonly getSnapshot = (): readonly ObservedTextureJob[] => this.snapshot;

  wait(job: Job, signal: AbortSignal, scope: string | null = null): Promise<Status> {
    if (signal.aborted) return Promise.reject(new Error("Texture analysis observation was cancelled."));
    const key = jobKey(job.job_id, scope);
    let entry = this.jobs.get(key);
    if (entry && entry.job.operation !== job.operation) {
      return Promise.reject(new Error("Texture job identity changed."));
    }
    const isNew = !entry;
    if (!entry) {
      entry = {job:{...job, sessionScopeKey:scope}, waiters:new Set()};
      this.jobs.set(key, entry);
    }
    const owned = entry;
    const pending = new Promise<Status>((resolve, reject) => {
      const abort = () => {
        owned.waiters.delete(waiter);
        waiter.detach();
        if (!owned.waiters.size) this.remove(key, owned);
        reject(new Error("Texture analysis observation was cancelled."));
      };
      const waiter: Waiter = {resolve, reject, detach:() => signal.removeEventListener("abort", abort)};
      owned.waiters.add(waiter);
      signal.addEventListener("abort", abort, {once:true});
    });
    if (isNew) this.emit();
    return pending;
  }

  update(jobId: string, status: Status, scope: string | null = null): void {
    const key = jobKey(jobId, scope);
    const entry = this.jobs.get(key);
    if (!entry) return;
    if (status.job_id !== jobId || status.operation !== entry.job.operation) {
      this.fail(jobId, new Error("Texture job identity changed."), scope);
      return;
    }
    if (status.status === "queued" || status.status === "running") return;
    if (status.status !== "completed" || !status.result_id) {
      this.fail(jobId, new Error(status.error_message ?? `Analysis ${status.status} without a result.`), scope);
      return;
    }
    this.remove(key, entry);
    for (const waiter of entry.waiters) {
      waiter.detach();
      waiter.resolve(status);
    }
  }

  fail(jobId: string, error: Error, scope: string | null = null): void {
    const key = jobKey(jobId, scope);
    const entry = this.jobs.get(key);
    if (!entry) return;
    this.remove(key, entry);
    for (const waiter of entry.waiters) {
      waiter.detach();
      waiter.reject(error);
    }
  }

  private remove(key: string, entry: {job:ObservedTextureJob; waiters:Set<Waiter>}): void {
    if (this.jobs.get(key) !== entry) return;
    this.jobs.delete(key);
    this.emit();
  }

  private emit(): void {
    this.snapshot = Array.from(this.jobs.values(), entry => entry.job);
    for (const listener of this.listeners) listener();
  }
}

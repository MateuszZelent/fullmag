import type {
  TextureAnalysisJobAcceptedV2,
  TextureAnalysisJobStatusResourceV2,
} from "@/kernel/api/apiTypes";

type Job = TextureAnalysisJobAcceptedV2;
type Status = TextureAnalysisJobStatusResourceV2;
type Listener = () => void;

interface Waiter {
  resolve: (status: Status) => void;
  reject: (error: Error) => void;
  detach: () => void;
}

/** Shares one resource subscription for each outstanding job, including batch members. */
export class TextureJobObserver {
  private readonly jobs = new Map<string, {job: Job; waiters: Set<Waiter>}>();
  private readonly listeners = new Set<Listener>();
  private snapshot: readonly Job[] = [];

  readonly subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  readonly getSnapshot = (): readonly Job[] => this.snapshot;

  wait(job: Job, signal: AbortSignal): Promise<Status> {
    if (signal.aborted) return Promise.reject(new Error("Texture analysis observation was cancelled."));
    let entry = this.jobs.get(job.job_id);
    if (entry && entry.job.operation !== job.operation) {
      return Promise.reject(new Error("Texture job identity changed."));
    }
    const isNew = !entry;
    if (!entry) {
      entry = {job, waiters:new Set()};
      this.jobs.set(job.job_id, entry);
    }
    const owned = entry;
    const pending = new Promise<Status>((resolve, reject) => {
      const abort = () => {
        owned.waiters.delete(waiter);
        waiter.detach();
        if (!owned.waiters.size) this.remove(job.job_id, owned);
        reject(new Error("Texture analysis observation was cancelled."));
      };
      const waiter: Waiter = {resolve, reject, detach:() => signal.removeEventListener("abort", abort)};
      owned.waiters.add(waiter);
      signal.addEventListener("abort", abort, {once:true});
    });
    if (isNew) this.emit();
    return pending;
  }

  update(jobId: string, status: Status): void {
    const entry = this.jobs.get(jobId);
    if (!entry) return;
    if (status.job_id !== jobId || status.operation !== entry.job.operation) {
      this.fail(jobId, new Error("Texture job identity changed."));
      return;
    }
    if (status.status === "queued" || status.status === "running") return;
    if (status.status !== "completed" || !status.result_id) {
      this.fail(jobId, new Error(status.error_message ?? `Analysis ${status.status} without a result.`));
      return;
    }
    this.remove(jobId, entry);
    for (const waiter of entry.waiters) {
      waiter.detach();
      waiter.resolve(status);
    }
  }

  fail(jobId: string, error: Error): void {
    const entry = this.jobs.get(jobId);
    if (!entry) return;
    this.remove(jobId, entry);
    for (const waiter of entry.waiters) {
      waiter.detach();
      waiter.reject(error);
    }
  }

  private remove(jobId: string, entry: {job:Job; waiters:Set<Waiter>}): void {
    if (this.jobs.get(jobId) !== entry) return;
    this.jobs.delete(jobId);
    this.emit();
  }

  private emit(): void {
    this.snapshot = Array.from(this.jobs.values(), entry => entry.job);
    for (const listener of this.listeners) listener();
  }
}

import type { ComputeStageRoutingCatalog, HybridRunDetail, HybridRunStatus, RemoteEngineStateResource } from "@/kernel/api/apiTypes";

import { FALLBACK_STAGE_CATALOG } from "@/kernel/layout/compute-engine/computeEngineModel";

interface RemoteEngineStoreSnapshot {
  readonly handle: string | null;
  readonly receivedAt: number;
  readonly loadError: string | null;
  readonly catalog: ComputeStageRoutingCatalog;
  readonly state: RemoteEngineStateResource | null;
}

interface RemoteEngineStoreEntry {
  version: number;
  snapshot: RemoteEngineStoreSnapshot;
  listeners: Set<() => void>;
  statusRefresh?: {
    readonly handle: string | null;
    readonly interval: number;
    readonly maxAttempts: number;
    subscribers: number;
    stop(): void;
  };
}

export const DEFAULT_SNAPSHOT: RemoteEngineStoreSnapshot = {
  handle: null,
  receivedAt: 0,
  loadError: null,
  catalog: FALLBACK_STAGE_CATALOG,
  state: null,
};

const remoteEngineStoreByApi = new WeakMap<object, RemoteEngineStoreEntry>();

export function getStoreEntry(api: object): RemoteEngineStoreEntry {
  let entry = remoteEngineStoreByApi.get(api);
  if (!entry) {
    entry = { version: 0, snapshot: DEFAULT_SNAPSHOT, listeners: new Set() };
    remoteEngineStoreByApi.set(api, entry);
  }
  return entry;
}

// The header and the open dialog observe the same account. Keep one timer,
// retry budget and in-flight read until the last observer leaves.
export function subscribeToEnginePoll(
  api: object, handle: string | null, interval: number, maxAttempts: number,
  fetchSnapshot: (signal: AbortSignal) => Promise<void>,
) {
  const entry = getStoreEntry(api);
  if (!entry.statusRefresh || entry.statusRefresh.handle !== handle || entry.statusRefresh.interval !== interval ||
      entry.statusRefresh.maxAttempts !== maxAttempts) {
    entry.statusRefresh?.stop();
    const controller = new AbortController();
    let attempts = 0;
    let pending = false;
    const timer = window.setInterval(async () => {
      if (pending) return;
      if (++attempts >= maxAttempts) window.clearInterval(timer);
      pending = true;
      try {
        await fetchSnapshot(controller.signal);
      } finally {
        pending = false;
      }
    }, interval);
    entry.statusRefresh = {
      handle, interval, maxAttempts, subscribers: 0,
      stop() {
        window.clearInterval(timer);
        controller.abort();
      },
    };
  }
  const statusRefresh = entry.statusRefresh;
  statusRefresh.subscribers++;
  return () => {
    if (--statusRefresh.subscribers === 0 && entry.statusRefresh === statusRefresh) {
      statusRefresh.stop();
      delete entry.statusRefresh;
    }
  };
}

export function updateStoreEntry(api: object, patch: Partial<RemoteEngineStoreSnapshot>): void {
  const entry = getStoreEntry(api);
  entry.version++;
  entry.snapshot = {
    ...entry.snapshot,
    ...(patch.state ? { receivedAt: Date.now(), loadError: null } : {}),
    ...patch,
  };
  for (const listener of entry.listeners) {
    listener();
  }
}

export function isEngineRunActive(status: HybridRunStatus) {
  return status === "running" || status === "planned" || status === "cancelling";
}

export function publishEngineRun(
  api: object, handle: string, previous: RemoteEngineStateResource, detail: HybridRunDetail,
) {
  const snapshot = getStoreEntry(api).snapshot;
  const state = snapshot.handle === handle && snapshot.state ? snapshot.state : previous;
  const { stages, handoffs: _handoffs, ...run } = detail;
  const summary = {
    ...run,
    total_stages: stages.length,
    completed_stages: stages.filter(s => s.status === "completed").length,
    failed_stages: stages.filter(s => s.status === "failed").length,
  };
  updateStoreEntry(api, { handle, state: {
    ...state, runs: [summary, ...state.runs.filter(r => r.run_id !== detail.run_id)],
  }});
}

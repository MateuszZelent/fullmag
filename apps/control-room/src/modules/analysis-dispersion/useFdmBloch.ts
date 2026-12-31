"use client";

import { useCallback, useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";

import {
  buildDerivedDatasetOwnerKey, useAnalysisContextSelector, useAnalysisContextStore,
  useDerivedDatasetRegistry, type AnalysisContextStore,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { FdmBlochJob, FdmBlochRequest } from "@/kernel/api/apiTypes";
import type {
  BlochDispersionModePoint, NativeBlochDispersionPayload,
} from "@/shared/domain/analysis/blochDispersionLoader";
import { blochBandData, blochFieldRef, blochSpatialData } from "./fdmBlochModel";

type BlochApi = ControlRoomApi["analysis"]["postprocessing"]["fdmBloch"];

interface BlochSnapshot {
  request: FdmBlochRequest | null;
  job: FdmBlochJob | null;
  bands: NativeBlochDispersionPayload | null;
  pending: "submitting" | "opening" | "cancelling" | null;
  error: string | null;
}

const initial: BlochSnapshot = { request: null, job: null, bands: null, pending: null, error: null };

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "The Bloch calculation could not be loaded.";
}

/** Keep the control plane alive when Analyze reparents the chart into a split pane. */
export class BlochJobResource {
  private snapshot = initial;
  private listeners = new Set<() => void>();
  private operation: AbortController | null = null;

  constructor(readonly client: BlochApi) {}

  get = () => this.snapshot;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  private update(next: BlochSnapshot) {
    this.snapshot = next;
    this.listeners.forEach((listener) => listener());
  }

  clear() {
    this.operation?.abort();
    this.update(initial);
  }

  submit(request: FdmBlochRequest) {
    return this.read("submitting", null, request);
  }

  open(id: string) {
    return this.read("opening", id, null);
  }

  refresh(cancel = false) {
    const { job, request } = this.snapshot;
    if (job?.state === "running") {
      return this.read(cancel ? "cancelling" : null, job.job_id, request);
    }
  }

  private async read(pending: BlochSnapshot["pending"], id: string | null, request: FdmBlochRequest | null) {
    this.operation?.abort();
    const operation = new AbortController();
    this.operation = operation;
    const { signal } = operation;
    if (pending === "submitting" || pending === "opening") {
      this.update({ ...initial, pending, request });
    } else if (pending || this.snapshot.error) {
      this.update({ ...this.snapshot, pending, error: null });
    }
    try {
      const job = id === null && request
        ? await this.client.submit(request, { signal })
        : pending === "cancelling"
          ? await this.client.cancel(id!, { signal })
          : await this.client.get(id!, { signal });
      if (signal.aborted) return;
      if (!/^[0-9a-f]{32}$/.test(job.job_id) || (id && job.job_id !== id) ||
          !["running", "succeeded", "failed", "cancelled"].includes(job.state) ||
          (job.state === "succeeded") !== Boolean(job.result)) {
        throw new Error("The returned Bloch job identity or result is inconsistent.");
      }
      const bands = job.result ? blochBandData(job.job_id, job.result) : null;
      this.update({ job, request, bands, pending: null, error: null });
    } catch (error) {
      if (!signal.aborted) this.update({ ...this.snapshot, pending: null, error: errorMessage(error) });
    }
  }
}

const jobs = new WeakMap<AnalysisContextStore, { owner: string; resource: BlochJobResource }>();

function jobFor(context: AnalysisContextStore, api: ControlRoomApi, owner: string) {
  const prior = jobs.get(context);
  const client = api.analysis.postprocessing.fdmBloch;
  if (prior?.owner === owner && prior.resource.client === client) return prior.resource;
  const resource = new BlochJobResource(client);
  jobs.set(context, { owner, resource });
  return resource;
}

const idle = () => initial;
const noopSubscribe = () => () => {};

/** Side panels share the active job with the center. Only the center schedules refreshes. */
export function useBlochJobSummary(): BlochSnapshot {
  const api = useContext(KernelContext)?.api;
  const context = useAnalysisContextStore();
  const sourceId = useAnalysisContextSelector((s) => s.activeSource?.id ?? null);
  const scope = useSyncExternalStore(
    useCallback((listener) => api?.subscribeSessionScope?.(listener) ?? (() => {}), [api]),
    useCallback(() => api?.getSessionScopeKey?.() ?? null, [api]),
    () => null,
  );
  const owner = JSON.stringify([buildDerivedDatasetOwnerKey({ api, sessionScopeKey: scope }), sourceId]);
  const resource = api?.analysis?.postprocessing?.fdmBloch ? jobFor(context, api, owner) : null;
  return useSyncExternalStore(resource?.subscribe ?? noopSubscribe, resource?.get ?? idle, idle);
}

export function useFdmBloch(
  api: ControlRoomApi, sessionScopeKey: string | null, activeSourceId: string | null,
) {
  const context = useAnalysisContextStore();
  const registry = useDerivedDatasetRegistry();
  const owner = JSON.stringify([buildDerivedDatasetOwnerKey({ api, sessionScopeKey }), activeSourceId]);
  const resource = jobFor(context, api, owner);
  const snapshot = useSyncExternalStore(resource.subscribe, resource.get, () => initial);
  const { job, bands } = snapshot;
  const field = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const selected = bands?.modes.find((point) => point.id === field?.id) ?? null;
  const [modeStatus, setModeStatus] = useState<{ loading: boolean; error?: string }>({ loading: false });
  const modeRequest = useRef<AbortController | null>(null);

  // The endpoint is sessionless. Refresh only a running job, while the panel is visible.
  useEffect(() => {
    if (job?.state !== "running" || snapshot.pending || snapshot.error) return;
    const timer = setTimeout(() => void resource.refresh(), 1600);
    return () => clearTimeout(timer);
  }, [job, resource, snapshot]);

  useEffect(() => () => modeRequest.current?.abort(), [resource, job]);

  const openMode = useCallback(async (mode: BlochDispersionModePoint) => {
    const result = job?.result;
    if (!result || !job || !bands?.modes.includes(mode)) return;
    const sourceId = `fdm-bloch:${job.job_id}`;
    const leaseId = JSON.stringify([owner, result.source_hash, mode.id, mode.quantityId]);
    modeRequest.current?.abort();
    const controller = new AbortController();
    modeRequest.current = controller;
    const { signal } = controller;
    setModeStatus({ loading: true });
    try {
      if (!registry.hasPayload(leaseId)) {
        const response = await resource.client.mode(job.job_id, mode.sampleIndex, mode.modeIndex, { signal });
        if (signal.aborted || resource.get().job !== job) return;
        if (response.status !== "ready") throw new Error("The selected Bloch vector is unavailable.");
        const data = blochSpatialData(result, mode, response.data);
        if (!registry.putPayload(leaseId, data).stored) throw new Error("The mode exceeds the field cache limit.");
      }
      const current = context.get();
      const currentOwner = JSON.stringify([buildDerivedDatasetOwnerKey({ api }), current.activeSource?.id ?? null]);
      if (signal.aborted || owner !== currentOwner || current.activeModuleId !== "analysis.dispersion" ||
          resource.get().job !== job) return;
      const previous = current.activeResultFieldRef?.sourceId === sourceId ? current.activeResultFieldRef : null;
      if (!previous) {
        context.setAvailableSpatialQuantities([]);
        context.patchSpatialVisualization({
          component: "magnitude", plane: "xy", sliceFraction: 0.5,
          showArrows: false, showContours: false, colormap: "viridis",
        });
      }
      context.setActiveResultFieldRef(blochFieldRef(mode, sourceId, leaseId, previous));
      context.patchFocus({
        modeId: mode.id, sampleIndex: mode.sampleIndex, frequencyHz: mode.frequencyGHz * 1e9,
        kRadPerM: [mode.kVectorRadPerM[0], mode.kVectorRadPerM[1]],
      });
      setModeStatus({ loading: false });
      context.setViewSurface("charts");
      context.setSplitMode("split-2d");
    } catch (error) {
      if (!signal.aborted) setModeStatus({ loading: false, error: errorMessage(error) });
    }
  }, [api, bands, context, job, owner, registry, resource]);

  function clear() {
    modeRequest.current?.abort();
    setModeStatus({ loading: false });
    if (field && field.sourceId === `fdm-bloch:${job?.job_id}`) {
      context.setActiveResultFieldRef(null);
      context.patchFocus({ modeId: undefined, sampleIndex: undefined, frequencyHz: undefined, kRadPerM: undefined });
      context.setSplitMode("solo");
    }
    resource.clear();
  }

  return { snapshot, resource, openMode, selected, modeStatus, clear };
}

"use client";

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import type {
  PendingRunnerReservation,
  RunnerControl,
  RunnerControlReceipt,
  RunnerDetail,
  RunnerList,
  RunnerLog,
  RunnerReadiness,
  RunnerReceipt,
  RunnerReserve,
} from "../api/microLabRunners";
import {
  clearPendingRunnerReservation,
  isRunnerActive,
  getPendingRunnerReservationStorageSnapshot,
  parsePendingRunnerReservationSnapshot,
  readPendingRunnerReservation,
  runnerImageIdentity,
  subscribePendingRunnerReservation,
  writePendingRunnerReservation,
} from "../api/microLabRunners";
import { ControlRoomApiError } from "../api/ControlRoomApi";
import type { MicroLabPoolPartition } from "../api/apiTypes";
import { useMicroLabEnabled } from "../remote/microLabModule";
import { getMicroLabSessionHandle, type MicroLabClient } from "./useMicroLabSession";
import { PCSS_MINIMUM_MEMORY_GB, PCSS_MINIMUM_NUM_CPUS } from "@/shared/compute/pcssResourceLimits";

export interface MicroLabRunnerApi {
  readonly list: (handle: string, before?: number, signal?: AbortSignal) => Promise<RunnerList>;
  readonly readiness: (
    handle: string, projectId: number | null, partition: MicroLabPoolPartition, signal?: AbortSignal,
  ) => Promise<RunnerReadiness>;
  readonly reserve: (
    handle: string, request: RunnerReserve, signal?: AbortSignal,
  ) => Promise<RunnerReceipt>;
  readonly detail: (
    handle: string, runnerId: string, offset?: number, signal?: AbortSignal,
  ) => Promise<RunnerDetail>;
  readonly log: (
    handle: string, runnerId: string, slurmJobId: string, signal?: AbortSignal,
  ) => Promise<RunnerLog>;
  readonly control: (
    handle: string, runnerId: string, request: RunnerControl, signal?: AbortSignal,
  ) => Promise<RunnerControlReceipt>;
}

type ClientWithRunners = MicroLabClient & { readonly runners?: MicroLabRunnerApi };

interface RunnerSnapshot {
  readonly identity: string | null;
  readonly items: RunnerList["items"];
  readonly hasOlderRunners: boolean;
  readonly details: Readonly<Record<string, RunnerDetail>>;
  readonly logs: Readonly<Record<string, RunnerLog>>;
  readonly readiness: RunnerReadiness | null;
  readonly updatedAtMs: number | null;
  readonly error: string | null;
  readonly loading: boolean;
}

function emptyRunnerSnapshot(identity: string | null = null): RunnerSnapshot {
  return {
    identity,
    items: [],
    hasOlderRunners: false,
    details: {},
    logs: {},
    readiness: null,
    updatedAtMs: null,
    error: null,
    loading: false,
  };
}

function waitForImageCheck(signal: AbortSignal): Promise<void> {
  return new Promise(resolve => {
    const done = () => {
      window.clearTimeout(timer);
      signal.removeEventListener("abort", done);
      resolve();
    };
    const timer = window.setTimeout(done, 10_000);
    signal.addEventListener("abort", done, { once: true });
  });
}

export function isRunnerImageVerifying(result: RunnerReadiness | null): boolean {
  return Boolean(result && !result.can_reserve && !result.existing_runner_id &&
    result.reasons.length === 1 && result.reasons[0] === "RUNNER_IMAGE_VERIFYING");
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "MicroLab runner request failed.";
}

export interface UseMicroLabRunnersResult {
  readonly items: RunnerList["items"];
  readonly hasOlderRunners: boolean;
  readonly details: Readonly<Record<string, RunnerDetail>>;
  readonly logs: Readonly<Record<string, RunnerLog>>;
  readonly readiness: RunnerReadiness | null;
  readonly pendingReservation: PendingRunnerReservation | null;
  readonly loading: boolean;
  readonly submitting: boolean;
  readonly updatedAtMs: number | null;
  readonly error: string | null;
  readonly loadOlderRunners: () => Promise<void>;
  readonly refresh: (signal?: AbortSignal) => Promise<void>;
  readonly loadDetail: (runnerId: string, offset?: number, signal?: AbortSignal) => Promise<RunnerDetail | null>;
  readonly loadLog: (runnerId: string, slurmJobId: string, signal?: AbortSignal) => Promise<RunnerLog | null>;
  readonly checkReadiness: (
    projectId: number | null, partition: MicroLabPoolPartition, signal?: AbortSignal,
  ) => Promise<RunnerReadiness | null>;
  readonly reserve: (request: Omit<RunnerReserve, "request_id">) => Promise<RunnerReceipt | null>;
  readonly retryPendingReservation: () => Promise<RunnerReceipt | null>;
  readonly control: (runnerId: string, request: RunnerControl) => Promise<RunnerControlReceipt | null>;
}

/**
 * Shared, authenticated PCSS runner state. Durable intent lives in localStorage
 * per MicroLab account and contains only the exact idempotent request payload.
 */
export function useMicroLabRunners(
  client: ClientWithRunners | MicroLabClient | null | undefined,
  enabled = true,
  userId?: number,
): UseMicroLabRunnersResult {
  const runnersApi = (client as ClientWithRunners | null | undefined)?.runners;
  const microLabEnabled = useMicroLabEnabled();
  const handle = getMicroLabSessionHandle(client as MicroLabClient | undefined);
  const canLoad = enabled && microLabEnabled && Boolean(runnersApi && handle);
  const identity = `${userId ?? "anonymous"}:${handle ?? "signed-out"}`;

  const [snapshot, setSnapshot] = useState<RunnerSnapshot>(() => emptyRunnerSnapshot());
  const [submissionState, setSubmissionState] = useState({ identity, count: 0 });
  const subscribePending = useCallback(
    (listener: () => void) => subscribePendingRunnerReservation(userId ?? null, listener),
    [userId],
  );
  const getPendingSnapshot = useCallback(
    () => getPendingRunnerReservationStorageSnapshot(userId ?? null),
    [userId],
  );
  const pendingRaw = useSyncExternalStore(subscribePending, getPendingSnapshot, () => null);
  const pendingReservation = useMemo(
    () => parsePendingRunnerReservationSnapshot(pendingRaw),
    [pendingRaw],
  );
  const currentIdentity = useRef(identity);
  const loadGeneration = useRef(0);
  const reservationRequestsInFlight = useRef(new Set<string>());
  const visibleListPages = useRef(1);
  const visiblePages = useRef(new Map<string, number>());
  const detailRequestsInFlight = useRef(new Set<string>());
  const runnerControlsInFlight = useRef(new Set<string>());

  const updateSnapshot = useCallback((update: (current: RunnerSnapshot) => RunnerSnapshot) => {
    setSnapshot(previous => {
      const current = previous.identity === identity ? previous : emptyRunnerSnapshot(identity);
      return { ...update(current), identity };
    });
  }, [identity]);

  const beginSubmission = useCallback(() => {
    setSubmissionState(previous => previous.identity === identity
      ? { identity, count: previous.count + 1 }
      : { identity, count: 1 });
  }, [identity]);

  const endSubmission = useCallback(() => {
    setSubmissionState(previous => previous.identity === identity
      ? { identity, count: Math.max(0, previous.count - 1) }
      : previous);
  }, [identity]);

  useEffect(() => {
    currentIdentity.current = identity;
    visibleListPages.current = 1;
    visiblePages.current.clear();
    loadGeneration.current += 1;
  }, [handle, identity]);

  const refresh = useCallback(async (signal?: AbortSignal, more = false) => {
    if (!canLoad || !runnersApi || !handle) return;
    updateSnapshot(current => ({ ...current, loading: true }));
    const generation = ++loadGeneration.current;
    try {
      const pages = visibleListPages.current + (more ? 1 : 0);
      const items = new Map<string, RunnerList["items"][number]>();
      let before: number | undefined;
      let loaded = 0;
      while (loaded < pages) {
        const result = await runnersApi.list(handle, before, signal);
        if (signal?.aborted || currentIdentity.current !== identity || generation !== loadGeneration.current) return;
        if (result.protocol !== 2 || !Array.isArray(result.items) ||
          (result.before != null && (result.before <= 0 || (before != null && result.before >= before)))) {
          throw new Error("MicroLab returned an incompatible runner response.");
        }
        for (const runner of result.items) items.set(runner.runner_id, runner);
        loaded += 1;
        before = result.before ?? undefined;
        if (before == null) break;
      }
      visibleListPages.current = loaded;
      const updatedAtMs = Date.now();
      updateSnapshot(current => ({
        ...current,
        items: [...items.values()],
        hasOlderRunners: before != null,
        updatedAtMs,
        error: null,
        loading: false,
      }));
    } catch (cause) {
      if (signal?.aborted || currentIdentity.current !== identity || generation !== loadGeneration.current) return;
      updateSnapshot(current => ({ ...current, error: errorMessage(cause), loading: false }));
    } finally {
      if (signal?.aborted && currentIdentity.current === identity && generation === loadGeneration.current) {
        updateSnapshot(current => ({ ...current, loading: false }));
      }
    }
  }, [canLoad, handle, identity, runnersApi, updateSnapshot]);

  useEffect(() => {
    if (!enabled || !microLabEnabled) return;
    if (!runnersApi) return;
    if (!handle) return;
    if (!canLoad) return;
    const controller = new AbortController();
    void refresh(controller.signal);
    return () => controller.abort();
  }, [canLoad, enabled, handle, microLabEnabled, refresh, runnersApi]);

  const isCurrentSnapshot = snapshot.identity === identity && enabled && microLabEnabled;
  const unavailableApiError = enabled && microLabEnabled && client
    ? !runnersApi
      ? "This MicroLab server does not expose the shared runner API yet."
      : !handle
        ? "The MicroLab login has expired. Sign in again to manage shared runners."
        : null
    : null;
  const submitting = submissionState.identity === identity && submissionState.count > 0;
  const items = isCurrentSnapshot ? snapshot.items : [];
  const hasActiveRunner = items.some(isRunnerActive);
  useEffect(() => {
    if (!canLoad || !hasActiveRunner) return;
    let inFlight = false;
    const controller = new AbortController();
    const timer = window.setInterval(async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        await refresh(controller.signal);
      } finally {
        inFlight = false;
      }
    }, 10_000);
    return () => {
      window.clearInterval(timer);
      controller.abort();
    };
  }, [canLoad, hasActiveRunner, refresh]);

  const loadDetail = useCallback(async (runnerId: string, offset = 0, signal?: AbortSignal) => {
    if (!canLoad || !runnersApi || !handle) return null;
    const requestKey = `${identity}:${runnerId}`;
    if (detailRequestsInFlight.current.has(requestKey)) return null;
    detailRequestsInFlight.current.add(requestKey);
    try {
      // Only a live page is authoritative. Refresh the same depth in one
      // snapshot because active rows move ahead of completed ones.
      const pages = Math.max(1, (visiblePages.current.get(requestKey) ?? 1) + (offset > 0 ? 1 : 0));
      let result: RunnerDetail | null = null;
      const steps = new Map<string, RunnerDetail["steps"][number]>();
      let cursor = offset;
      let loaded = offset > 0 ? pages - 1 : 0;
      for (; loaded < pages;) {
        const page = await runnersApi.detail(handle, runnerId, cursor, signal);
        if (signal?.aborted || currentIdentity.current !== identity) return null;
        if (page.runner_id !== runnerId || (page.next_offset != null && page.next_offset <= cursor)) {
          throw new Error("MicroLab returned an unrelated or invalid runner queue.");
        }
        loaded += 1;
        result = page;
        for (const step of page.steps) steps.set(step.execution_id, step);
        if (page.next_offset == null) break;
        cursor = page.next_offset;
      }
      if (!result) return null;
      visiblePages.current.set(requestKey, loaded);
      const refreshed: RunnerDetail = { ...result, steps: [...steps.values()] };
      updateSnapshot(current => ({
        ...current,
        details: { ...current.details, [runnerId]: offset > 0 ? {
          ...refreshed,
          steps: [...new Map([...(current.details[runnerId]?.steps ?? []), ...refreshed.steps]
            .map(step => [step.execution_id, step])).values()],
        } : refreshed },
      }));
      return refreshed;
    } catch (cause) {
      if (!signal?.aborted && currentIdentity.current === identity) {
        updateSnapshot(current => ({ ...current, error: errorMessage(cause) }));
      }
      return null;
    } finally {
      detailRequestsInFlight.current.delete(requestKey);
    }
  }, [canLoad, handle, identity, runnersApi, updateSnapshot]);

  const loadLog = useCallback(async (runnerId: string, slurmJobId: string, signal?: AbortSignal) => {
    if (!canLoad || !runnersApi || !handle) return null;
    try {
      const result = await runnersApi.log(handle, runnerId, slurmJobId, signal);
      if (signal?.aborted || currentIdentity.current !== identity) return null;
      updateSnapshot(current => ({ ...current, logs: { ...current.logs, [runnerId]: result }, error: null }));
      return result;
    } catch (cause) {
      if (!signal?.aborted && currentIdentity.current === identity) {
        updateSnapshot(current => ({ ...current, error: errorMessage(cause) }));
      }
      return null;
    }
  }, [canLoad, handle, identity, runnersApi, updateSnapshot]);

  const checkReadiness = useCallback(async (
    projectId: number | null,
    partition: MicroLabPoolPartition,
    signal?: AbortSignal,
  ) => {
    if (!canLoad || !runnersApi || !handle) return null;
    try {
      // Hashing an uncached SIF over SSHFS can take minutes. Repeat only this
      // read-only probe, and only while its original form is still listening.
      const deadline = Date.now() + 15 * 60_000;
      while (!signal?.aborted && currentIdentity.current === identity) {
        const result = await runnersApi.readiness(handle, projectId, partition, signal);
        if (signal?.aborted || currentIdentity.current !== identity) return null;
        if (result.protocol !== 2 || result.project_id !== projectId || result.partition !== partition) {
          throw new Error("MicroLab returned an incompatible runner readiness response.");
        }
        updateSnapshot(current => ({ ...current, readiness: result, error: null }));
        if (!signal || !isRunnerImageVerifying(result) || Date.now() >= deadline) return result;
        await waitForImageCheck(signal);
      }
      return null;
    } catch (cause) {
      if (!signal?.aborted && currentIdentity.current === identity) {
        updateSnapshot(current => ({ ...current, error: errorMessage(cause) }));
      }
      return null;
    }
  }, [canLoad, handle, identity, runnersApi, updateSnapshot]);

  const sendReservation = useCallback(async (request: RunnerReserve) => {
    if (!canLoad || !runnersApi || !handle || userId == null) return null;
    if (reservationRequestsInFlight.current.has(request.request_id)) return null;
    reservationRequestsInFlight.current.add(request.request_id);
    beginSubmission();
    updateSnapshot(current => ({ ...current, error: null }));
    try {
      const receipt = await runnersApi.reserve(handle, request);
      clearPendingRunnerReservation(userId, request.request_id);
      if (currentIdentity.current === identity) {
        updateSnapshot(current => ({ ...current, readiness: null }));
        await refresh();
      }
      return receipt;
    } catch (cause) {
      // A release change is definitive and proves no new runner was created. Clear
      // the old request so the user can check the image again, but never mutate
      // its idempotency payload or replay it against the newly active image.
      const releaseChanged = cause instanceof ControlRoomApiError &&
        cause.status === 409 && cause.code === "RUNNER_RELEASE_CHANGED";
      const replayMissing = cause instanceof ControlRoomApiError &&
        cause.status === 409 && cause.code === "RUNNER_REPLAY_NOT_FOUND";
      const hasPinnedImage = runnerImageIdentity({
        release: request.expected_release,
        sif_sha256: request.expected_sif_sha256,
      }) !== null;
      // Generic request rejections can unlock a new pinned request. A legacy
      // replay remains uncertain until MicroLab explicitly returns
      // RUNNER_REPLAY_NOT_FOUND, since an older server may reject its shape.
      const rejected = releaseChanged || replayMissing ||
        hasPinnedImage && cause instanceof ControlRoomApiError && [400, 403, 422].includes(cause.status);
      if (rejected) clearPendingRunnerReservation(userId, request.request_id);
      if (currentIdentity.current === identity) {
        updateSnapshot(current => ({
          ...current,
          readiness: releaseChanged || replayMissing ? null : current.readiness,
          error: releaseChanged
            ? "The active Shared Engine image changed after this availability check. Check availability again to review the new release and SIF checksum."
            : replayMissing
              ? "The saved request has no matching reservation. Check availability again to verify the current image before submitting another request."
              : rejected ? errorMessage(cause) : `MicroLab did not confirm the reservation. Its result may still be pending. Retry the same request to safely check it. ${errorMessage(cause)}`,
        }));
      }
      return null;
    } finally {
      reservationRequestsInFlight.current.delete(request.request_id);
      endSubmission();
    }
  }, [beginSubmission, canLoad, endSubmission, handle, identity, refresh, runnersApi, updateSnapshot, userId]);

  const reserve = useCallback(async (
    request: Omit<RunnerReserve, "request_id">,
  ): Promise<RunnerReceipt | null> => {
    if (userId == null) return null;
    if (!runnerImageIdentity({
      release: request.expected_release,
      sif_sha256: request.expected_sif_sha256,
    })) {
      updateSnapshot(current => ({
        ...current,
        error: "MicroLab has not confirmed a complete Shared Engine release and SIF SHA-256. Check availability before reserving.",
      }));
      return null;
    }
    if (!Number.isInteger(request.num_cpus) || request.num_cpus < PCSS_MINIMUM_NUM_CPUS ||
      !Number.isInteger(request.memory_gb) || request.memory_gb < PCSS_MINIMUM_MEMORY_GB) {
      updateSnapshot(current => ({
        ...current,
        error: `New Fullmag PCSS shared runners require at least ${PCSS_MINIMUM_NUM_CPUS} CPU cores and ${PCSS_MINIMUM_MEMORY_GB} GB RAM.`,
      }));
      return null;
    }
    const existing = readPendingRunnerReservation(userId);
    if (existing) {
      const { request_id: _requestId, ...body } = existing.request;
      if (JSON.stringify(body) !== JSON.stringify(request)) {
        updateSnapshot(current => ({ ...current, error: "An earlier reservation request is still unconfirmed. Retry it first so a second runner cannot be created." }));
        return null;
      }
      return sendReservation(existing.request);
    }
    const intent: RunnerReserve = { ...request, request_id: crypto.randomUUID() };
    if (!writePendingRunnerReservation(userId, intent)) {
      updateSnapshot(current => ({
        ...current,
        error: "The reservation request could not be saved on this device. Enable local storage before submitting so an uncertain response cannot create a duplicate runner.",
      }));
      return null;
    }
    return sendReservation(intent);
  }, [sendReservation, updateSnapshot, userId]);

  const retryPendingReservation = useCallback(async (): Promise<RunnerReceipt | null> => {
    if (userId == null) return null;
    const pending = readPendingRunnerReservation(userId);
    if (!pending) {
      updateSnapshot(current => ({ ...current, error: "There is no saved reservation request to retry." }));
      return null;
    }
    return sendReservation(pending.request);
  }, [sendReservation, updateSnapshot, userId]);

  const control = useCallback(async (runnerId: string, request: RunnerControl) => {
    if (!canLoad || !runnersApi || !handle) return null;
    const requestKey = `${identity}:${runnerId}`;
    if (runnerControlsInFlight.current.has(requestKey)) return null;
    runnerControlsInFlight.current.add(requestKey);
    beginSubmission();
    updateSnapshot(current => ({ ...current, error: null }));
    try {
      const result = await runnersApi.control(handle, runnerId, request);
      if (currentIdentity.current !== identity) return null;
      await Promise.all([refresh(), loadDetail(runnerId)]);
      return result;
    } catch (cause) {
      if (currentIdentity.current === identity) {
        updateSnapshot(current => ({
          ...current,
          error: `MicroLab did not confirm this runner action. Refresh to check its current state before retrying. ${errorMessage(cause)}`,
        }));
      }
      return null;
    } finally {
      runnerControlsInFlight.current.delete(requestKey);
      endSubmission();
    }
  }, [beginSubmission, canLoad, endSubmission, handle, identity, loadDetail, refresh, runnersApi, updateSnapshot]);

  return {
    items,
    hasOlderRunners: isCurrentSnapshot && snapshot.hasOlderRunners,
    loadOlderRunners: () => refresh(undefined, true),
    details: isCurrentSnapshot ? snapshot.details : {},
    logs: isCurrentSnapshot ? snapshot.logs : {},
    readiness: isCurrentSnapshot ? snapshot.readiness : null,
    pendingReservation,
    loading: isCurrentSnapshot && snapshot.loading,
    submitting,
    updatedAtMs: isCurrentSnapshot ? snapshot.updatedAtMs : null,
    error: enabled && microLabEnabled
      ? (snapshot.identity === identity ? snapshot.error ?? unavailableApiError : unavailableApiError)
      : null,
    refresh,
    loadDetail,
    loadLog,
    checkReadiness,
    reserve,
    retryPendingReservation,
    control,
  };
}

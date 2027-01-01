"use client";

import { microLabMessage } from "@/kernel/remote/microLabDisplay";
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

import type {
  CreateReservationRequest,
  HybridRunControlAction,
  HybridRunDetail,
  RemoteEnginePolicy,
  RemoteEngineStateResource,
  ReservationControlRequest,
  ReservedEngineLease,
  RetryStudySweepCasesRequest,
  StudySweepDagPlanPreview,
  StudySweepDagRunResponse,
  SubmitStudySweepDagRequest,
} from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import {
  getMicroLabSessionHandle,
  useMicroLabSession,
} from "@/kernel/resources/useMicroLabSession";
import {
  createDefaultRemoteEnginePolicy,
  FALLBACK_STAGE_CATALOG,
} from "@/kernel/layout/compute-engine/computeEngineModel";
import { toast } from "@/shared/ui/toastStore";
import type { DecodedFmrMap } from "@/kernel/api/codecs/fmrMapCodec";

import {
  DEFAULT_SNAPSHOT,
  getStoreEntry,
  isEngineRunActive,
  subscribeToEnginePoll,
  updateStoreEntry,
} from "./computeEngineStore";

export interface UseRemoteEngineOptions {
  readonly enabled?: boolean;
  readonly pollActive?: boolean;
}

function useEngineSnapshot(
  remoteEngineApi: object | undefined,
  microLabEnabled: boolean,
  sessionHandle: string | null,
) {
  const storeSnapshot = useSyncExternalStore(
    useCallback(
      (onStoreChange: () => void) => {
        if (!remoteEngineApi) return () => undefined;
        const entry = getStoreEntry(remoteEngineApi);
        entry.listeners.add(onStoreChange);
        return () => {
          entry.listeners.delete(onStoreChange);
        };
      },
      [remoteEngineApi],
    ),
    () => (remoteEngineApi ? getStoreEntry(remoteEngineApi).snapshot : DEFAULT_SNAPSHOT),
    () => DEFAULT_SNAPSHOT,
  );

  return microLabEnabled && storeSnapshot.handle === sessionHandle
    ? storeSnapshot : DEFAULT_SNAPSHOT;
}

function useActiveEnginePolling(
  api: object | undefined,
  enabled: boolean,
  sessionHandle: string | null,
  state: RemoteEngineStateResource | null,
  fetchSnapshot: (signal: AbortSignal) => Promise<void>,
) {
  const leases = state?.reservations.some(r =>
    ["provisioning", "busy", "releasing", "ready", "detached"].includes(r.status));
  const runs = state?.runs.filter(r => isEngineRunActive(r.status)) ?? [];
  const active = leases || runs.length > 0;
  // A transient account lookup failure can produce an anonymous snapshot.
  // Keep the private data hidden and recheck only with the same local session.
  const recheck = Boolean(!active && sessionHandle && state?.auth_preflight?.signed_in === false
    && state.locked_sessions?.length);
  const onlyRunningRunners = !leases && runs.every(r => r.runner_id && r.current_stage_status === "running");
  const interval = recheck ? 15_000 : onlyRunningRunners ? 12_000 : 3_500;

  useEffect(() => {
    if (!api || !enabled || (!active && !recheck)) return;
    return subscribeToEnginePoll(api, sessionHandle, interval, recheck ? 2 : Infinity, fetchSnapshot);
  }, [active, api, enabled, fetchSnapshot, interval, recheck, sessionHandle]);
}

export function useRemoteEngine(options: UseRemoteEngineOptions = {}) {
  const { enabled = true, pollActive = false } = options;
  const kernel = useKernel();
  const microLabEnabled = useMicroLabEnabled();
  const microLabApi = kernel.api?.microLab;
  const microLabSession = useMicroLabSession(microLabApi);

  const remoteEngineApi = microLabApi?.remoteEngine;
  const sessionHandle = microLabEnabled ? getMicroLabSessionHandle(microLabApi) : null;

  const { catalog, state, receivedAt, loadError } = useEngineSnapshot(
    remoteEngineApi, microLabEnabled, sessionHandle,
  );
  const [loading, setLoading] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const fetchSnapshot = useCallback(
    async (signal?: AbortSignal) => {
      if (!remoteEngineApi || !microLabEnabled) return;
      const entry = getStoreEntry(remoteEngineApi);
      const version = entry.version;
      try {
        const [cat, st] = await Promise.all([
          version > 0 ? entry.snapshot.catalog : remoteEngineApi.catalog(signal).catch(() => FALLBACK_STAGE_CATALOG),
          remoteEngineApi.state(sessionHandle ?? undefined, signal),
        ]);
        if (signal?.aborted || version !== entry.version || getMicroLabSessionHandle(microLabApi) !== sessionHandle) return;
        updateStoreEntry(remoteEngineApi, { handle: sessionHandle, catalog: cat, state: st });
      } catch (cause) {
        if (signal?.aborted || version !== entry.version || getMicroLabSessionHandle(microLabApi) !== sessionHandle) return;
        updateStoreEntry(remoteEngineApi, {
          ...(entry.snapshot.handle === sessionHandle ? {} : DEFAULT_SNAPSHOT),
          handle: sessionHandle,
          loadError: cause instanceof Error
            ? microLabMessage(cause.message)
            : "Unable to load Compute Engine state from local Fullmag host.",
        });
      }
    },
    [remoteEngineApi, microLabApi, microLabEnabled, sessionHandle],
  );

  const refresh = useCallback(
    async (signal?: AbortSignal) => {
      if (!remoteEngineApi || !microLabEnabled) return;
      setLoading(true);
      setError(null);
      try {
        await fetchSnapshot(signal);
      } finally {
        setLoading(false);
      }
    },
    [remoteEngineApi, microLabEnabled, fetchSnapshot],
  );

  useEffect(() => {
    if (!enabled || !microLabEnabled || !remoteEngineApi) return;
    const controller = new AbortController();
    void fetchSnapshot(controller.signal);
    return () => controller.abort();
  }, [enabled, remoteEngineApi, microLabEnabled, fetchSnapshot]);

  useActiveEnginePolling(
    remoteEngineApi, enabled && microLabEnabled && pollActive, sessionHandle, state, fetchSnapshot,
  );

  const updatePolicy = useCallback(
    async (policy: RemoteEnginePolicy): Promise<RemoteEngineStateResource | null> => {
      if (!remoteEngineApi) return null;
      setBusyAction("policy");
      setError(null);
      try {
        const next = await remoteEngineApi.updatePolicy(policy, sessionHandle ?? undefined);
        if (getMicroLabSessionHandle(microLabApi) !== sessionHandle) return null;
        updateStoreEntry(remoteEngineApi, { handle: sessionHandle, state: next });
        return next;
      } catch (cause) {
        const msg = cause instanceof Error ? microLabMessage(cause.message) : "Failed to save Compute Engine policy.";
        setError(msg);
        toast.error("Compute Engine policy rejected", msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [remoteEngineApi, microLabApi, sessionHandle],
  );

  const createReservation = useCallback(
    async (req: CreateReservationRequest): Promise<ReservedEngineLease | null> => {
      if (!remoteEngineApi || !sessionHandle) {
        setError("Sign in to MicroLab before reserving a compute engine.");
        return null;
      }
      setBusyAction("reserve");
      setError(null);
      try {
        const lease = await remoteEngineApi.createReservation(sessionHandle, req);
        toast.success(
          `MicroLab compute engine queued: ${lease.name}`,
          `Time limit ${lease.time_limit} on ${lease.partition} (${lease.requested_device.toUpperCase()}).`,
        );
        await refresh();
        return lease;
      } catch (cause) {
        const msg = cause instanceof Error ? microLabMessage(cause.message) : "Failed to reserve a MicroLab compute engine.";
        setError(msg);
        toast.error("MicroLab reservation failed", msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [remoteEngineApi, sessionHandle, refresh],
  );

  const controlReservation = useCallback(
    async (
      reservationId: string,
      req: ReservationControlRequest,
    ): Promise<ReservedEngineLease | null> => {
      if (!remoteEngineApi || !sessionHandle) {
        setError("Sign in to MicroLab to manage reservations.");
        return null;
      }
      setBusyAction(`reservation:${reservationId}`);
      setError(null);
      try {
        const updated = await remoteEngineApi.controlReservation(
          sessionHandle,
          reservationId,
          req,
        );
        if (req.action === "release") {
          toast.info(
            `Released MicroLab reservation "${updated.name}"`,
            "MicroLab confirmed that the task is no longer active.",
          );
        } else if (req.action === "attach") {
          toast.success(`Attached "${updated.name}" to workspace`);
        } else if (req.action === "detach") {
          toast.info(
            `Detached "${updated.name}"`,
            "Warm allocation stays alive for other projects.",
          );
        }
        await refresh();
        return updated;
      } catch (cause) {
        const msg = cause instanceof Error ? microLabMessage(cause.message) : "Reservation action failed.";
        setError(msg);
        toast.error("Reservation update failed", msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [remoteEngineApi, sessionHandle, refresh],
  );

  const controlRun = useCallback(
    async (runId: string, action: HybridRunControlAction): Promise<HybridRunDetail | null> => {
      if (!remoteEngineApi || !sessionHandle) return null;
      setBusyAction(`run:${runId}`);
      setError(null);
      try {
        const updated = await remoteEngineApi.controlRun(sessionHandle, runId, action);
        await refresh();
        return updated;
      } catch (cause) {
        const msg = cause instanceof Error ? microLabMessage(cause.message) : "Hybrid run action failed.";
        setError(msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [remoteEngineApi, sessionHandle, refresh],
  );

  const planStudySweep = useCallback(
    async (
      req: SubmitStudySweepDagRequest,
      signal?: AbortSignal,
    ): Promise<StudySweepDagPlanPreview | null> => {
      if (!microLabApi?.planStudySweep || (!req.local && !sessionHandle)) return null;
      return microLabApi.planStudySweep(req.local ? null : sessionHandle, req, signal);
    },
    [microLabApi, sessionHandle],
  );

  const launchStudySweep = useCallback(
    async (req: SubmitStudySweepDagRequest): Promise<StudySweepDagRunResponse | null> => {
      if (!microLabApi?.launchStudySweep || (!req.local && !sessionHandle)) {
        setError("Sign in to MicroLab before launching a study sweep pool.");
        return null;
      }
      setBusyAction(req.pilot_only ? "sweep-pilot" : "sweep-launch");
      setError(null);
      try {
        const run = await microLabApi.launchStudySweep(req.local ? null : sessionHandle, req);
        toast.success(
          req.pilot_only
            ? "Pilot (#0) sizing run launched"
            : `Study sweep pool launched (${run.plan.total_cases} cases)`,
          `${run.plan.effective_max_workers} worker${run.plan.effective_max_workers === 1 ? "" : "s"} on ${run.plan.partition} (${run.plan.requested_device.toUpperCase()}).`,
        );
        return run;
      } catch (cause) {
        const msg = cause instanceof Error ? microLabMessage(cause.message) : "Failed to launch study sweep pool.";
        setError(msg);
        toast.error("Study sweep launch rejected", msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [microLabApi, sessionHandle],
  );

  const getStudySweepRun = useCallback(
    async (poolId: string, signal?: AbortSignal, local = false): Promise<StudySweepDagRunResponse | null> => {
      if (!microLabApi?.getStudySweepRun || (!local && !sessionHandle)) return null;
      return microLabApi.getStudySweepRun(local ? null : sessionHandle, poolId, signal);
    },
    [microLabApi, sessionHandle],
  );

  const getStudySweepFmrMap = useCallback(
    async (poolId: string, local: boolean, signal?: AbortSignal): Promise<DecodedFmrMap | null> => {
      if (!microLabApi?.getStudySweepFmrMap || (!local && !sessionHandle)) return null;
      const result = await microLabApi.getStudySweepFmrMap(local ? null : sessionHandle, poolId, signal);
      return result.status === "ready" ? result.data : null;
    },
    [microLabApi, sessionHandle],
  );

  const cancelStudySweepRun = useCallback(
    async (poolId: string, local = false): Promise<StudySweepDagRunResponse | null> => {
      if (!microLabApi?.cancelStudySweepRun || (!local && !sessionHandle)) return null;
      setBusyAction(`sweep-cancel:${poolId}`);
      setError(null);
      try {
        return await microLabApi.cancelStudySweepRun(local ? null : sessionHandle, poolId);
      } catch (cause) {
        const msg = cause instanceof Error ? microLabMessage(cause.message) : "Failed to cancel the sweep.";
        setError(msg);
        toast.error("Study sweep cancellation rejected", msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [microLabApi, sessionHandle],
  );

  const retryStudySweepCases = useCallback(
    async (
      poolId: string,
      req: RetryStudySweepCasesRequest,
      local = false,
    ): Promise<StudySweepDagRunResponse | null> => {
      if (!microLabApi?.retryStudySweepCases || (!local && !sessionHandle)) {
        setError("Sign in to MicroLab before retrying failed sweep cases.");
        return null;
      }
      setBusyAction(`sweep-retry:${poolId}`);
      setError(null);
      try {
        const run = await microLabApi.retryStudySweepCases(local ? null : sessionHandle, poolId, req);
        toast.success(
          "Retrying failed sweep cases",
          `Queued selective retry pool ${run.pool_id} (${run.pool.total_tasks} shards).`,
        );
        return run;
      } catch (cause) {
        const msg = cause instanceof Error ? microLabMessage(cause.message) : "Failed to retry sweep cases.";
        setError(msg);
        toast.error("Study sweep retry rejected", msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [microLabApi, sessionHandle],
  );

  const effectivePolicy = state?.policy ?? createDefaultRemoteEnginePolicy(catalog);

  return {
    microLabEnabled,
    signedIn: Boolean(microLabEnabled && microLabSession.account && sessionHandle),
    username: microLabSession.account?.username ?? state?.auth_preflight.username ?? null,
    hostTokenSaved:
      microLabSession.hostTokenSaved || Boolean(state?.auth_preflight.host_token_saved),
    sessionHandle,
    receivedAt,
    catalog,
    state,
    policy: effectivePolicy,
    reservations: state?.reservations ?? [],
    runs: state?.runs ?? [],
    cacheStats: state?.cache_stats ?? { entries: 0, total_bytes: 0, hit_count: 0, saved_bytes: 0 },
    canonicalPythonSnippet: state?.canonical_python_snippet ?? "",
    loading,
    busyAction,
    error: error ?? loadError,
    refresh,
    updatePolicy,
    createReservation,
    controlReservation,
    controlRun,
    planStudySweep,
    launchStudySweep,
    getStudySweepRun,
    getStudySweepFmrMap,
    cancelStudySweepRun,
    retryStudySweepCases,
  };
}

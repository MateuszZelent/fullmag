"use client";

import { useCallback, useEffect, useState } from "react";

import type {
  ComputeStageRoutingCatalog,
  CreateHybridRunRequest,
  CreateReservationRequest,
  HybridExecutionPlan,
  HybridRunControlAction,
  HybridRunDetail,
  PlanDagRequest,
  RemoteEnginePolicy,
  RemoteEngineStateResource,
  ReservationControlRequest,
  ReservedEngineLease,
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

export interface UseRemoteEngineOptions {
  readonly enabled?: boolean;
  readonly pollActive?: boolean;
}

export function useRemoteEngine(options: UseRemoteEngineOptions = {}) {
  const { enabled = true, pollActive = false } = options;
  const kernel = useKernel();
  const microLabEnabled = useMicroLabEnabled();
  const microLabApi = kernel.api?.microLab;
  const microLabSession = useMicroLabSession(microLabApi);

  const [catalog, setCatalog] = useState<ComputeStageRoutingCatalog>(FALLBACK_STAGE_CATALOG);
  const [state, setState] = useState<RemoteEngineStateResource | null>(null);
  const [plan, setPlan] = useState<HybridExecutionPlan | null>(null);
  const [activeRunDetail, setActiveRunDetail] = useState<HybridRunDetail | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const remoteEngineApi = microLabApi?.remoteEngine;
  const sessionHandle = microLabEnabled ? getMicroLabSessionHandle(microLabApi) : null;

  const fetchSnapshot = useCallback(
    async (signal?: AbortSignal) => {
      if (!remoteEngineApi) return;
      try {
        const [cat, st] = await Promise.all([
          remoteEngineApi.catalog(signal).catch(() => FALLBACK_STAGE_CATALOG),
          remoteEngineApi.state(sessionHandle ?? undefined, signal),
        ]);
        if (signal?.aborted) return;
        setCatalog(cat);
        setState(st);
        setError(null);
      } catch (cause) {
        if (signal?.aborted) return;
        setError(
          cause instanceof Error
            ? cause.message
            : "Unable to load Compute Engine state from local Fullmag host.",
        );
      } finally {
        if (!signal?.aborted) setLoading(false);
      }
    },
    [remoteEngineApi, sessionHandle],
  );

  const refresh = useCallback(
    async (signal?: AbortSignal) => {
      if (!remoteEngineApi) return;
      setLoading(true);
      await fetchSnapshot(signal);
    },
    [remoteEngineApi, fetchSnapshot],
  );

  useEffect(() => {
    if (!enabled || !remoteEngineApi) return;
    const controller = new AbortController();
    Promise.all([
      remoteEngineApi.catalog(controller.signal).catch(() => FALLBACK_STAGE_CATALOG),
      remoteEngineApi.state(sessionHandle ?? undefined, controller.signal),
    ])
      .then(([cat, st]) => {
        if (controller.signal.aborted) return;
        setCatalog(cat);
        setState(st);
        setError(null);
      })
      .catch((cause) => {
        if (controller.signal.aborted) return;
        setError(
          cause instanceof Error
            ? cause.message
            : "Unable to load Compute Engine state from local Fullmag host.",
        );
      });
    return () => controller.abort();
  }, [enabled, remoteEngineApi, sessionHandle, microLabSession.account?.username, microLabEnabled]);

  // Refresh active reservations or hybrid runs while they are in flight.
  const hasLiveActivity = Boolean(
    state?.reservations.some((r) => r.status === "provisioning" || r.status === "busy") ||
      state?.runs.some((r) => r.status === "running"),
  );

  useEffect(() => {
    if (!enabled || !pollActive || !hasLiveActivity) return;
    const id = window.setInterval(() => {
      void refresh();
    }, 3_500);
    return () => window.clearInterval(id);
  }, [enabled, pollActive, hasLiveActivity, refresh]);

  const updatePolicy = useCallback(
    async (policy: RemoteEnginePolicy): Promise<RemoteEngineStateResource | null> => {
      if (!remoteEngineApi) return null;
      setBusyAction("policy");
      setError(null);
      try {
        const next = await remoteEngineApi.updatePolicy(policy, sessionHandle ?? undefined);
        setState(next);
        return next;
      } catch (cause) {
        const msg = cause instanceof Error ? cause.message : "Failed to save Compute Engine policy.";
        setError(msg);
        toast.error("Compute Engine policy rejected", msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [remoteEngineApi, sessionHandle],
  );

  const createReservation = useCallback(
    async (req: CreateReservationRequest): Promise<ReservedEngineLease | null> => {
      if (!remoteEngineApi || !sessionHandle) {
        setError("Sign in to MicroLab before reserving a PCSS engine.");
        return null;
      }
      setBusyAction("reserve");
      setError(null);
      try {
        const lease = await remoteEngineApi.createReservation(sessionHandle, req);
        toast.success(
          `PCSS Reserved Engine queued: ${lease.name}`,
          `Time limit ${lease.time_limit} on ${lease.partition} (${lease.requested_device.toUpperCase()}).`,
        );
        await refresh();
        return lease;
      } catch (cause) {
        const msg = cause instanceof Error ? cause.message : "Failed to reserve PCSS engine.";
        setError(msg);
        toast.error("PCSS reservation failed", msg);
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
        setError("Sign in to MicroLab to manage PCSS reservations.");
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
            `Released PCSS reservation "${updated.name}"`,
            "Slurm allocation cancelled — grant billing stopped.",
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
        const msg = cause instanceof Error ? cause.message : "Reservation action failed.";
        setError(msg);
        toast.error("Reservation update failed", msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [remoteEngineApi, sessionHandle, refresh],
  );

  const planDag = useCallback(
    async (req: PlanDagRequest): Promise<HybridExecutionPlan | null> => {
      if (!remoteEngineApi) return null;
      try {
        const computed = await remoteEngineApi.planDag(req, sessionHandle ?? undefined);
        setPlan(computed);
        return computed;
      } catch (cause) {
        setError(cause instanceof Error ? cause.message : "Failed to compute hybrid DAG plan.");
        return null;
      }
    },
    [remoteEngineApi, sessionHandle],
  );

  const launchRun = useCallback(
    async (req: CreateHybridRunRequest): Promise<HybridRunDetail | null> => {
      if (!remoteEngineApi || !sessionHandle) {
        setError("Sign in to MicroLab before launching a hybrid PCSS run.");
        return null;
      }
      setBusyAction("run");
      setError(null);
      try {
        const detail = await remoteEngineApi.createRun(sessionHandle, req);
        setActiveRunDetail(detail);
        toast.success(
          `Hybrid run launched: ${detail.name}`,
          `${detail.stages.length} stage(s) scheduled (${detail.transfer_mode}).`,
        );
        await refresh();
        return detail;
      } catch (cause) {
        const msg = cause instanceof Error ? cause.message : "Failed to launch hybrid run.";
        setError(msg);
        toast.error("Hybrid run launch failed", msg);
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
        setActiveRunDetail(updated);
        await refresh();
        return updated;
      } catch (cause) {
        const msg = cause instanceof Error ? cause.message : "Hybrid run action failed.";
        setError(msg);
        return null;
      } finally {
        setBusyAction(null);
      }
    },
    [remoteEngineApi, sessionHandle, refresh],
  );

  const effectivePolicy = state?.policy ?? createDefaultRemoteEnginePolicy(catalog);

  return {
    microLabEnabled,
    signedIn: Boolean(microLabEnabled && microLabSession.account && sessionHandle),
    username: microLabSession.account?.username ?? state?.auth_preflight.username ?? null,
    hostTokenSaved:
      microLabSession.hostTokenSaved || Boolean(state?.auth_preflight.host_token_saved),
    sessionHandle,
    catalog,
    state,
    policy: effectivePolicy,
    reservations: state?.reservations ?? [],
    runs: state?.runs ?? [],
    cacheStats: state?.cache_stats ?? { entries: 0, total_bytes: 0, hit_count: 0, saved_bytes: 0 },
    canonicalPythonSnippet: state?.canonical_python_snippet ?? "",
    plan,
    activeRunDetail,
    loading,
    busyAction,
    error,
    refresh,
    updatePolicy,
    createReservation,
    controlReservation,
    planDag,
    launchRun,
    controlRun,
  };
}

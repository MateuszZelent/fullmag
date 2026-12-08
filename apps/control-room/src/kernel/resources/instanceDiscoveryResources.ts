"use client";

import { useCallback, useEffect, useRef } from "react";

import { PLATFORM_INSTANCES_PATH } from "../api/apiPaths";
import type { InstanceDiscoveryResource } from "../api/apiTypes";
import { useKernel } from "../KernelContext";

import type { ResourceResult } from "./resourceTypes";
import { useResource } from "./useResource";

/** Refresh cadence while instance status is on screen (Home or an instance tab). */
export const INSTANCE_DISCOVERY_REFRESH_MS = 5_000;
/** Upper bound on exponential backoff while background discovery is unavailable. */
export const INSTANCE_DISCOVERY_MAX_BACKOFF_MS = 30_000;

// Several components mount discovery at once (tab strip, frames, route sync).
// A forced refetch aborts the request in flight, so a visibility change must
// trigger one shared refresh, not one per consumer.
const SHARED_REFRESH_DEBOUNCE_MS = 1_000;
let lastSharedRefreshAtMs = Number.NEGATIVE_INFINITY;

function claimSharedRefresh(nowMs: number): boolean {
  if (nowMs - lastSharedRefreshAtMs < SHARED_REFRESH_DEBOUNCE_MS) return false;
  lastSharedRefreshAtMs = nowMs;
  return true;
}

function isAbortLikeError(error: unknown): boolean {
  return (
    (error instanceof DOMException && error.name === "AbortError") ||
    (error instanceof Error && error.name === "AbortError")
  );
}

export function computeInstanceDiscoveryDelayMs(
  consecutiveFailures: number,
): number {
  const failures = Math.max(0, Math.floor(consecutiveFailures));
  if (failures === 0) return INSTANCE_DISCOVERY_REFRESH_MS;
  const multiplier = 2 ** Math.min(failures, 4);
  return Math.min(
    INSTANCE_DISCOVERY_REFRESH_MS * multiplier,
    INSTANCE_DISCOVERY_MAX_BACKOFF_MS,
  );
}

export interface LiveInstanceDiscoveryContext {
  readonly activeAnalyzeTabId: string | null;
  readonly activeInstancePort: number | null;
  readonly activeRemoteId: string | null;
  readonly hasPreviewSelection: boolean;
  readonly homeOpen: boolean;
  readonly liveSessionCount: number;
  readonly openInstanceTabCount: number;
}

export function shouldPollInstanceDiscoveryLive(
  context: LiveInstanceDiscoveryContext,
): boolean {
  if (context.homeOpen || context.openInstanceTabCount > 0) return true;
  if (
    context.activeAnalyzeTabId !== null ||
    context.activeRemoteId !== null ||
    context.activeInstancePort !== null ||
    context.hasPreviewSelection
  ) {
    return false;
  }
  return context.liveSessionCount === 0;
}

export interface InstanceDiscoveryOptions {
  readonly enabled?: boolean;
  /**
   * Keep instance status current while it is on screen (one owner per page).
   * Otherwise discovery loads once and again when the page becomes visible,
   * so an idle workspace issues no requests.
   */
  readonly live?: boolean;
}

/**
 * Fullmag instances on this host (ADR 0069). Discovery runs in the backend, so
 * closed ports never reach the browser console.
 */
export function useInstanceDiscovery({
  enabled = true,
  live = false,
}: InstanceDiscoveryOptions = {}): ResourceResult<InstanceDiscoveryResource> {
  const { api } = useKernel();
  const consecutiveFailuresRef = useRef(0);
  const load = useCallback(
    async ({ signal }: { signal: AbortSignal }) => {
      try {
        const result = await api.platform.instances({ signal });
        consecutiveFailuresRef.current = 0;
        return result;
      } catch (error) {
        if (!isAbortLikeError(error)) {
          consecutiveFailuresRef.current = Math.min(
            consecutiveFailuresRef.current + 1,
            6,
          );
        }
        throw error;
      }
    },
    [api],
  );
  const resource = useResource<InstanceDiscoveryResource>({
    enabled,
    load,
    // Every discovery probes the whole port window; shared refreshes of the
    // page must not run it more often than the strip's own cadence.
    minRefetchIntervalMs: INSTANCE_DISCOVERY_REFRESH_MS,
    notifyOnError: false,
    retryPolicy: null,
    resolveRevision: () => null,
    resourceKey: PLATFORM_INSTANCES_PATH,
  });
  useEffect(() => {
    if (resource.status === "ready" && !resource.refreshError) {
      consecutiveFailuresRef.current = 0;
    }
  }, [resource.refreshError, resource.status]);
  const refetch = resource.refetch;
  useEffect(() => {
    if (!enabled) return;
    let timer: number | undefined;
    let disposed = false;

    const refreshVisible = () => {
      if (
        document.visibilityState === "visible" &&
        claimSharedRefresh(Date.now())
      ) {
        refetch();
      }
    };

    const scheduleNext = () => {
      if (!live || disposed) return;
      const delayMs = computeInstanceDiscoveryDelayMs(
        consecutiveFailuresRef.current,
      );
      timer = window.setTimeout(() => {
        refreshVisible();
        scheduleNext();
      }, delayMs);
    };

    const handleVisibilityChange = () => {
      if (document.visibilityState !== "visible") return;
      consecutiveFailuresRef.current = 0;
      refreshVisible();
      if (live) {
        if (timer !== undefined) window.clearTimeout(timer);
        scheduleNext();
      }
    };

    document.addEventListener("visibilitychange", handleVisibilityChange);
    scheduleNext();
    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", handleVisibilityChange);
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [enabled, live, refetch]);
  return resource;
}

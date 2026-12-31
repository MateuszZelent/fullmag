"use client";

import { useCallback } from "react";
import type { DecodedFmrMap } from "../api/codecs/fmrMapCodec";
import { useResource } from "./useResource";
import { useSessionScopedResourceKey } from "./useSessionScopedResourceKey";

export function useStudySweepFmrMapResource(
  poolId: string | null,
  completedShards: number,
  local: boolean,
  loadMap: (poolId: string, local: boolean, signal: AbortSignal) => Promise<DecodedFmrMap | null>,
) {
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(
    `study-sweep-fmr-map:${local ? "local" : "pcss"}:${poolId ?? "none"}:${completedShards}`,
  );
  const load = useCallback(({ signal }: { signal: AbortSignal }) => {
    if (!poolId) return Promise.resolve(null);
    return loadMap(poolId, local, signal);
  }, [poolId, local, loadMap]);
  return useResource({
    resourceKey,
    load,
    enabled: Boolean(poolId && sessionIdentity),
    notifyOnError: false,
    retryPolicy: null,
  });
}

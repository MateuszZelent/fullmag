"use client";

import { useCallback } from "react";

import { PLATFORM_OPENAPI_PATH } from "../api/apiPaths";
import type { ApiBuildIdentity } from "../api/buildIdentity";
import { useKernel } from "../KernelContext";
import { useResource } from "./useResource";

// The server publishes the stamp as an OpenAPI extension. Keep only the
// projection scoped to this API client. A manual refresh requests a new stamp.
export function usePlatformBuildIdentity() {
  const { api } = useKernel();
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) => api.platform.buildIdentity({ priority: "low", signal }),
    [api],
  );
  return useResource<ApiBuildIdentity | null>({
    resourceKey: PLATFORM_OPENAPI_PATH,
    enabled: typeof api.platform?.buildIdentity === "function",
    load,
    retryPolicy: null,
    notifyOnError: false,
    resolveRevision: (data) => data?.builtAtUtc ?? data?.sourceSnapshot ?? data?.gitCommit ?? null,
  });
}

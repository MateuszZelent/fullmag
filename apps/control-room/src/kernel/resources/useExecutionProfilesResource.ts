"use client";

import { useCallback } from "react";

import { PLATFORM_COMPUTE_PROFILES_PATH } from "../api/apiPaths";
import type { ExecutionProfileCatalogResource } from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import { useResource } from "./useResource";

/** Profile pages share one catalogue revision and one API instance scope. */
export function useExecutionProfilesResource() {
  const { api } = useKernel();
  const load = useCallback(async ({ signal }: { signal: AbortSignal }) => {
    const read = async (retry: boolean): Promise<ExecutionProfileCatalogResource> => {
      let page = await api.platform.computeProfiles({ limit: 100 }, { signal });
      const revision = page.revision;
      const total = page.total;
      if (total > 1024 || page.offset !== 0) throw new Error("Invalid profile catalogue size or offset.");
      const entries = [...page.entries];
      let offset = page.next_offset;
      while (offset != null) {
        if (offset <= page.offset || entries.length >= 1024) {
          throw new Error("The profile catalogue returned an invalid page sequence.");
        }
        try {
          page = await api.platform.computeProfiles({ limit: 100, offset, revision }, { signal });
        } catch (error) {
          if (retry && !signal.aborted && error instanceof Error && "status" in error && error.status === 409) {
            return read(false);
          }
          throw error;
        }
        if (page.revision !== revision) {
          if (retry && !signal.aborted) return read(false);
          throw new Error("The profile catalogue changed. Refresh to try again.");
        }
        if (page.offset !== offset || page.total !== total) throw new Error("The profile catalogue returned inconsistent pages.");
        entries.push(...page.entries);
        offset = page.next_offset;
      }
      if (entries.length !== total) throw new Error("The profile catalogue returned an incomplete version list.");
      return { ...page, offset: 0, next_offset: null, entries } satisfies ExecutionProfileCatalogResource;
    };
    return read(true);
  }, [api]);
  const resource = useResource({
    abortStaleInflight: true,
    load,
    resourceKey: PLATFORM_COMPUTE_PROFILES_PATH,
    resolveRevision: (catalog) => catalog.revision,
  });
  const findPublication = useCallback(async (intentId: string) => {
    const page = await api.platform.computeProfiles({ client_intent_id: intentId, limit: 1 });
    return page.entries[0] ?? null;
  }, [api]);
  return { ...resource, findPublication, scope: api.resourceCacheScope };
}

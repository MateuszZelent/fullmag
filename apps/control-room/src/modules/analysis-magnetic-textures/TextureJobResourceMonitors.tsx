"use client";

import { useEffect, useSyncExternalStore } from "react";

import { ANALYSIS_TEXTURES_JOB_PATH } from "@/kernel/api/apiPaths";
import type { TextureAnalysisJobStatusResourceV2 } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useResource } from "@/kernel/resources/useResource";
import { statusRefreshIntervalMs } from "@/kernel/realtime/communicationPolicy";

import type { ObservedTextureJob, TextureJobObserver } from "./textureJobObserver";

function TextureJobResourceMonitor({ job, observer }: {
  job: ObservedTextureJob;
  observer: TextureJobObserver;
}): null {
  const kernel = useKernel();
  const path = ANALYSIS_TEXTURES_JOB_PATH.replace("{job_id}", encodeURIComponent(job.job_id));
  const resourceKey = job.sessionScopeKey ? `${path}?texture_scope=${encodeURIComponent(job.sessionScopeKey)}` : path;
  const resource = useResource<TextureAnalysisJobStatusResourceV2>({
    resourceKey,
    revisionKey:path,
    load: ({signal}) => kernel.api.analysis.textures.getJob(job.job_id, {signal, sessionScopeKey:job.sessionScopeKey ?? undefined}),
    notifyOnError: false,
  });
  const {refetch} = resource;

  // An empty workspace has no session websocket to invalidate portable jobs.
  useEffect(() => {
    if (!job.sessionScopeKey?.startsWith("empty-texture=")) return;
    const timer = window.setInterval(refetch, statusRefreshIntervalMs());
    return () => window.clearInterval(timer);
  }, [job.sessionScopeKey, refetch]);

  // A socket reconnect can miss a terminal invalidation. Refresh once at the
  // transport boundary, using the same resource and client as the normal load.
  useEffect(() => {
    const connection = kernel.realtimeConnection;
    let previous = connection.getSnapshot().status;
    return connection.subscribe(() => {
      const next = connection.getSnapshot().status;
      if (next === "connected" && previous !== "connected") refetch();
      previous = next;
    });
  }, [kernel.realtimeConnection, refetch]);

  useEffect(() => {
    if (resource.error || resource.refreshError) {
      observer.fail(job.job_id, resource.error ?? resource.refreshError!, job.sessionScopeKey);
    } else if (resource.data) {
      observer.update(job.job_id, resource.data, job.sessionScopeKey);
    }
  }, [job.job_id, job.sessionScopeKey, observer, resource.data, resource.error, resource.refreshError]);

  return null;
}

export function TextureJobResourceMonitors({observer}: {observer: TextureJobObserver}) {
  const jobs = useSyncExternalStore(observer.subscribe, observer.getSnapshot, observer.getSnapshot);
  return jobs.map(job => <TextureJobResourceMonitor key={JSON.stringify([job.sessionScopeKey, job.job_id])} job={job} observer={observer} />);
}

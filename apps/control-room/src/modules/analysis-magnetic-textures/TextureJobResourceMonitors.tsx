"use client";

import { useEffect, useSyncExternalStore } from "react";

import { ANALYSIS_TEXTURES_JOB_PATH } from "@/kernel/api/apiPaths";
import type { TextureAnalysisJobAcceptedV2, TextureAnalysisJobStatusResourceV2 } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useResource } from "@/kernel/resources/useResource";

import type { TextureJobObserver } from "./textureJobObserver";

function TextureJobResourceMonitor({ job, observer }: {
  job: TextureAnalysisJobAcceptedV2;
  observer: TextureJobObserver;
}): null {
  const kernel = useKernel();
  const resourceKey = ANALYSIS_TEXTURES_JOB_PATH.replace("{job_id}", encodeURIComponent(job.job_id));
  const resource = useResource<TextureAnalysisJobStatusResourceV2>({
    resourceKey,
    load: ({signal}) => kernel.api.analysis.textures.getJob(job.job_id, {signal}),
    notifyOnError: false,
  });
  const {refetch} = resource;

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
      observer.fail(job.job_id, resource.error ?? resource.refreshError!);
    } else if (resource.data) {
      observer.update(job.job_id, resource.data);
    }
  }, [job.job_id, observer, resource.data, resource.error, resource.refreshError]);

  return null;
}

export function TextureJobResourceMonitors({observer}: {observer: TextureJobObserver}) {
  const jobs = useSyncExternalStore(observer.subscribe, observer.getSnapshot, observer.getSnapshot);
  return jobs.map(job => <TextureJobResourceMonitor key={job.job_id} job={job} observer={observer} />);
}

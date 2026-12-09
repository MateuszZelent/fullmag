"use client";

import { useCallback, useEffect } from "react";

import { WORKSPACE_LIMITS_PATH } from "@/kernel/api/apiPaths";
import type { WorkspaceLimitChange, WorkspaceLimitsResource } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useResource } from "@/kernel/resources/useResource";
import {
  useCpuTelemetryResource,
  useGpuTelemetryResource,
} from "@/kernel/resources/studyRuntimeResources";
import { LimitsBudgetPanel } from "@/shared/domain/limits/LimitsBudgetPanel";
import { Button } from "@/shared/ui/Button";

const TELEMETRY_REFRESH_MS = 5_000;
const MIB = 1024 * 1024;

function availableBytes(total: number, used: number): number | null {
  if (!Number.isFinite(total) || total <= 0 || !Number.isFinite(used) || used < 0 || used > total) {
    return null;
  }
  return Math.round((total - used) * MIB);
}

export function WorkspaceLimitsSettings() {
  const { api, resources } = useKernel();
  const load = useCallback(({ signal }: { signal: AbortSignal }) => (
    api.workspace.limits({ signal })
  ), [api]);
  const policy = useResource<WorkspaceLimitsResource>({
    resourceKey: WORKSPACE_LIMITS_PATH,
    load,
    resolveRevision: (data) => data.revision,
  });
  const cpu = useCpuTelemetryResource();
  const gpu = useGpuTelemetryResource();
  const reload = policy.refetch;
  const refreshCpu = cpu.refetch;
  const refreshGpu = gpu.refetch;

  useEffect(() => {
    const refreshVisible = () => {
      if (document.visibilityState === "visible") {
        reload();
        refreshCpu();
        refreshGpu();
      }
    };
    const timer = window.setInterval(refreshVisible, TELEMETRY_REFRESH_MS);
    document.addEventListener("visibilitychange", refreshVisible);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", refreshVisible);
    };
  }, [reload, refreshCpu, refreshGpu]);

  const policyRevision = policy.data?.revision;
  const onChange = useCallback(async (change: WorkspaceLimitChange) => {
    if (policyRevision === undefined) {
      throw new Error("The current workspace policy is unavailable.");
    }
    try {
      const updated = await api.workspace.updateLimits({
        expected_revision: policyRevision,
        changes: [change],
      });
      resources.invalidate(WORKSPACE_LIMITS_PATH, updated.revision);
    } catch (error) {
      reload();
      throw error;
    }
  }, [api, policyRevision, resources, reload]);

  if (!policy.data) {
    return policy.error ? (
      <div role="alert">
        <p>Workspace limits could not be loaded.</p>
        <Button type="button" onClick={reload} size="sm" variant="secondary">Try again</Button>
      </div>
    ) : <p role="status">Loading workspace limits…</p>;
  }

  return (
    <LimitsBudgetPanel
      policy={policy.data}
      capacity={{
        storageFreeBytes: policy.data.storage_free_bytes ?? null,
        ramFreeBytes: cpu.data?.status === "available"
          ? availableBytes(cpu.data.memory_total_mb, cpu.data.memory_used_mb)
          : null,
        gpus: gpu.data?.status === "available"
          ? gpu.data.devices.map((device) => ({
            deviceIndex: device.index,
            name: device.name,
            freeBytes: availableBytes(device.memory_total_mb, device.memory_used_mb),
          }))
          : [],
      }}
      onChange={onChange}
    />
  );
}

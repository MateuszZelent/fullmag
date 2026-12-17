"use client";

import { Monitor, Server } from "lucide-react";

import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { isEngineRunActive } from "@/kernel/resources/computeEngineStore";
import { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { useIsRemoteBackend } from "@/kernel/runtime/useRuntimeContext";

import { matchesAllocation } from "./allocationRules";
import { forSession, summarizeActiveComputeChip } from "./computeEngineModel";

export interface ComputeEngineStatusChipProps {
  readonly onOpen: () => void;
}

export function ComputeEngineStatusChip(props: ComputeEngineStatusChipProps) {
  const enabled = useMicroLabEnabled();
  const remote = useIsRemoteBackend();
  return enabled && !remote ? <ActiveComputeChip {...props} /> : null;
}

function chipState(engine: ReturnType<typeof useRemoteEngine>, sessionId?: string) {
  if (engine.error) return { label: "Engine unavailable", tone: "warn" };
  if (!engine.state) return { label: "Compute Engine", tone: "local" };
  const run = engine.runs.find(r => r.workspace_project_id === sessionId);
  if (run?.status === "failed") return { label: "Run failed", tone: "warn" };
  if (run?.status === "cancelling") return { label: "Stopping…", tone: "remote" };
  if (run && isEngineRunActive(run.status)) {
    return { label: "Computing · " + run.completed_stages + "/" + run.total_stages, tone: "remote" };
  }
  const policy = forSession(engine.policy, sessionId);
  const lease = engine.reservations.find(r =>
    matchesAllocation(r, policy.pcss_defaults, engine.receivedAt, sessionId));
  return summarizeActiveComputeChip(true, engine.signedIn, policy, lease?.status ?? null);
}

function ActiveComputeChip({ onOpen }: ComputeEngineStatusChipProps) {
  const engine = useRemoteEngine({ pollActive: true });
  const sessionId = useSessionResourceIdentity()?.sessionId;
  const { label, tone } = chipState(engine, sessionId);
  const Icon = tone === "local" ? Monitor : Server;
  return (
    <button type="button" className={"fm-compute-engine-chip fm-compute-engine-chip--" + tone}
      data-action="open-compute-engine" data-engine-tone={tone}
      title="Compute Engine · Ctrl+Shift+E" aria-label={"Compute Engine · " + label}
      onClick={onOpen}>
      <span className="fm-compute-engine-chip__dot" aria-hidden />
      <Icon size={12} aria-hidden />
      <span aria-live="polite">{label}</span>
    </button>
  );
}

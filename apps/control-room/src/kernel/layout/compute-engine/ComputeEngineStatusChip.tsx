"use client";

import { Monitor, Server } from "lucide-react";

import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { isEngineRunActive } from "@/kernel/resources/computeEngineStore";
import { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { useIsRemoteBackend } from "@/kernel/runtime/useRuntimeContext";

import { forSession, summarizeActiveComputeChip } from "./computeEngineModel";

export interface ComputeEngineStatusChipProps {
  readonly onOpen: () => void;
}

export function ComputeEngineStatusChip(props: ComputeEngineStatusChipProps) {
  const enabled = useMicroLabEnabled();
  const remote = useIsRemoteBackend();
  return enabled && !remote ? <ActiveComputeChip {...props} /> : null;
}

function ActiveComputeChip({ onOpen }: ComputeEngineStatusChipProps) {
  const engine = useRemoteEngine({ pollActive: true });
  const sessionId = useSessionResourceIdentity()?.sessionId;
  const policy = forSession(engine.policy, sessionId);
  const lease = engine.reservations.find(r =>
    r.project_id === policy.pcss_defaults.project_id && r.partition === policy.pcss_defaults.partition &&
    ["ready", "busy", "provisioning"].includes(r.status));
  const summary = summarizeActiveComputeChip(true, engine.signedIn, policy, lease?.status ?? null);
  const run = engine.runs.find(r => r.workspace_project_id === sessionId);
  const active = run && isEngineRunActive(run.status);
  const tone = engine.error || run?.status === "failed" ? "warn" : active ? "remote" : summary.tone;
  const label = engine.error ? "Engine unavailable"
    : !engine.state ? "Compute Engine"
    : run?.status === "failed" ? "Run failed"
    : run?.status === "cancelling" ? "Stopping…"
    : active ? "Computing · " + run.completed_stages + "/" + run.total_stages
    : summary.label;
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

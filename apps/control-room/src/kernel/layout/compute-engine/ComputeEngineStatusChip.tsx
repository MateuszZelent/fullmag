"use client";

import { Monitor, Server } from "lucide-react";

import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { isEngineRunActive } from "@/kernel/resources/computeEngineStore";
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { useIsRemoteBackend } from "@/kernel/runtime/useRuntimeContext";

import { matchesAllocation } from "./allocationRules";
import { extractActiveSweepLoopFromScene, forSession, summarizeActiveComputeChip, unconfirmedRunLabel } from "./computeEngineModel";

export interface ComputeEngineStatusChipProps {
  readonly onOpen: () => void;
}

export function ComputeEngineStatusChip(props: ComputeEngineStatusChipProps) {
  const enabled = useMicroLabEnabled();
  const remote = useIsRemoteBackend();
  if (remote) return null;
  return enabled ? <ActiveComputeChip {...props} /> : <LocalSweepChip {...props} />;
}

function LocalSweepChip({ onOpen }: ComputeEngineStatusChipProps) {
  const identity = useSessionResourceIdentity();
  const scene = useSceneResource({ enabled: Boolean(identity) });
  if (!identity || !extractActiveSweepLoopFromScene(scene.data)) return null;
  return <ComputeChip onOpen={onOpen} label="Local sweep" tone="local" />;
}

function chipState(engine: ReturnType<typeof useRemoteEngine>, sessionId?: string) {
  if (engine.error) return { label: "Engine unavailable", tone: "warn" };
  if (!engine.state) return { label: "Compute Engine", tone: "local" };
  if (sessionId && engine.state.locked_sessions?.includes(sessionId)) {
    return { label: "MicroLab · Check account", tone: "warn" };
  }
  const run = engine.runs.find(r => r.workspace_project_id === sessionId);
  if (run?.status === "failed") return { label: unconfirmedRunLabel(run) ?? "Run failed", tone: "warn" };
  if (run?.status === "cancelling") return { label: "Stopping…", tone: "remote" };
  if (run && isEngineRunActive(run.status)) {
    if (run.current_stage_status === "syncing") return { label: "Transferring files", tone: "remote" };
    if (run.current_stage_status === "provisioning") {
      return { label: run.runner_id ? "Runner · Queued" : "Waiting for MicroLab", tone: "remote" };
    }
    if (run.runner_id && run.current_stage_status === "pending") return { label: "Preparing study", tone: "remote" };
    return { label: "Computing · " + run.completed_stages + "/" + run.total_stages, tone: "remote" };
  }
  const saved = sessionId ? engine.state.session_policies?.[sessionId] : undefined;
  const policy = forSession(saved ?? engine.policy, sessionId);
  const lease = policy.runner_id ? undefined : engine.reservations.find(r =>
    matchesAllocation(r, policy.pcss_defaults, engine.receivedAt, sessionId));
  return summarizeActiveComputeChip(true, engine.signedIn, policy, lease?.status ?? null);
}

function ActiveComputeChip({ onOpen }: ComputeEngineStatusChipProps) {
  const engine = useRemoteEngine({ pollActive: true });
  const sessionId = useSessionResourceIdentity()?.sessionId;
  const { label, tone } = chipState(engine, sessionId);
  return <ComputeChip onOpen={onOpen} label={label} tone={tone} shortcut />;
}

function ComputeChip({ onOpen, label, tone, shortcut }: ComputeEngineStatusChipProps & {
  readonly label: string;
  readonly tone: string;
  readonly shortcut?: boolean;
}) {
  const Icon = tone === "local" ? Monitor : Server;
  return (
    <button type="button" className={"fm-compute-engine-chip fm-compute-engine-chip--" + tone}
      data-action="open-compute-engine" data-engine-tone={tone}
      title={shortcut ? "Compute Engine · Ctrl+Shift+E" : "Compute Engine · Local sweep"} aria-label={"Compute Engine · " + label}
      onClick={onOpen}>
      <span className="fm-compute-engine-chip__dot" aria-hidden />
      <Icon size={12} aria-hidden />
      <span aria-live="polite">{label}</span>
    </button>
  );
}

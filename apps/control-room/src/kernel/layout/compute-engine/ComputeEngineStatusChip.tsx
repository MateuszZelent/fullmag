"use client";

import { Server } from "lucide-react";

import { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";

import { formatMinutesAsLabel, summarizeActiveComputeChip } from "./computeEngineModel";

export interface ComputeEngineStatusChipProps {
  readonly onOpen: () => void;
}

export function ComputeEngineStatusChip({ onOpen }: ComputeEngineStatusChipProps) {
  const engine = useRemoteEngine({ enabled: true, pollActive: true });
  const activeLease = engine.reservations.find(
    (r) => r.status === "ready" || r.status === "busy" || r.status === "provisioning",
  );
  const activeLeaseLabel = activeLease
    ? `PCSS ${formatMinutesAsLabel(activeLease.duration_minutes).split(" ")[0]}`
    : null;
  const summary = summarizeActiveComputeChip(
    engine.microLabEnabled,
    engine.signedIn,
    engine.policy,
    activeLeaseLabel,
  );

  return (
    <button
      type="button"
      className={`fm-compute-engine-chip fm-compute-engine-chip--${summary.tone}`}
      data-action="open-compute-engine"
      data-engine-tone={summary.tone}
      title="Configure Compute Engine (Simulation → Compute Engine…, Ctrl+Shift+E)"
      onClick={onOpen}
    >
      <span className="fm-compute-engine-chip__dot" aria-hidden="true" />
      <Server size={12} aria-hidden="true" />
      <span>{summary.label}</span>
    </button>
  );
}

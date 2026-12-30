"use client";

import type { JSX } from "react";
import { Compass } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { TopologicalChargeDataset } from "../topologicalChargeInstanceModel";

export interface TopologicalChargeWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly dataset?: TopologicalChargeDataset | null;
  readonly onCompute?: () => void;
}

export function TopologicalChargeWorkspace({
  dataset,
  onCompute,
}: TopologicalChargeWorkspaceProps): JSX.Element {
  if (!dataset) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.topological-charge">
        <EmptyState
          icon={<Compass size={22} />}
          heading="Topological Charge"
          description="Select a spatial trajectory or portable fullmag.skyrmion.v1 report to inspect Q(t), thickness profile Q(z), and TopologicalChargeTrust."
          action={
            onCompute ? (
              <Button variant="primary" size="sm" onClick={onCompute}>
                Compute Topological Charge
              </Button>
            ) : undefined
          }
        />
      </div>
    );
  }

  return (
    <div
      className="fm-analysis-plots"
      data-module="analysis.topological-charge"
      style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}
    >
      <Badge variant={dataset.trust === "qualified" ? "success" : "warning"}>
        Trust: {dataset.trust}
      </Badge>
      <Badge variant="accent">
        Q_top mean: {dataset.meanQTop !== null ? dataset.meanQTop.toFixed(4) : "n/a"}
      </Badge>
      <Badge variant="secondary">
        {dataset.validSampleCount} valid / {dataset.gapCount} gaps
      </Badge>
      <Badge variant={dataset.qZProfileAvailable ? "success" : "secondary"}>
        {dataset.qZProfileAvailable ? "Q(z) profile ready" : "Q(z) unavailable"}
      </Badge>
    </div>
  );
}

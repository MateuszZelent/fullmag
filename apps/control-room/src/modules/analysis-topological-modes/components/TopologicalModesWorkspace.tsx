"use client";

import type { JSX } from "react";
import { Orbit } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { TopologicalModesDataset } from "../topologicalModesInstanceModel";

export interface TopologicalModesWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly dataset?: TopologicalModesDataset | null;
  readonly blockedReason?: string | null;
  readonly onCompute?: () => void;
}

export function TopologicalModesWorkspace({
  dataset,
  blockedReason,
  onCompute,
}: TopologicalModesWorkspaceProps): JSX.Element {
  if (!dataset) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.topological-modes">
        <EmptyState
          icon={<Orbit size={22} />}
          heading="Topological Modes"
          description={
            blockedReason ??
            "Select eigenmode, driven-response, or trajectory field slices to unwrap polar (r, phi) harmonics, classify f(n_r, m) multiplets, circular dichroism, Verba-Korber damping, 3MS bicoherence, and Floquet stability."
          }
          action={
            onCompute ? (
              <Button
                variant="primary"
                size="sm"
                disabled={Boolean(blockedReason)}
                disabledReason={blockedReason ?? null}
                onClick={onCompute}
              >
                Classify Topological Modes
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
      data-module="analysis.topological-modes"
      style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}
    >
      <Badge variant="accent">{dataset.modes.length} modes</Badge>
      <Badge variant="success">{dataset.multipletSummary.doublets.length} doublets</Badge>
      <Badge variant="warning">
        Hybrid: {dataset.multipletSummary.hybridUnclassifiedModes.length}
      </Badge>
      {dataset.bicoherenceAudit && (
        <Badge variant="secondary">
          3MS candidates · {dataset.bicoherenceAudit.selectionRuleCandidates.length} selection-rule ·{" "}
          {dataset.bicoherenceAudit.phaseCoupledCandidates.length} phase-coupled ·{" "}
          {dataset.bicoherenceAudit.commonDriveRejectedChannels.length} RF-rejected ·{" "}
          {dataset.bicoherenceAudit.unverifiedCandidates.length} unverified
        </Badge>
      )}
    </div>
  );
}

"use client";

import type { JSX } from "react";
import { GitCompare } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { ModeOverlapResult } from "../modeOverlapModel";

export interface ModeOverlapWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly result?: ModeOverlapResult | null;
}

export function ModeOverlapWorkspace({ result }: ModeOverlapWorkspaceProps): JSX.Element {
  if (!result) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.mode-overlap">
        <EmptyState
          icon={<GitCompare size={22} />}
          heading="Mode Overlap"
          description="Select two eigenmodes sharing a verified mesh/grid topology to compute their Hermitian spatial overlap |⟨m_A | W | m_B⟩|."
        />
      </div>
    );
  }
  if (!result.ok) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.mode-overlap">
        <EmptyState
          icon={<GitCompare size={22} />}
          heading="Mode Overlap Blocked"
          description={result.message}
        />
      </div>
    );
  }
  return (
    <div
      className="fm-analysis-plots"
      data-module="analysis.mode-overlap"
      style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}
    >
      <Badge variant="accent">
        |⟨{result.modeAId} | {result.modeBId}⟩| = {result.overlapMagnitude.toFixed(4)}
      </Badge>
      <Badge variant="secondary">|overlap|² = {result.overlapSquared.toFixed(4)}</Badge>
      <Badge variant="default">
        Δf = {(result.frequencyDeltaHz * 1e-9).toFixed(3)} GHz
      </Badge>
    </div>
  );
}

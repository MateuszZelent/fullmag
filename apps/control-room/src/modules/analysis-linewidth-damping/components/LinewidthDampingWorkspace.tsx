"use client";

import type { JSX } from "react";
import { TrendingUp } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { LinewidthDampingFitAssessment } from "../linewidthDampingModel";

export interface LinewidthDampingWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly assessment?: LinewidthDampingFitAssessment | null;
}

export function LinewidthDampingWorkspace({
  assessment,
}: LinewidthDampingWorkspaceProps): JSX.Element {
  if (!assessment || !assessment.ok) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.linewidth-damping">
        <EmptyState
          icon={<TrendingUp size={22} />}
          heading="Linewidth & Damping"
          description={
            assessment?.blockedReason ??
            "Bind resonance linewidth series Δf(f) from FMR & Resonance or a Parameter Sweep Map to extract Gilbert damping α and inhomogeneous broadening Δf₀."
          }
        />
      </div>
    );
  }

  return (
    <div
      className="fm-analysis-plots"
      data-module="analysis.linewidth-damping"
      style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
        <Badge variant="accent">α = {assessment.alpha?.toExponential(3)}</Badge>
        <Badge variant="secondary">
          Δf₀ = {((assessment.deltaF0Hz ?? 0) * 1e-6).toFixed(2)} MHz
        </Badge>
        <Badge variant="default">R² = {assessment.rSquared?.toFixed(4)}</Badge>
        <Badge variant="default">{assessment.pointCount} points ({assessment.definitionUsed})</Badge>
      </div>
      {assessment.warnings.length > 0 && (
        <div
          role="status"
          style={{
            padding: "var(--fm-space-2) var(--fm-space-3)",
            border: "1px solid var(--fm-warning)",
            borderRadius: "var(--fm-radius-md)",
            background: "var(--fm-bg-surface)",
            color: "var(--fm-warning-text)",
            fontSize: "var(--fm-font-size-xs)",
          }}
        >
          {assessment.warnings.join(" ")}
        </div>
      )}
    </div>
  );
}

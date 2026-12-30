"use client";

import type { JSX } from "react";
import { Waves } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { SpaceTimeFftPublishedOutput } from "../spaceTimeFftModel";

export interface SpaceTimeFftWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly output?: SpaceTimeFftPublishedOutput | null;
  readonly onCompute?: () => void;
}

export function SpaceTimeFftWorkspace({
  output,
  onCompute,
}: SpaceTimeFftWorkspaceProps): JSX.Element {
  if (!output) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.space-time-fft">
        <EmptyState
          icon={<Waves size={22} />}
          heading="Space-Time FFT"
          description="Configure Target scope, time/space windows, zero-padding, and k-axis orientation in the Inspector, then press Compute to produce S(k, f) or S(kx, ky, f)."
          action={
            onCompute ? (
              <Button variant="primary" size="sm" onClick={onCompute}>
                Compute Space-Time FFT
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
      data-module="analysis.space-time-fft"
      style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
        <Badge variant="accent">
          {output.outputKind === "dsf_3d" ? "S(kx, ky, f)" : "S(k, f)"}
        </Badge>
        <Badge variant="secondary">
          {output.frequenciesHz.length} freq bins · {output.k1AxisRadPerM.length} k₁ bins
          {output.hasTwoWavevectorAxes ? ` × ${output.k2AxisRadPerM.length} k₂ bins` : ""}
        </Badge>
        <Badge variant="default">Target: {output.appliedTargetScope.kind}</Badge>
      </div>
    </div>
  );
}

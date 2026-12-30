"use client";

import type { JSX } from "react";
import { AudioWaveform } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { StftPublishedOutput } from "../stftModel";

export interface StftWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly output?: StftPublishedOutput | null;
  readonly onCompute?: () => void;
}

export function StftWorkspace({ output, onCompute }: StftWorkspaceProps): JSX.Element {
  if (!output) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.stft">
        <EmptyState
          icon={<AudioWaveform size={22} />}
          heading="Spectrogram STFT"
          description="Set Target scope, STFT window length, hop, and window function in the Inspector, then press Compute."
          action={
            onCompute ? (
              <Button variant="primary" size="sm" onClick={onCompute}>
                Compute Spectrogram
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
      data-module="analysis.stft"
      style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
        <Badge variant="accent">STFT P(t, f)</Badge>
        <Badge variant="secondary">
          {output.timesS.length} time slices × {output.frequenciesHz.length} frequency bins
        </Badge>
        <Badge variant="default">Target: {output.appliedTargetScope.kind}</Badge>
      </div>
    </div>
  );
}

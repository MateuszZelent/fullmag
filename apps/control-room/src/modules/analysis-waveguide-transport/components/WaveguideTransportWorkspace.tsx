"use client";

import type { JSX } from "react";
import { Route } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { WaveguideTransportDataset } from "../waveguideTransportInstanceModel";

export interface WaveguideTransportWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly dataset?: WaveguideTransportDataset | null;
  readonly blockedReason?: string | null;
  readonly onCompute?: () => void;
}

export function WaveguideTransportWorkspace({
  dataset,
  blockedReason,
  onCompute,
}: WaveguideTransportWorkspaceProps): JSX.Element {
  if (!dataset) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.waveguide-transport">
        <EmptyState
          icon={<Route size={22} />}
          heading="Waveguide Transport"
          description={
            blockedReason ??
            "Select waveguide trajectory fields or monitors to evaluate curvilinear (s, u) motion, edge clearance, GLS Hall angle, T_ba/R_ba scattering, and protocols W0-W5."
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
                Compute Waveguide Transport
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
      data-module="analysis.waveguide-transport"
      style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}
    >
      <Badge variant="accent">Protocol {dataset.activeProtocol}</Badge>
      <Badge variant={dataset.hallAngle.glsQualified ? "success" : "warning"}>
        GLS Hall: {dataset.hallAngle.glsQualified ? "Qualified" : "Unqualified"}
      </Badge>
      <Badge variant={dataset.scatteringDiagnostics.conditionCheckPassed ? "success" : "danger"}>
        T/R Cond: {dataset.scatteringDiagnostics.conditionCheckPassed ? "OK" : "Ill-conditioned"}
      </Badge>
      {dataset.edgeCollisionRisk && <Badge variant="warning">Low edge clearance</Badge>}
    </div>
  );
}

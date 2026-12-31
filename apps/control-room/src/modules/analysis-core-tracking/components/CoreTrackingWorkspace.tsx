"use client";

import type { JSX } from "react";
import { Crosshair } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { CoreTrackingDataset } from "../coreTrackingInstanceModel";

export interface CoreTrackingWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly dataset?: CoreTrackingDataset | null;
  readonly onCompute?: () => void;
  readonly onFitThiele?: () => void;
}

export function CoreTrackingWorkspace({
  dataset,
  onCompute,
  onFitThiele,
}: CoreTrackingWorkspaceProps): JSX.Element {
  if (!dataset) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.core-tracking">
        <EmptyState
          icon={<Crosshair size={22} />}
          heading="Core Tracking"
          description="Select a trajectory source, live texture monitor, or fullmag.skyrmion.v1 report, configure tracking parameters in the Inspector, and press Compute."
          action={
            onCompute ? (
              <Button variant="primary" size="sm" onClick={onCompute}>
                Compute Core Tracking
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
      data-module="analysis.core-tracking"
      style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}
    >
      <Badge variant="accent">{dataset.tracks.length} tracks</Badge>
      <Badge variant="secondary">{dataset.events.length} events</Badge>
      {!dataset.hasSavedFieldFrames && (
        <Badge variant="warning">No spatial field frames</Badge>
      )}
      {dataset.thieleAssessment && (
        <Badge
          variant={
            dataset.thieleAssessment.status === "calibrated_full" ? "success" : "warning"
          }
        >
          Thiele: {dataset.thieleAssessment.status}
        </Badge>
      )}
      {dataset.liveSubscription?.connected && (
        <Badge variant="success">Live rev {dataset.liveSubscription.lastRevision}</Badge>
      )}
      {onFitThiele && (
        <Button variant="secondary" size="sm" onClick={onFitThiele}>
          Fit Thiele
        </Button>
      )}
    </div>
  );
}

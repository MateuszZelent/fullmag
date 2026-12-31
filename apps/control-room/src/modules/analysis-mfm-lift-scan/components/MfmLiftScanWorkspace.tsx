"use client";

import type { JSX } from "react";
import { ScanLine } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type {
  MfmLiftScanCapabilityState,
  OpenedMfmScanResult,
} from "../mfmLiftScanInstanceModel";

export interface MfmLiftScanWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly capabilities?: MfmLiftScanCapabilityState;
  readonly result?: OpenedMfmScanResult | null;
  readonly onCompute?: () => void;
}

export function MfmLiftScanWorkspace({
  capabilities,
  result,
  onCompute,
}: MfmLiftScanWorkspaceProps): JSX.Element {
  if (!result) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.mfm-lift-scan">
        <EmptyState
          icon={<ScanLine size={22} />}
          heading="MFM Lift-Scan"
          description={
            capabilities?.computeBlockedReason ??
            "Configure tip lift height, dipole/monopole moment, and scan grid in the Inspector, then press Compute, or open a saved MFM scan artifact."
          }
          action={
            onCompute ? (
              <Button
                variant="primary"
                size="sm"
                disabled={capabilities ? !capabilities.canComputeLiveScan : false}
                disabledReason={capabilities?.computeBlockedReason ?? null}
                onClick={onCompute}
              >
                Compute MFM Lift-Scan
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
      data-module="analysis.mfm-lift-scan"
      style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}
    >
      <Badge variant="accent">
        {result.origin === "saved-artifact" ? "Saved MFM Scan (Read-Only)" : "Live MFM Lift-Scan"}
      </Badge>
      {result.artifactId && <Badge variant="secondary">{result.artifactId}</Badge>}
    </div>
  );
}

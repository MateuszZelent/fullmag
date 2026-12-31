"use client";

import type { JSX } from "react";
import { Layers } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { SweepMapRunResult } from "../sweepMapModel";

export interface SweepMapWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly result?: SweepMapRunResult | null;
  readonly onCompute?: () => void;
}

export function SweepMapWorkspace({ result, onCompute }: SweepMapWorkspaceProps): JSX.Element {
  if (!result || !result.ok) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.sweep-map">
        <EmptyState
          icon={<Layers size={22} />}
          heading="Parameter Sweep Map"
          description={
            result?.blockedReason ??
            "Select multiple sources, configure shared settings and per-item overrides in the Inspector, then press Compute."
          }
          action={
            onCompute ? (
              <Button variant="primary" size="sm" onClick={onCompute}>
                Run on Multiple Sources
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
      data-module="analysis.sweep-map"
      style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
        <Badge variant="accent">
          {result.sweepParameterName} ({result.canonicalUnitSi})
        </Badge>
        <Badge variant="secondary">{result.rows.length} series items</Badge>
        {result.gapItemIds.length > 0 && (
          <Badge variant="warning">{result.gapItemIds.length} gap(s)</Badge>
        )}
        {result.containsSyntheticPreview && (
          <Badge variant="danger">SYNTHETIC PREVIEW (blocked from export/comparison)</Badge>
        )}
      </div>

      {result.warnings.length > 0 && (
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
          {result.warnings.join(" ")}
        </div>
      )}
    </div>
  );
}

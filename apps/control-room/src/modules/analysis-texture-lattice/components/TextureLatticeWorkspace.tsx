"use client";

import type { JSX } from "react";
import { LayoutGrid } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { TextureLatticeDataset } from "../textureLatticeInstanceModel";

export interface TextureLatticeWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly dataset?: TextureLatticeDataset | null;
  readonly blockedReason?: string | null;
  readonly onCompute?: () => void;
}

export function TextureLatticeWorkspace({
  dataset,
  blockedReason,
  onCompute,
}: TextureLatticeWorkspaceProps): JSX.Element {
  if (!dataset) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.texture-lattice">
        <EmptyState
          icon={<LayoutGrid size={22} />}
          heading="Texture Lattice"
          description={
            blockedReason ??
            "Select a multi-core spatial trajectory source to compute Voronoi/Delaunay coordination, 5-7 defects, hexatic order psi_6, g(r), S_R(k), and collective modes."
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
                Compute Texture Lattice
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
      data-module="analysis.texture-lattice"
      style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}
    >
      <Badge variant="accent">{dataset.sites.length} sites</Badge>
      <Badge variant="secondary">|&lt;psi6&gt;| = {dataset.globalPsi6Abs.toFixed(3)}</Badge>
      <Badge variant="warning">5-7 pairs: {dataset.disclination57Pairs}</Badge>
      <Badge variant="secondary">Boundary excl: {dataset.boundaryExcludedCount}</Badge>
    </div>
  );
}

"use client";

import type { JSX } from "react";
import { FileText } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { ReportExportWorkspaceState } from "../reportExportInstanceModel";

export interface ReportExportWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly state?: ReportExportWorkspaceState | null;
  readonly onExportPptx?: () => void;
  readonly onCopyPython?: () => void;
}

export function ReportExportWorkspace({
  state,
  onExportPptx,
  onCopyPython,
}: ReportExportWorkspaceProps): JSX.Element {
  if (!state) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.report-export">
        <EmptyState
          icon={<FileText size={22} />}
          heading="Export Report (.pptx & Python)"
          description="Bind verified analysis outputs and revisions in the Inspector to build a 7-section 16:9 ECMA-376 presentation and reproducible Python script."
        />
      </div>
    );
  }

  const { bundle, lastReceipt } = state;
  const blockedReason = bundle.validation.valid
    ? null
    : bundle.validation.errors.join(" ");

  return (
    <div
      className="fm-analysis-plots"
      data-module="analysis.report-export"
      style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}
    >
      <Badge variant="accent">
        {bundle.manifest.includeSections.length} / 7 sections ({bundle.manifest.aspectRatio})
      </Badge>
      <Badge variant="secondary">{bundle.manifest.inputBindings.length} bound inputs</Badge>
      <Badge variant={bundle.validation.valid ? "success" : "danger"}>
        {bundle.validation.valid ? "Provenance verified" : "Validation blocked"}
      </Badge>
      {lastReceipt && (
        <Badge variant="success">
          Exported {lastReceipt.slide_count} slides
        </Badge>
      )}
      {onExportPptx && (
        <Button
          variant="primary"
          size="sm"
          disabled={!bundle.validation.valid}
          disabledReason={blockedReason}
          onClick={onExportPptx}
        >
          Export .pptx
        </Button>
      )}
      {onCopyPython && (
        <Button variant="secondary" size="sm" onClick={onCopyPython}>
          Copy Python
        </Button>
      )}
    </div>
  );
}

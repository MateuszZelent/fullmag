"use client";

import { ChartSpline } from "lucide-react";

import { ANALYZE_VIEWPORT_MODULE_ID } from "@/kernel/analysis";
import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import { homeView } from "@/kernel/layout/homeView";
import type { KernelApi } from "@/kernel/types";
import { Button } from "@/shared/ui/Button";

import type { ApiWorkspaceItem } from "../model/workspaceApiTypes";
import { OpenSavedRunForm } from "../OpenSavedRunForm";

export interface AnalyzeSectionProps {
  readonly kernel: KernelApi;
  readonly recentResults?: readonly ApiWorkspaceItem[];
}

/**
 * Dedicated Start Screen section for sessionless Analyze Studio postprocessing
 * (empty session, external simulation or sweep folder, standalone trajectory,
 * recent indexed result datasets, and durable saved runs).
 */
export function AnalyzeSection({ kernel, recentResults }: AnalyzeSectionProps) {
  const openEmptyAnalyzeStudio = () => {
    analyzeSessionTabs.openNew({
      mode: "empty-session",
      initialAnalysisState: { activeModuleId: "analysis.runs" },
    });
    kernel.layout?.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
    kernel.layout?.setFocusedSlot("viewport-main");
    homeView.close();
  };

  return (
    <>
      <header className="fm-start-page-head fm-start-page-head--analyze">
        <div className="fm-start-page-head__copy">
          <span className="fm-start-page-head__eyebrow fm-start-page-head__eyebrow--analyze">
            Offline &amp; Postprocessing
          </span>
          <h1>Analyze Studio</h1>
          <p>
            Inspect trajectories, dispersion maps, and multi-run parameter sweeps without starting a
            live solver session.
          </p>
        </div>
        <div className="fm-start-page-head__actions">
          <Button
            data-start-open-analyze-empty="true"
            onClick={openEmptyAnalyzeStudio}
            size="sm"
            type="button"
            variant="primary"
          >
            <ChartSpline aria-hidden="true" size={14} />
            <span>Open Analyze Studio (Empty Session)</span>
          </Button>
        </div>
      </header>

      <OpenSavedRunForm
        hideEmptySessionAction
        kernel={kernel}
        recentResults={recentResults}
      />
    </>
  );
}

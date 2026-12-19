"use client";

import type { KernelApi } from "@/kernel/types";
import type { ApiWorkspaceItem } from "../model/workspaceApiTypes";
import { EmptyAnalyzeSessionButton, OpenSavedRunForm } from "../OpenSavedRunForm";

export interface AnalyzeSectionProps {
  readonly kernel: KernelApi;
  readonly recentResults?: readonly ApiWorkspaceItem[];
}

export function AnalyzeSection({ kernel, recentResults }: AnalyzeSectionProps) {
  return (
    <>
      <header className="fm-start-page-head">
        <div className="fm-start-page-head__copy">
          <h1>Analyze Studio</h1>
          <p>Inspect and compare saved results without starting a solver.</p>
        </div>
        <div className="fm-start-page-head__actions">
          <EmptyAnalyzeSessionButton kernel={kernel} />
        </div>
      </header>
      <OpenSavedRunForm hideEmptySessionAction kernel={kernel} recentResults={recentResults} />
    </>
  );
}

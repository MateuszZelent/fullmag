"use client";

import { memo } from "react";

import type {
  AnalysisContextStore,
  AnalyzeModuleRegistry,
  DerivedDatasetRegistry,
} from "@/kernel/analysis";
import type { KernelApi } from "@/kernel/types";
import type { AnalysisFieldOverlayPhaseClock } from "@/kernel/visualization/AnalysisFieldOverlayPhaseClock";

import { AnalyzeStudioHost } from "./components/AnalyzeStudioHost";

export interface AnalysisPlotsViewProps {
  readonly kernel?: KernelApi | null;
  readonly store?: AnalysisContextStore;
  readonly registry?: AnalyzeModuleRegistry;
  readonly datasetRegistry?: DerivedDatasetRegistry;
  readonly phaseClock?: AnalysisFieldOverlayPhaseClock | null;
  readonly className?: string;
}

/**
 * Canonical `analysis-plots` viewport surface entrypoint.
 *
 * Delegates completely to the thin, physics-free `AnalyzeStudioHost`,
 * retiring the legacy dual-stack panels and read-only surface header.
 */
export const AnalysisPlotsView = memo(function AnalysisPlotsView({
  kernel = null,
  store,
  registry,
  datasetRegistry,
  phaseClock,
  className,
}: AnalysisPlotsViewProps) {
  return (
    <AnalyzeStudioHost
      className={className}
      datasetRegistry={datasetRegistry}
      kernel={kernel}
      phaseClock={phaseClock}
      registry={registry}
      store={store}
    />
  );
});

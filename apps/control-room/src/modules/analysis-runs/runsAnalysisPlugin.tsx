"use client";

import { Database } from "lucide-react";

import {
  analysisContextStore,
  openAnalyzeForSource,
  type AnalyzeModulePlugin,
  type AnalysisSource,
} from "@/kernel/analysis";

import { RunsCenterWorkspace } from "./components/RunsCenterWorkspace";
import { RUNS_RIGHT_TOOL_PANELS } from "./components/RunsRightToolPanels";
import { RunsSweepsLeftPanel } from "./components/RunsSweepsLeftPanel";

export const runsAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.runs",
  label: "Runs & Sweeps",
  icon: Database,
  order: 10,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "dispersion_1d",
    "dispersion_2d_ifc",
    "dsf_1d",
    "dsf_3d",
    "fmr_spectrum",
    "fmr_field_map",
    "eigen_spectrum",
    "hysteresis_loop",
    "saved_scalar_trace",
    "time_trajectory",
    "stft_spectrogram",
    "core_trajectory",
    "folder_sweep_map",
    "folder_overlay_bundle",
  ],
  supportsBatchFolder: true,
  LeftPanel: RunsSweepsLeftPanel,
  CenterWorkspace: RunsCenterWorkspace,
  RightToolPanels: RUNS_RIGHT_TOOL_PANELS,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  commands: [
    {
      id: "analysis.runs.pin-active-for-compare",
      title: "Pin Active Source for Comparison",
      shortTitle: "Pin Compare",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      isEnabled: (context) =>
        (context.analysisContext ?? analysisContextStore).get().activeSource !== null,
      disabledReason: (context) =>
        (context.analysisContext ?? analysisContextStore).get().activeSource
          ? null
          : "Select an analysis source before pinning for comparison.",
      run: async (context) => {
        const store = context.analysisContext ?? analysisContextStore;
        const active = store.get().activeSource;
        if (!active) {
          return {
            status: "failed",
            commandId: "analysis.runs.pin-active-for-compare",
            message: "No active analysis source selected.",
          };
        }
        const ok = store.pinCompareSource(active);
        return {
          status: ok ? "completed" : "failed",
          commandId: "analysis.runs.pin-active-for-compare",
          message: ok
            ? `Pinned ${active.label} for comparison.`
            : "Maximum comparison pins reached.",
        };
      },
    },
    {
      id: "analysis.runs.activate-source",
      title: "Activate Run Source in Runs & Sweeps",
      shortTitle: "Activate Run",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      requiresInput: true,
      run: async (context) => {
        const source = context.input as AnalysisSource | undefined;
        if (!source || typeof source !== "object" || !("kind" in source)) {
          return {
            status: "failed",
            commandId: "analysis.runs.activate-source",
            message: "Provide a valid AnalysisSource.",
          };
        }
        await openAnalyzeForSource(
          { source, moduleId: "analysis.runs" },
          {
            ...(context.analysisContext ? { analysisContext: context.analysisContext } : {}),
            ...(context.derivedDatasets ? { derivedRegistry: context.derivedDatasets } : {}),
            ...(context.api ? { api: context.api } : {}),
            layout: context.layout,
          },
        );
        return {
          status: "completed",
          commandId: "analysis.runs.activate-source",
          message: `Activated ${source.label}.`,
        };
      },
    },
  ],
};

export default runsAnalysisPlugin;

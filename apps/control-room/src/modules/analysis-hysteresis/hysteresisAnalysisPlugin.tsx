"use client";

import { Magnet } from "lucide-react";

import {
  analysisContextStore,
  type AnalyzeModulePlugin,
} from "@/kernel/analysis";

import { HysteresisCenterWorkspace } from "./components/HysteresisCenterWorkspace";
import { HysteresisLeftPanel } from "./components/HysteresisLeftPanel";
import { HYSTERESIS_RIGHT_TOOL_PANELS } from "./components/HysteresisRightToolPanels";
import { getActiveHysteresisViewStore } from "./hysteresisAnalysisModel";

export const hysteresisAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.hysteresis",
  label: "Hysteresis",
  icon: Magnet,
  order: 50,
  acceptsSources: ["active-study", "saved-run", "folder-batch"],
  acceptsDatasetKinds: [
    "hysteresis_loop",
    "saved_scalar_trace",
    "folder_overlay_bundle",
  ],
  supportsBatchFolder: true,
  LeftPanel: HysteresisLeftPanel,
  CenterWorkspace: HysteresisCenterWorkspace,
  RightToolPanels: HYSTERESIS_RIGHT_TOOL_PANELS,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  commands: [
    {
      id: "analysis.hysteresis.toggle-field-unit",
      title: "Toggle Hysteresis Field Unit (mT / kA/m)",
      shortTitle: "Field Units",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      run: async () => {
        const activeViewStore = getActiveHysteresisViewStore();
        const current = activeViewStore.get().fieldUnit;
        const next = current === "mT" ? "kA/m" : "mT";
        activeViewStore.patch({ fieldUnit: next });
        return {
          status: "completed",
          commandId: "analysis.hysteresis.toggle-field-unit",
          message: `Switched hysteresis field unit to ${next}.`,
        };
      },
    },
    {
      id: "analysis.hysteresis.open-field-state-2d",
      title: "Inspect Hysteresis Field State in Analyze 2D",
      shortTitle: "Inspect 2D",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      run: async (context) => {
        const store = context.analysisContext ?? analysisContextStore;
        store.setViewSurface("charts");
        store.setSplitMode("split-2d");
        return {
          status: "completed",
          commandId: "analysis.hysteresis.open-field-state-2d",
          message: "Opened Analyze 2D split for hysteresis field state.",
        };
      },
    },
  ],
};

export default hysteresisAnalysisPlugin;

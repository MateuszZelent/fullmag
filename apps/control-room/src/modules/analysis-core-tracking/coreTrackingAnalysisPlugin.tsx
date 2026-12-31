import { Crosshair } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { CoreTrackingWorkspace } from "./components/CoreTrackingWorkspace";

const EmptyLeftPanel = () => null;

export const coreTrackingAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.core-tracking",
  label: "Core Tracking",
  icon: Crosshair,
  order: 61,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: ["core_trajectory", "time_trajectory"],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: false,
    supportsRoiBrushing: true,
    defaultSplitMode: "split-2d",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: CoreTrackingWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default coreTrackingAnalysisPlugin;

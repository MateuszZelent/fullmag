import { Layers } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { SweepMapWorkspace } from "./components/SweepMapWorkspace";

const EmptyLeftPanel = () => null;

export const sweepMapAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.sweep-map",
  label: "Parameter Sweep Map",
  icon: Layers,
  order: 36,
  acceptsSources: ["folder-batch", "saved-run", "standalone-file"],
  acceptsDatasetKinds: ["time_trajectory", "folder_sweep_map", "folder_overlay_bundle"],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: false,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: SweepMapWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default sweepMapAnalysisPlugin;

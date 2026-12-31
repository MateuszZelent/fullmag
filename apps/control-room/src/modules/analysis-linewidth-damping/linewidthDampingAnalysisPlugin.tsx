import { TrendingUp } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { LinewidthDampingWorkspace } from "./components/LinewidthDampingWorkspace";

const EmptyLeftPanel = () => null;

export const linewidthDampingAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.linewidth-damping",
  label: "Linewidth & Damping",
  icon: TrendingUp,
  order: 34,
  acceptsSources: ["active-study", "saved-run", "folder-batch"],
  acceptsDatasetKinds: ["fmr_spectrum", "fmr_field_map", "folder_sweep_map"],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: false,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: LinewidthDampingWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default linewidthDampingAnalysisPlugin;

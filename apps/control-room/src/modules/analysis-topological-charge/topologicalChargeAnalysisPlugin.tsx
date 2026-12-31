import { Compass } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { TopologicalChargeWorkspace } from "./components/TopologicalChargeWorkspace";

const EmptyLeftPanel = () => null;

export const topologicalChargeAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.topological-charge",
  label: "Topological Charge",
  icon: Compass,
  order: 62,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: ["core_trajectory", "time_trajectory"],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: true,
    defaultSplitMode: "solo",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: TopologicalChargeWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default topologicalChargeAnalysisPlugin;

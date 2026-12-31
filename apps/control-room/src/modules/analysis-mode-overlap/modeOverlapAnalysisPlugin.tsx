import { GitCompare } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { ModeOverlapWorkspace } from "./components/ModeOverlapWorkspace";

const EmptyLeftPanel = () => null;

export const modeOverlapAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.mode-overlap",
  label: "Mode Overlap",
  icon: GitCompare,
  order: 42,
  acceptsSources: ["active-study", "saved-run"],
  acceptsDatasetKinds: ["eigen_spectrum"],
  supportsBatchFolder: false,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "compare-ab",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: ModeOverlapWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default modeOverlapAnalysisPlugin;

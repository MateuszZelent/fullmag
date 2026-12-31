import { Orbit } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { TopologicalModesWorkspace } from "./components/TopologicalModesWorkspace";

const EmptyLeftPanel = () => null;

export const topologicalModesAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.topological-modes",
  label: "Topological Modes",
  icon: Orbit,
  order: 65,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: ["eigen_spectrum", "fmr_spectrum", "time_trajectory"],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: true,
    defaultSplitMode: "split-2d",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: TopologicalModesWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default topologicalModesAnalysisPlugin;

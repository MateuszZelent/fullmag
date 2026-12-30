import { Route } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { WaveguideTransportWorkspace } from "./components/WaveguideTransportWorkspace";

const EmptyLeftPanel = () => null;

export const waveguideTransportAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.waveguide-transport",
  label: "Waveguide Transport",
  icon: Route,
  order: 64,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: ["core_trajectory", "time_trajectory"],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: true,
    defaultSplitMode: "split-2d",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: WaveguideTransportWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default waveguideTransportAnalysisPlugin;

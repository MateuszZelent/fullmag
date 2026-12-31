import { Waves } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { SpaceTimeFftWorkspace } from "./components/SpaceTimeFftWorkspace";

const EmptyLeftPanel = () => null;

export const spaceTimeFftAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.space-time-fft",
  label: "Space-Time FFT",
  icon: Waves,
  order: 25,
  acceptsSources: ["active-study", "saved-run", "standalone-file"],
  acceptsDatasetKinds: ["time_trajectory"],
  supportsBatchFolder: false,
  spatialCapabilities: {
    supports2D: true,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: true,
    defaultSplitMode: "solo",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: SpaceTimeFftWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default spaceTimeFftAnalysisPlugin;

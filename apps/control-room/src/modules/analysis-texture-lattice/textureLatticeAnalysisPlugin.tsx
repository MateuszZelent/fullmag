import { LayoutGrid } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { TextureLatticeWorkspace } from "./components/TextureLatticeWorkspace";

const EmptyLeftPanel = () => null;

export const textureLatticeAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.texture-lattice",
  label: "Texture Lattice",
  icon: LayoutGrid,
  order: 63,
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
  CenterWorkspace: TextureLatticeWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default textureLatticeAnalysisPlugin;

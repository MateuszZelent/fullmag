import { AudioWaveform } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { StftWorkspace } from "./components/StftWorkspace";

const EmptyLeftPanel = () => null;

export const stftAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.stft",
  label: "Spectrogram STFT",
  icon: AudioWaveform,
  order: 28,
  acceptsSources: ["active-study", "saved-run", "standalone-file"],
  acceptsDatasetKinds: ["time_trajectory", "stft_spectrogram"],
  supportsBatchFolder: false,
  spatialCapabilities: {
    supports2D: false,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: true,
    defaultSplitMode: "solo",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: StftWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default stftAnalysisPlugin;

import { ScanLine } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { MfmLiftScanWorkspace } from "./components/MfmLiftScanWorkspace";

const EmptyLeftPanel = () => null;

export const mfmLiftScanAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.mfm-lift-scan",
  label: "MFM Lift-Scan",
  icon: ScanLine,
  order: 52,
  acceptsSources: ["active-study", "saved-run", "standalone-file"],
  acceptsDatasetKinds: ["saved_scalar_trace", "time_trajectory"],
  supportsBatchFolder: false,
  spatialCapabilities: {
    supports2D: true,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: MfmLiftScanWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default mfmLiftScanAnalysisPlugin;

import { FileText } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { ReportExportWorkspace } from "./components/ReportExportWorkspace";

const EmptyLeftPanel = () => null;

export const reportExportAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.report-export",
  label: "Export Report",
  icon: FileText,
  order: 66,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "core_trajectory",
    "eigen_spectrum",
    "fmr_spectrum",
    "time_trajectory",
    "hysteresis_loop",
    "dispersion_1d",
  ],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: false,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: ReportExportWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default reportExportAnalysisPlugin;

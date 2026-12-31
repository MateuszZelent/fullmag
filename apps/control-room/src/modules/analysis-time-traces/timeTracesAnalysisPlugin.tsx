import { LineChart } from "lucide-react";

import type { AnalyzeModulePlugin } from "@/kernel/analysis";

import { TimeTracesWorkspace } from "./components/TimeTracesWorkspace";

const EmptyLeftPanel = () => null;

export const timeTracesAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.time-traces",
  label: "Time Traces & Data Tables",
  icon: LineChart,
  order: 21,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: ["saved_scalar_trace", "time_trajectory", "hysteresis_loop"],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: false,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  LeftPanel: EmptyLeftPanel,
  CenterWorkspace: TimeTracesWorkspace,
  RightToolPanels: [],
  commands: [],
};

export default timeTracesAnalysisPlugin;

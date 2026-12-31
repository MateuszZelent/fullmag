import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const TIME_TRACES_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.time-traces",
  title: "Time Traces & Data Tables",
  shortTitle: "Time Traces",
  category: "time-domain",
  description:
    "Inspect scalar time histories, stage data tables, time-windowed baselines, detrending, and SI CSV/Python exports.",
  inputContract: "single-source",
  requiredDatasetKinds: ["saved_scalar_trace", "time_trajectory", "hysteresis_loop"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: [],
  defaultViewKind: "time-traces",
  defaultViewLabel: "Traces & Table",
};

export {
  buildTimeTracesResult,
  DEFAULT_TIME_TRACES_PARAMS,
  exportTimeTracesCsv,
  generateTimeTracesPythonScript,
  type ProcessedTimeTraceSeries,
  type TimeTraceColumnDescriptor,
  type TimeTraceRowSample,
  type TimeTracesComputedResult,
  type TimeTracesInstanceParams,
  type TimeTraceTableInput,
} from "./timeTracesModel";
export { TimeTracesWorkspace, type TimeTracesWorkspaceProps } from "./components/TimeTracesWorkspace";
export { timeTracesAnalysisPlugin } from "./timeTracesAnalysisPlugin";

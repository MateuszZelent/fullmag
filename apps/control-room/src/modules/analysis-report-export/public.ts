import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const REPORT_EXPORT_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.report-export",
  title: "Export Report",
  shortTitle: "Report",
  category: "magnetic-textures",
  description:
    "Shared 7-section 16:9 ECMA-376 .pptx report builder and canonical editable Python script exporter with strict input-revision, execution, and ui_capture/data_render provenance.",
  inputContract: "multi-input",
  requiredDatasetKinds: [
    "core_trajectory",
    "eigen_spectrum",
    "fmr_spectrum",
    "time_trajectory",
    "hysteresis_loop",
    "dispersion_1d",
  ],
  supportsFemNodal: true,
  acceptedReferenceQuantities: [],
  defaultViewKind: "report-export",
  defaultViewLabel: "Report & Python Export",
};

export {
  DEFAULT_REPORT_EXPORT_PARAMS,
  prepareReportExportBundle,
  type PreparedReportExportBundle,
  type ReportExportDraftParams,
  type ReportExportWorkspaceState,
} from "./reportExportInstanceModel";
export {
  ReportExportWorkspace,
  type ReportExportWorkspaceProps,
} from "./components/ReportExportWorkspace";
export { reportExportAnalysisPlugin } from "./reportExportAnalysisPlugin";

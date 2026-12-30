import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const LINEWIDTH_DAMPING_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.linewidth-damping",
  title: "Linewidth & Damping",
  shortTitle: "Linewidth",
  category: "spectroscopy",
  description:
    "Analyze Δf(f) linewidth dependence, Gilbert damping α, inhomogeneous broadening Δf₀, and opt-in two-magnon references.",
  inputContract: "single-source",
  requiredDatasetKinds: ["fmr_spectrum", "fmr_field_map", "folder_sweep_map"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["delta_f_of_f"],
  defaultViewKind: "linewidth-vs-frequency",
  defaultViewLabel: "Δf(f) & Damping",
};

export {
  checkLinewidthReferenceCompatibility,
  evaluateLinewidthDampingFit,
  type LinewidthDampingFitAssessment,
  type LinewidthDataPoint,
  type LinewidthDefinitionKind,
} from "./linewidthDampingModel";
export {
  LinewidthDampingWorkspace,
  type LinewidthDampingWorkspaceProps,
} from "./components/LinewidthDampingWorkspace";
export { linewidthDampingAnalysisPlugin } from "./linewidthDampingAnalysisPlugin";

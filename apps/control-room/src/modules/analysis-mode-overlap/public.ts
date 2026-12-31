import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const MODE_OVERLAP_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.mode-overlap",
  title: "Mode Overlap",
  shortTitle: "Overlap",
  category: "eigenmodes",
  description:
    "Compare selected eigenmode fields via weighted Hermitian inner product on a verified common mesh/grid topology.",
  inputContract: "multi-input",
  requiredDatasetKinds: ["eigen_spectrum"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: [],
  defaultViewKind: "mode-overlap",
  defaultViewLabel: "Mode Overlap",
};

export {
  computeModeOverlap,
  type ModeOverlapOperand,
  type ModeOverlapResult,
} from "./modeOverlapModel";
export {
  ModeOverlapWorkspace,
  type ModeOverlapWorkspaceProps,
} from "./components/ModeOverlapWorkspace";
export { modeOverlapAnalysisPlugin } from "./modeOverlapAnalysisPlugin";

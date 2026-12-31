import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const TOPOLOGICAL_CHARGE_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.topological-charge",
  title: "Topological Charge",
  shortTitle: "Charge Q",
  category: "magnetic-textures",
  description:
    "Time trace Q(t) and 3D thickness profile Q(z) with explicit TopologicalChargeTrust and lossless fullmag.skyrmion.v1 null-gap preservation.",
  inputContract: "single-source",
  requiredDatasetKinds: ["core_trajectory", "time_trajectory"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: [],
  defaultViewKind: "topological-charge",
  defaultViewLabel: "Charge Q(t) & Q(z)",
};

export {
  buildTopologicalChargeDataset,
  importSkyrmionReportForTopologicalCharge,
  selectChargeLayerById,
  selectChargeSampleById,
  validateTopologicalChargeInputs,
  type TopologicalChargeDataset,
  type TopologicalChargeLayerPoint,
  type TopologicalChargeTimeSample,
} from "./topologicalChargeInstanceModel";
export {
  TopologicalChargeWorkspace,
  type TopologicalChargeWorkspaceProps,
} from "./components/TopologicalChargeWorkspace";
export { topologicalChargeAnalysisPlugin } from "./topologicalChargeAnalysisPlugin";

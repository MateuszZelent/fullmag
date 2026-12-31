import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const TOPOLOGICAL_MODES_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.topological-modes",
  title: "Topological Modes",
  shortTitle: "Top. Modes",
  category: "magnetic-textures",
  description:
    "Polar (r, phi) cylindrical harmonic classification f(n_r, m), gyroscopic doublets, circular dichroism, Verba-Korber damping (Q_top vs Q_factor), 3MS bicoherence with RF-drive guard, and Floquet stability.",
  inputContract: "single-source",
  requiredDatasetKinds: ["eigen_spectrum", "fmr_spectrum", "time_trajectory"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["f0_scalar", "chi_of_f"],
  defaultViewKind: "topological-modes",
  defaultViewLabel: "Topological Modes",
};

export {
  auditBicoherenceChannels,
  buildMultipletSummary,
  computeCircularDichroism,
  DEFAULT_TOPOLOGICAL_MODES_PARAMS,
  evaluateFloquetStability,
  selectTopologicalModeById,
  validateTopologicalModesInputs,
  type BicoherenceChannelAudit,
  type FloquetStabilitySummary,
  type MultipletBranchGroup,
  type MultipletSummary,
  type TopologicalModesDataset,
  type TopologicalModesDraftParams,
  type TopologicalModesRegimeId,
  type VerbaKorberModeDampingRecord,
} from "./topologicalModesInstanceModel";
export {
  TopologicalModesWorkspace,
  type TopologicalModesWorkspaceProps,
} from "./components/TopologicalModesWorkspace";
export { topologicalModesAnalysisPlugin } from "./topologicalModesAnalysisPlugin";

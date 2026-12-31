import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const WAVEGUIDE_TRANSPORT_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.waveguide-transport",
  title: "Waveguide Transport",
  shortTitle: "Waveguide",
  category: "magnetic-textures",
  description:
    "Curvilinear (s, u) trajectories, edge clearance d_edge(t), GLS-qualified skyrmion Hall angle, conditioned T_ba/R_ba scattering spectra, and W0-W5 feedback protocols.",
  inputContract: "single-source",
  requiredDatasetKinds: ["core_trajectory", "time_trajectory"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["core_orbit_xy_t"],
  defaultViewKind: "waveguide-transport",
  defaultViewLabel: "Waveguide Transport",
};

export {
  buildWaveguideTransportDataset,
  selectWaveguideProtocolById,
  validateWaveguideTransportInputs,
  type WaveguideHallAngleQualification,
  type WaveguideProtocolId,
  type WaveguideProtocolStageRecord,
  type WaveguideScatteringDiagnostics,
  type WaveguideTransportDataset,
} from "./waveguideTransportInstanceModel";
export {
  WaveguideTransportWorkspace,
  type WaveguideTransportWorkspaceProps,
} from "./components/WaveguideTransportWorkspace";
export { waveguideTransportAnalysisPlugin } from "./waveguideTransportAnalysisPlugin";

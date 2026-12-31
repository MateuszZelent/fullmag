import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const MFM_LIFT_SCAN_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.mfm-lift-scan",
  title: "MFM Lift-Scan",
  shortTitle: "MFM",
  category: "magnetic-imaging",
  description:
    "Compute stray-field MFM cantilever phase/force-gradient scans from a live magnetization state or open saved MFM scans offline.",
  inputContract: "single-source",
  requiredDatasetKinds: ["saved_scalar_trace", "time_trajectory"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: [],
  defaultViewKind: "mfm-scan",
  defaultViewLabel: "MFM Signal",
};

export {
  buildMfmLiftScanApiRequest,
  DEFAULT_MFM_LIFT_SCAN_PARAMS,
  evaluateMfmLiftScanCapabilities,
  executeLiveMfmLiftScan,
  openSavedMfmScanArtifact,
  validateMfmLiftScanParams,
  type MfmDisplayQuantity,
  type MfmLiftScanCapabilityState,
  type MfmLiftScanParams,
  type MfmScanMode,
  type OpenedMfmScanResult,
} from "./mfmLiftScanInstanceModel";
export {
  MfmLiftScanWorkspace,
  type MfmLiftScanWorkspaceProps,
} from "./components/MfmLiftScanWorkspace";
export { mfmLiftScanAnalysisPlugin } from "./mfmLiftScanAnalysisPlugin";

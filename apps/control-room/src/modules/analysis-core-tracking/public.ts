import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const CORE_TRACKING_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.core-tracking",
  title: "Core Tracking",
  shortTitle: "Core Track",
  category: "magnetic-textures",
  description:
    "Multi-core trajectories with PBC seam breaks, topological events, inverse Thiele fit with force-scale identifiability, live monitor subscriptions, and lossless fullmag.skyrmion.v1 import.",
  inputContract: "single-source",
  requiredDatasetKinds: ["core_trajectory", "time_trajectory"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["core_orbit_xy_t", "f0_scalar"],
  defaultViewKind: "core-tracking",
  defaultViewLabel: "Core Tracks & Events",
};

export {
  applyCoreEventLinkOverride,
  attachEvaluatedThieleFit,
  attachLiveCoreMonitor,
  DEFAULT_CORE_TRACKING_PARAMS,
  importSkyrmionReportForCoreTracking,
  selectCoreTrackById,
  splitTrackAtPbcSeamsAndGaps,
  validateCoreTrackingInputs,
  type CoreTrackingDataset,
  type CoreTrackingDraftParams,
  type CoreTrackingEventAuditEntry,
  type CoreTrackPbcSegment,
  type CoreTrackPointRecord,
  type CoreTrackSeriesRecord,
} from "./coreTrackingInstanceModel";
export {
  CoreTrackingWorkspace,
  type CoreTrackingWorkspaceProps,
} from "./components/CoreTrackingWorkspace";
export { coreTrackingAnalysisPlugin } from "./coreTrackingAnalysisPlugin";

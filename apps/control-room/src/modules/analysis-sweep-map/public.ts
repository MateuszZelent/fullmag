import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const SWEEP_MAP_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.sweep-map",
  title: "Parameter Sweep Map",
  shortTitle: "Sweep Map",
  category: "spectroscopy",
  description:
    "Run a shared analysis configuration across multiple sources with per-item overrides, SI unit harmonization, explicit gaps, and synthetic-preview quarantine.",
  inputContract: "multi-input",
  requiredDatasetKinds: ["time_trajectory", "folder_sweep_map", "folder_overlay_bundle"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["f_of_H", "f_of_k", "delta_f_of_f"],
  defaultViewKind: "parameter-sweep-map",
  defaultViewLabel: "Sweep Map",
};

export {
  DEFAULT_SWEEP_SHARED_PARAMS,
  deserializeSweepMapConfig,
  executeMultiSourceSweepMap,
  resolveEffectiveMemberParams,
  resolveSweepUnit,
  serializeSweepMapConfig,
  type NormalizedSweepUnit,
  type SweepBatchRunner,
  type SweepItemParamOverrides,
  type SweepMapInstanceConfig,
  type SweepMapRunResult,
  type SweepMemberExecutionRow,
  type SweepSharedParams,
  type SweepSourceMemberInput,
} from "./sweepMapModel";
export { SweepMapWorkspace, type SweepMapWorkspaceProps } from "./components/SweepMapWorkspace";
export { sweepMapAnalysisPlugin } from "./sweepMapAnalysisPlugin";

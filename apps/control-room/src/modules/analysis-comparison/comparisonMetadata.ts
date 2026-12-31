import { GitCompareArrows } from "lucide-react";

import type {
  AnalysisDatasetKind,
  AnalysisSource,
  AnalyzeSpatialCapabilities,
} from "@/kernel/analysis/analysisContextTypes";
import type {
  AnalyticalQuantityKind,
  AnalyzeCatalogModuleDescriptor,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const COMPARISON_MODULE_ID = "analysis.comparison" as const;
export const COMPARISON_MODULE_LABEL = "Comparison" as const;
export const COMPARISON_MODULE_ORDER = 19;

export const COMPARISON_ACCEPTS_SOURCES: readonly AnalysisSource["kind"][] = [
  "active-study",
  "saved-run",
  "standalone-file",
  "folder-batch",
];

export const COMPARISON_ACCEPTED_REFERENCE_QUANTITIES: readonly AnalyticalQuantityKind[] = [
  "f0_scalar",
  "f_of_H",
  "f_of_k",
  "delta_f_of_f",
  "core_orbit_xy_t",
  "chi_of_f",
  "v_g_of_k",
  "ellipticity_of_H",
];

export const COMPARISON_SPATIAL_CAPABILITIES: AnalyzeSpatialCapabilities = {
  supports2D: false,
  supports3D: false,
  supportsCompareAB: false,
  supportsRoiBrushing: false,
  defaultSplitMode: "solo",
};

export const COMPARISON_CATALOG_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: COMPARISON_MODULE_ID,
  title: COMPARISON_MODULE_LABEL,
  shortTitle: "Compare",
  category: "comparisons",
  description:
    "Explicit multi-input scientific comparison of analysis outputs, analytical models (Link / Copy / Pin), simulation curves, and schema-validated CSV/JSON references.",
  inputContract: "multi-input",
  requiredDatasetKinds: [],
  supportsFemNodal: true,
  acceptedReferenceQuantities: COMPARISON_ACCEPTED_REFERENCE_QUANTITIES,
  defaultViewKind: "overlay",
  defaultViewLabel: "Comparison",
  isLegacyBridge: false,
};

export interface ComparisonModuleDefinitionMetadata {
  readonly id: typeof COMPARISON_MODULE_ID;
  readonly title: typeof COMPARISON_MODULE_LABEL;
  readonly shortTitle: string;
  readonly icon: typeof GitCompareArrows;
  readonly category: "comparisons";
  readonly configVersion: 1;
  readonly inputContract: "multi-input";
  readonly minInputs: 2;
  readonly inputRoles: readonly {
    readonly role: "series";
    readonly label: string;
    readonly required: true;
    readonly minCount: 2;
    readonly acceptedDatasetKinds: readonly AnalysisDatasetKind[];
  }[];
  readonly outputKinds: readonly AnalysisDatasetKind[];
  readonly viewKinds: readonly ("overlay" | "difference" | "table")[];
  readonly acceptedReferenceQuantities: readonly AnalyticalQuantityKind[];
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly isLegacyBridge: false;
}

export const COMPARISON_MODULE_DEFINITION: ComparisonModuleDefinitionMetadata = {
  id: COMPARISON_MODULE_ID,
  title: COMPARISON_MODULE_LABEL,
  shortTitle: "Compare",
  icon: GitCompareArrows,
  category: "comparisons",
  configVersion: 1,
  inputContract: "multi-input",
  minInputs: 2,
  inputRoles: [
    {
      role: "series",
      label: "Explicit series inputs (≥ 2 required)",
      required: true,
      minCount: 2,
      acceptedDatasetKinds: [
        "fmr_spectrum",
        "dispersion_1d",
        "saved_scalar_trace",
        "hysteresis_loop",
      ],
    },
  ],
  outputKinds: ["folder_overlay_bundle"],
  viewKinds: ["overlay", "difference", "table"],
  acceptedReferenceQuantities: COMPARISON_ACCEPTED_REFERENCE_QUANTITIES,
  spatialCapabilities: COMPARISON_SPATIAL_CAPABILITIES,
  isLegacyBridge: false,
};

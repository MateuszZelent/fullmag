import { BookOpen } from "lucide-react";

import type {
  AnalysisDatasetKind,
  AnalysisSource,
  AnalyzeSpatialCapabilities,
} from "@/kernel/analysis/analysisContextTypes";
import type {
  AnalyticalQuantityKind,
  AnalyzeCatalogModuleDescriptor,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const ANALYTICAL_STUDY_MODULE_ID = "analysis.analytical-study" as const;
export const ANALYTICAL_STUDY_MODULE_LABEL = "Analytical Study" as const;
export const ANALYTICAL_STUDY_MODULE_ORDER = 18;

export const ANALYTICAL_STUDY_ACCEPTS_SOURCES: readonly AnalysisSource["kind"][] = [
  "active-study",
  "saved-run",
  "standalone-file",
  "folder-batch",
];

export const ANALYTICAL_STUDY_ALL_QUANTITIES: readonly AnalyticalQuantityKind[] = [
  "f0_scalar",
  "f_of_H",
  "f_of_k",
  "f_of_kx_ky",
  "delta_f_of_f",
  "core_orbit_xy_t",
  "chi_of_f",
  "v_g_of_k",
  "ellipticity_of_H",
];

export const ANALYTICAL_STUDY_SPATIAL_CAPABILITIES: AnalyzeSpatialCapabilities = {
  supports2D: false,
  supports3D: false,
  supportsCompareAB: false,
  supportsRoiBrushing: false,
  defaultSplitMode: "solo",
};

export const ANALYTICAL_STUDY_CATALOG_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: ANALYTICAL_STUDY_MODULE_ID,
  title: ANALYTICAL_STUDY_MODULE_LABEL,
  shortTitle: "Analytical",
  category: "analytical-models",
  description:
    "Standalone publication-grade analytical model evaluation, nonlinear parameter fitting, and quantitative simulation validation without requiring a live session or run.",
  inputContract: "none",
  requiredDatasetKinds: [],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ANALYTICAL_STUDY_ALL_QUANTITIES,
  defaultViewKind: "model-card",
  defaultViewLabel: "Model Card",
  isLegacyBridge: false,
};

export interface AnalyticalStudyModuleDefinitionMetadata {
  readonly id: typeof ANALYTICAL_STUDY_MODULE_ID;
  readonly title: typeof ANALYTICAL_STUDY_MODULE_LABEL;
  readonly shortTitle: string;
  readonly icon: typeof BookOpen;
  readonly category: "analytical-models";
  readonly configVersion: 1;
  readonly inputContract: "none";
  readonly inputRoles: readonly [];
  readonly methods: readonly ("evaluate" | "fit" | "validate")[];
  readonly outputKinds: readonly AnalysisDatasetKind[];
  readonly viewKinds: readonly (
    | "model-card"
    | "plot-1d"
    | "map-2d"
    | "surface-3d"
    | "fit-diagnostics"
    | "validation-report"
  )[];
  readonly acceptedReferenceQuantities: readonly AnalyticalQuantityKind[];
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly isLegacyBridge: false;
}

export const ANALYTICAL_STUDY_MODULE_DEFINITION: AnalyticalStudyModuleDefinitionMetadata = {
  id: ANALYTICAL_STUDY_MODULE_ID,
  title: ANALYTICAL_STUDY_MODULE_LABEL,
  shortTitle: "Analytical",
  icon: BookOpen,
  category: "analytical-models",
  configVersion: 1,
  inputContract: "none",
  inputRoles: [],
  methods: ["evaluate", "fit", "validate"],
  outputKinds: ["fmr_spectrum", "dispersion_1d", "dispersion_2d_ifc"],
  viewKinds: [
    "model-card",
    "plot-1d",
    "map-2d",
    "surface-3d",
    "fit-diagnostics",
    "validation-report",
  ],
  acceptedReferenceQuantities: ANALYTICAL_STUDY_ALL_QUANTITIES,
  spatialCapabilities: ANALYTICAL_STUDY_SPATIAL_CAPABILITIES,
  isLegacyBridge: false,
};

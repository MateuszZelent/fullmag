import { AudioWaveform } from "lucide-react";

import type {
  AnalysisDatasetKind,
  AnalysisSource,
  AnalyzeSpatialCapabilities,
} from "@/kernel/analysis/analysisContextTypes";
import type {
  AnalyticalQuantityKind,
  AnalyzeCatalogModuleDescriptor,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const FFT_SPECTRUM_MODULE_ID = "analysis.fft-spectrum" as const;
export const FFT_SPECTRUM_MODULE_LABEL = "FFT Spectrum" as const;
export const FFT_SPECTRUM_MODULE_ORDER = 15;

export const FFT_SPECTRUM_ACCEPTS_SOURCES: readonly AnalysisSource["kind"][] = [
  "active-study",
  "saved-run",
  "standalone-file",
  "folder-batch",
];

export const FFT_SPECTRUM_ACCEPTS_DATASET_KINDS: readonly AnalysisDatasetKind[] = [
  "time_trajectory",
  "saved_scalar_trace",
  "fmr_spectrum",
];

export const FFT_SPECTRUM_ACCEPTED_REFERENCE_QUANTITIES: readonly AnalyticalQuantityKind[] = [
  "f0_scalar",
  "chi_of_f",
];

export const FFT_SPECTRUM_SPATIAL_CAPABILITIES: AnalyzeSpatialCapabilities = {
  supports2D: true,
  supports3D: true,
  supportsCompareAB: true,
  supportsRoiBrushing: true,
  defaultSplitMode: "solo",
};

export const FFT_SPECTRUM_CATALOG_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: FFT_SPECTRUM_MODULE_ID,
  title: FFT_SPECTRUM_MODULE_LABEL,
  shortTitle: "FFT",
  category: "spectroscopy",
  description:
    "Temporal Fourier spectrum, peak table, target-scoped masking, and on-demand spatial mode extraction from time-domain trajectories.",
  inputContract: "single-source",
  requiredDatasetKinds: ["time_trajectory", "saved_scalar_trace"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: FFT_SPECTRUM_ACCEPTED_REFERENCE_QUANTITIES,
  defaultViewKind: "spectrum",
  defaultViewLabel: "Spectrum",
  isLegacyBridge: false,
};

export interface FftSpectrumModuleDefinitionMetadata {
  readonly id: typeof FFT_SPECTRUM_MODULE_ID;
  readonly title: typeof FFT_SPECTRUM_MODULE_LABEL;
  readonly shortTitle: string;
  readonly icon: typeof AudioWaveform;
  readonly category: "spectroscopy";
  readonly configVersion: 1;
  readonly inputContract: "single-source";
  readonly inputRoles: readonly {
    readonly role: "primary";
    readonly label: string;
    readonly required: true;
    readonly acceptedDatasetKinds: readonly AnalysisDatasetKind[];
  }[];
  readonly methods: readonly {
    readonly id: "temporal_fft";
    readonly label: string;
    readonly supportsFemNodal: true;
    readonly requiresFullDataset: false;
  }[];
  readonly outputKinds: readonly AnalysisDatasetKind[];
  readonly viewKinds: readonly ("spectrum" | "peaks" | "spatial-mode")[];
  readonly acceptedReferenceQuantities: readonly AnalyticalQuantityKind[];
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly isLegacyBridge: false;
}

export const FFT_SPECTRUM_MODULE_DEFINITION: FftSpectrumModuleDefinitionMetadata = {
  id: FFT_SPECTRUM_MODULE_ID,
  title: FFT_SPECTRUM_MODULE_LABEL,
  shortTitle: "FFT",
  icon: AudioWaveform,
  category: "spectroscopy",
  configVersion: 1,
  inputContract: "single-source",
  inputRoles: [
    {
      role: "primary",
      label: "Time-domain trajectory or scalar trace",
      required: true,
      acceptedDatasetKinds: ["time_trajectory", "saved_scalar_trace"],
    },
  ],
  methods: [
    {
      id: "temporal_fft",
      label: "Temporal FFT (Coherent / Incoherent)",
      supportsFemNodal: true,
      requiresFullDataset: false,
    },
  ],
  outputKinds: ["fmr_spectrum"],
  viewKinds: ["spectrum", "peaks", "spatial-mode"],
  acceptedReferenceQuantities: FFT_SPECTRUM_ACCEPTED_REFERENCE_QUANTITIES,
  spatialCapabilities: FFT_SPECTRUM_SPATIAL_CAPABILITIES,
  isLegacyBridge: false,
};

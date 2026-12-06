import type {
  AnalysisDatasetKind,
  AnalysisSource,
  AnalyzeModuleId,
  AnalyzeSpatialCapabilities,
} from "@/kernel/analysis";
import type {
  TrajectoryBaseline,
  TrajectoryComponent,
  TrajectoryComputeDevice,
  TrajectoryDetrend,
  TrajectoryFftMethod,
  TrajectoryFormat,
  TrajectoryOperation,
  TrajectoryOrthAvgMode,
  TrajectoryWindow,
} from "./trajectoryPostprocessingApi";

export const POSTPROCESS_MODULE_ID = "analysis.postprocess" as const;
export const LEGACY_TIME_DOMAIN_MODULE_ID = "analysis.time-domain" as const;
export const POSTPROCESS_MODULE_LABEL = "Postprocess" as const;
export const POSTPROCESS_MODULE_ORDER = 60 as const;

export const POSTPROCESS_RIGHT_TOOL_IDS = {
  pipelineWindow: "pipeline-window",
  transformBatch: "transform-batch",
  mode2d3d: "mode-2d-3d",
  exportPython: "export-python",
} as const;

export type PostprocessRightToolId =
  (typeof POSTPROCESS_RIGHT_TOOL_IDS)[keyof typeof POSTPROCESS_RIGHT_TOOL_IDS];

export const POSTPROCESS_ACCEPTS_SOURCES: readonly AnalysisSource["kind"][] = [
  "standalone-file",
  "folder-batch",
  "active-study",
  "saved-run",
];

export const POSTPROCESS_ACCEPTS_DATASET_KINDS: readonly AnalysisDatasetKind[] = [
  "time_trajectory",
  "stft_spectrogram",
  "core_trajectory",
  "dsf_1d",
  "dsf_3d",
  "folder_sweep_map",
  "folder_overlay_bundle",
];

export const POSTPROCESS_SPATIAL_CAPABILITIES: AnalyzeSpatialCapabilities = {
  supports2D: true,
  supports3D: true,
  supportsCompareAB: true,
  supportsRoiBrushing: true,
  defaultSplitMode: "split-2d",
};

export interface PostprocessOperationDescriptor {
  readonly id: TrajectoryOperation;
  readonly label: string;
  readonly shortLabel: string;
  readonly symbol: string;
  readonly description: string;
  readonly outputDatasetKind: AnalysisDatasetKind;
  readonly primaryTargetModule: AnalyzeModuleId | null;
}

export const POSTPROCESS_OPERATIONS: readonly PostprocessOperationDescriptor[] = [
  {
    id: "temporal_fft",
    label: "Temporal FFT",
    shortLabel: "FFT",
    symbol: "PSD(f), m̃(f)",
    description: "Spatially averaged one-sided PSD (1/Hz), uncalibrated Fourier magnetization m̃(f), and 2D spatial mode slice at peak f₀.",
    outputDatasetKind: "fmr_spectrum",
    primaryTargetModule: "analysis.resonance",
  },
  {
    id: "dispersion_1d",
    label: "2D Space-Time S(k, f)",
    shortLabel: "S(k, f)",
    symbol: "S(k, f)",
    description: "1D spatial + temporal Fourier transform along the selected propagation angle.",
    outputDatasetKind: "dsf_1d",
    primaryTargetModule: "analysis.dispersion",
  },
  {
    id: "dispersion_3d",
    label: "3D Space-Time S(k_x, k_y, f)",
    shortLabel: "3D S(k, f)",
    symbol: "S(k_x, k_y, f)",
    description: "Full 2D k-space + temporal FFT yielding 3D dispersion ridge and iso-frequency contours.",
    outputDatasetKind: "dsf_3d",
    primaryTargetModule: "analysis.dispersion",
  },
  {
    id: "stft",
    label: "STFT Spectrogram",
    shortLabel: "STFT",
    symbol: "P(t, f)",
    description: "Short-time Fourier spectrogram resolving transient frequency chirps and switching.",
    outputDatasetKind: "stft_spectrogram",
    primaryTargetModule: null,
  },
  {
    id: "core_tracking",
    label: "Core / Skyrmion Q(t)",
    shortLabel: "Core Q(t)",
    symbol: "Q(t), r_c(t)",
    description: "Berg–Lüscher discrete topological charge Q(t) and gyrotropic core orbit tracking.",
    outputDatasetKind: "core_trajectory",
    primaryTargetModule: null,
  },
];

export const POSTPROCESS_BASELINES: readonly {
  readonly value: TrajectoryBaseline;
  readonly label: string;
  readonly shortLabel: string;
}[] = [
  { value: "initial", label: "Initial (m − m₀)", shortLabel: "Initial" },
  { value: "mean", label: "Mean (m − ⟨m⟩)", shortLabel: "Mean" },
  { value: "initial_and_mean", label: "Initial + Mean", shortLabel: "Init+Mean" },
  { value: "reference_m0", label: "Relaxed m₀ File", shortLabel: "Ref m₀" },
  { value: "raw", label: "Raw (none)", shortLabel: "Raw" },
];

export const POSTPROCESS_DETRENDS: readonly {
  readonly value: TrajectoryDetrend;
  readonly label: string;
}[] = [
  { value: "none", label: "None" },
  { value: "mean", label: "Mean" },
  { value: "linear", label: "Linear" },
];

export const POSTPROCESS_WINDOWS: readonly {
  readonly value: TrajectoryWindow;
  readonly label: string;
  readonly shortLabel: string;
}[] = [
  { value: "hann", label: "Hann", shortLabel: "Hann" },
  { value: "hamming", label: "Hamming", shortLabel: "Hamming" },
  { value: "blackman_harris", label: "Blackman-Harris", shortLabel: "B-Harris" },
  { value: "kaiser", label: "Kaiser (β)", shortLabel: "Kaiser" },
  { value: "tukey", label: "Tukey (α)", shortLabel: "Tukey" },
  { value: "flattop", label: "Flat-top", shortLabel: "Flat-top" },
  { value: "rect", label: "Rectangular", shortLabel: "Rect" },
];

export const POSTPROCESS_ZERO_PADS: readonly {
  readonly value: 1 | 2 | 4 | 8;
  readonly label: string;
}[] = [
  { value: 1, label: "1×" },
  { value: 2, label: "2×" },
  { value: 4, label: "4×" },
  { value: 8, label: "8×" },
];

export const POSTPROCESS_COMPONENTS: readonly {
  readonly value: TrajectoryComponent;
  readonly label: string;
}[] = [
  { value: "mx", label: "m_x" },
  { value: "my", label: "m_y" },
  { value: "mz", label: "m_z" },
  { value: "transverse", label: "m_⊥" },
  { value: "mx_my", label: "m_x+m_y" },
  { value: "mx_mz", label: "m_x+m_z" },
  { value: "my_mz", label: "m_y+m_z" },
  { value: "all", label: "All" },
];

export const POSTPROCESS_FFT_METHODS: readonly {
  readonly value: TrajectoryFftMethod;
  readonly label: string;
  readonly description: string;
}[] = [
  {
    value: "coherent_mean",
    label: "Coherent ⟨m⟩",
    description: "Method 1: |FFT(⟨m(r, t)⟩)|² (fast, uniform FMR)",
  },
  {
    value: "incoherent_power",
    label: "Incoherent ⟨|FFT|²⟩",
    description: "Method 2: ⟨|FFT(m(r, t))|²⟩ (preserves antisymmetric / higher-order modes)",
  },
];

export const POSTPROCESS_COMPUTE_DEVICES: readonly {
  readonly value: TrajectoryComputeDevice;
  readonly label: string;
}[] = [
  { value: "auto", label: "Auto (GPU→CPU)" },
  { value: "gpu", label: "GPU (CUDA)" },
  { value: "cpu", label: "CPU" },
];

export const POSTPROCESS_ORTH_AVG_MODES: readonly {
  readonly value: TrajectoryOrthAvgMode;
  readonly label: string;
}[] = [
  { value: "coherent_magnetization", label: "Coherent ⟨m⟩" },
  { value: "incoherent_power", label: "Incoherent ⟨|FFT|²⟩" },
];

export const POSTPROCESS_MODULE_METADATA = {
  id: POSTPROCESS_MODULE_ID,
  legacyId: LEGACY_TIME_DOMAIN_MODULE_ID,
  label: POSTPROCESS_MODULE_LABEL,
  order: POSTPROCESS_MODULE_ORDER,
  acceptsSources: POSTPROCESS_ACCEPTS_SOURCES,
  acceptsDatasetKinds: POSTPROCESS_ACCEPTS_DATASET_KINDS,
  supportsBatchFolder: true,
  spatialCapabilities: POSTPROCESS_SPATIAL_CAPABILITIES,
  rightToolIds: POSTPROCESS_RIGHT_TOOL_IDS,
  operations: POSTPROCESS_OPERATIONS,
} as const;

export function formatTrajectoryFormatChip(format: TrajectoryFormat): string {
  switch (format) {
    case "zarr_v3":
      return "Zarr v3";
    case "zarr_v2":
      return "Zarr v2";
    case "zarr_zip":
      return "Zarr Zip";
    case "hdf5":
      return "HDF5 (.h5)";
  }
}

export function mapOperationToDatasetKind(
  operation: TrajectoryOperation,
): AnalysisDatasetKind {
  switch (operation) {
    case "temporal_fft":
      return "fmr_spectrum";
    case "dispersion_1d":
      return "dsf_1d";
    case "dispersion_3d":
      return "dsf_3d";
    case "stft":
      return "stft_spectrogram";
    case "core_tracking":
      return "core_trajectory";
  }
}

export function compatibleModulesForTrajectoryOperation(
  operation: TrajectoryOperation,
): readonly AnalyzeModuleId[] {
  switch (operation) {
    case "temporal_fft":
      return [
        "analysis.resonance",
        "analysis.postprocess",
        "analysis.eigensolve",
        "analysis.runs",
      ];
    case "dispersion_1d":
    case "dispersion_3d":
      return ["analysis.dispersion", "analysis.postprocess", "analysis.runs"];
    case "stft":
    case "core_tracking":
      return ["analysis.postprocess", "analysis.runs"];
  }
}

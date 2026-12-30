import {
  Activity,
  Atom,
  AudioWaveform,
  BarChart3,
  BookOpen,
  Compass,
  Crosshair,
  Database,
  FileSpreadsheet,
  GitCompare,
  Grid2x2,
  Layers,
  LineChart,
  Magnet,
  Orbit,
  Radar,
  Sparkles,
  TrendingUp,
  Waves,
} from "lucide-react";

import type {
  AnalyzeModuleId,
  AnalyzeModuleManifest,
  AnalyzeModulePlugin,
} from "./analysisContextTypes";
import type { AnalyzeModuleDefinition } from "./analyzeModuleDefinition";

type RegistryListener = () => void;

async function resolvePluginModule(
  loader: () => Promise<unknown>,
  moduleId: AnalyzeModuleId,
  namedExport?: string,
): Promise<{ readonly default: AnalyzeModulePlugin }> {
  const mod = (await loader()) as Record<string, unknown> | null | undefined;
  const candidate =
    (namedExport ? mod?.[namedExport] : undefined) ??
    mod?.default ??
    mod?.plugin;
  if (!candidate) {
    throw new Error(
      `Analyze module "${moduleId}" did not export ${namedExport ? `"${namedExport}" or ` : ""}a default AnalyzeModulePlugin.`,
    );
  }
  return { default: candidate as AnalyzeModulePlugin };
}

/**
 * Legacy-compatible 7 core manifests preserved after Stage 4 retirement of
 * monolithic `analysis.postprocess`.
 *
 * Metadata only: zero domain physics or UI code is statically imported here.
 * Actual plugin implementations are loaded lazily on first activation via `load()`.
 */
export const CORE_ANALYZE_MODULE_MANIFESTS: readonly AnalyzeModuleManifest[] = [
  {
    id: "analysis.runs",
    label: "Runs & Sweeps",
    icon: Database,
    order: 10,
    core: true,
    acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
    acceptsDatasetKinds: [
      "dispersion_1d",
      "dispersion_2d_ifc",
      "dsf_1d",
      "dsf_3d",
      "fmr_spectrum",
      "fmr_field_map",
      "eigen_spectrum",
      "parametric_cube",
      "hysteresis_loop",
      "saved_scalar_trace",
      "time_trajectory",
      "stft_spectrogram",
      "core_trajectory",
      "folder_sweep_map",
      "folder_overlay_bundle",
    ],
    supportsBatchFolder: true,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-runs/public"),
        "analysis.runs",
      ),
  },
  {
    id: "analysis.dispersion",
    label: "Dispersion",
    icon: Waves,
    order: 20,
    core: true,
    acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
    acceptsDatasetKinds: [
      "dispersion_1d",
      "dispersion_2d_ifc",
      "dsf_1d",
      "dsf_3d",
      "folder_sweep_map",
      "folder_overlay_bundle",
      "parametric_cube",
    ],
    supportsBatchFolder: true,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-dispersion/public"),
        "analysis.dispersion",
      ),
  },
  {
    id: "analysis.resonance",
    label: "FMR & Resonance",
    icon: Activity,
    order: 30,
    core: true,
    acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
    acceptsDatasetKinds: [
      "fmr_spectrum",
      "fmr_field_map",
      "folder_sweep_map",
      "folder_overlay_bundle",
      "eigen_spectrum",
    ],
    supportsBatchFolder: true,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-resonance/public"),
        "analysis.resonance",
      ),
  },
  {
    id: "analysis.eigensolve",
    label: "Eigensolve",
    icon: Atom,
    order: 40,
    core: true,
    acceptsSources: ["active-study", "saved-run"],
    acceptsDatasetKinds: ["eigen_spectrum", "parametric_cube"],
    supportsBatchFolder: false,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "split-2d",
    },
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-eigensolve/public"),
        "analysis.eigensolve",
      ),
  },
  {
    id: "analysis.hysteresis",
    label: "Hysteresis",
    icon: Magnet,
    order: 50,
    core: true,
    acceptsSources: ["active-study", "saved-run", "folder-batch"],
    acceptsDatasetKinds: ["hysteresis_loop", "saved_scalar_trace", "folder_overlay_bundle"],
    supportsBatchFolder: true,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-hysteresis/public"),
        "analysis.hysteresis",
      ),
  },
  {
    id: "analysis.time-tables",
    label: "Time & Tables",
    icon: LineChart,
    order: 55,
    core: true,
    acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
    acceptsDatasetKinds: [
      "saved_scalar_trace",
      "time_trajectory",
      "hysteresis_loop",
      "folder_overlay_bundle",
    ],
    supportsBatchFolder: true,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-time-tables/public"),
        "analysis.time-tables",
      ),
  },
  {
    id: "analysis.magnetic-textures",
    label: "Magnetic Textures",
    icon: Orbit,
    order: 58,
    core: true,
    acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
    acceptsDatasetKinds: [
      "core_trajectory",
      "time_trajectory",
      "eigen_spectrum",
      "fmr_spectrum",
      "stft_spectrogram",
      "folder_sweep_map",
      "folder_overlay_bundle",
      "saved_scalar_trace",
    ],
    supportsBatchFolder: true,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: true,
      defaultSplitMode: "split-2d",
    },
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-magnetic-textures/public"),
        "analysis.magnetic-textures",
      ),
  },
];

const CORE_MANIFEST_BY_ID = new Map(
  CORE_ANALYZE_MODULE_MANIFESTS.map((m) => [m.id, m] as const),
);

function lazyCoreLoader(
  id: AnalyzeModuleId,
): () => Promise<{ readonly default: AnalyzeModulePlugin }> {
  const manifest = CORE_MANIFEST_BY_ID.get(id);
  if (manifest) return manifest.load;
  return () =>
    Promise.reject(
      new Error(`Analyze module "${id}" has no registered runtime loader yet.`),
    );
}

/**
 * Canonical Modular Analyze Studio catalog definitions (Spec 36 §4).
 *
 * Every module is loaded lazily via dynamic `import()` (zero static plugin imports).
 * Adding a definition extends `＋ Add Analysis` ONLY — never adds icons to the side rail.
 */
export const BUILTIN_ANALYZE_MODULE_DEFINITIONS: readonly AnalyzeModuleDefinition[] = [
  // =========================================================================
  // Stage 1D / 1E Core Modular Plugins
  // =========================================================================
  {
    id: "analysis.fft-spectrum",
    rejectsSyntheticInputs: true,
    title: "FFT Spectrum",
    shortTitle: "FFT",
    category: "spectroscopy",
    description:
      "Temporal FFT spectrum, peak picking, target-scoped masking, and on-demand spatial mode extraction over a selected domain or ROI.",
    icon: BarChart3,
    order: 15,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["time_trajectory", "saved_scalar_trace"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["f0_scalar", "chi_of_f"],
    defaultViewKind: "spectrum",
    defaultViewLabel: "Spectrum",
    inputRoles: [
      {
        role: "trajectory",
        label: "Time trajectory or scalar signal",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["time_trajectory", "saved_scalar_trace"],
      },
    ],
    methods: [
      { id: "temporal_fft_coherent", label: "Spatial-mean coherent FFT", supportsFemNodal: true },
      { id: "temporal_fft_incoherent", label: "Power-averaged incoherent FFT", supportsFemNodal: true },
    ],
    outputKinds: ["fmr_spectrum"],
    viewKinds: [
      { id: "spectrum", label: "Spectrum", outputKey: "spectrum", requiresComputeByDefault: true },
      { id: "peaks", label: "Peaks", outputKey: "peaks", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: true,
      defaultSplitMode: "solo",
    },
    defaultDraftParams: {
      operation: "temporal_fft",
      component: "mz",
      window: "hann",
      zeroPadFactor: 2,
      baseline: "mean",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-fft/public"),
        "analysis.fft-spectrum",
        "fftSpectrumPlugin",
      ),
  },
  {
    id: "analysis.analytical-study",
    title: "Analytical Study",
    shortTitle: "Analytical",
    category: "analytical-models",
    description:
      "Evaluate, fit, sweep, and validate published analytical models (Kittel, Smit–Beljers, Kalinikos–Slavin) without a simulation session.",
    icon: BookOpen,
    order: 18,
    configVersion: "1.0.0",
    inputContract: "none",
    requiredDatasetKinds: [],
    supportsFemNodal: true,
    acceptedReferenceQuantities: [
      "f0_scalar",
      "f_of_H",
      "f_of_k",
      "f_of_kx_ky",
      "delta_f_of_f",
      "v_g_of_k",
      "chi_of_f",
      "ellipticity_of_H",
      "core_orbit_xy_t",
    ],
    defaultViewKind: "model-card",
    defaultViewLabel: "Model Card",
    inputRoles: [
      {
        role: "model",
        label: "Analytical model instance",
        required: false,
        cardinality: "0..1",
        acceptedBindingKinds: ["analytical_model"],
      },
    ],
    methods: [
      { id: "evaluate", label: "Evaluate theory" },
      { id: "fit", label: "Fit to data" },
      { id: "validate", label: "Validate against reference" },
    ],
    outputKinds: ["fmr_spectrum", "dispersion_1d", "dispersion_2d_ifc"],
    viewKinds: [
      { id: "model-card", label: "Model Card", outputKey: "curve", requiresComputeByDefault: false },
      { id: "surface", label: "2D Map / Surface", outputKey: "surface", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    defaultDraftParams: {
      executionMode: "evaluate",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-analytical-study/public"),
        "analysis.analytical-study",
        "analyticalStudyPlugin",
      ),
  },
  {
    id: "analysis.comparison",
    title: "Comparison",
    shortTitle: "Compare",
    category: "comparisons",
    description:
      "Compare two or more analysis outputs, analytical models, or imported CSV/JSON references on verified matching axes and SI units.",
    icon: GitCompare,
    order: 19,
    configVersion: "1.0.0",
    inputContract: "multi-input",
    requiredDatasetKinds: [],
    supportsFemNodal: true,
    rejectsSyntheticInputs: true,
    acceptedReferenceQuantities: [
      "f0_scalar",
      "f_of_H",
      "f_of_k",
      "f_of_kx_ky",
      "delta_f_of_f",
      "chi_of_f",
      "v_g_of_k",
      "ellipticity_of_H",
      "core_orbit_xy_t",
    ],
    defaultViewKind: "overlay",
    defaultViewLabel: "Comparison",
    inputRoles: [
      {
        role: "series",
        label: "Series to compare (minimum 2)",
        required: true,
        cardinality: "2..n",
        acceptedBindingKinds: [
          "instance_output",
          "analytical_model",
          "source_dataset",
          "imported_reference",
        ],
      },
    ],
    methods: [
      { id: "overlay", label: "Axis-verified overlay" },
      { id: "difference", label: "Explicit difference (aligned grid)" },
    ],
    outputKinds: ["folder_overlay_bundle"],
    viewKinds: [
      { id: "overlay", label: "Comparison Overlay", outputKey: "overlay", requiresComputeByDefault: false },
      { id: "difference", label: "Difference", outputKey: "difference", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    defaultDraftParams: {
      alignmentMode: "common_range",
      gapPolicy: "break",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-comparison/public"),
        "analysis.comparison",
        "comparisonPlugin",
      ),
  },

  // =========================================================================
  // Stage 2 Modular Plugins (Time Domain, Spin Waves & Spectroscopy)
  // =========================================================================
  {
    id: "analysis.time-traces",
    title: "Time Traces & Data Tables",
    shortTitle: "Time Traces",
    category: "time-domain",
    description:
      "Inspect scalar time histories, stage data tables, time-windowed baselines, detrending, and SI CSV/Python exports.",
    icon: LineChart,
    order: 21,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["saved_scalar_trace", "time_trajectory", "hysteresis_loop"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: [],
    defaultViewKind: "time-traces",
    defaultViewLabel: "Traces & Table",
    inputRoles: [
      {
        role: "trace",
        label: "Scalar table or trajectory",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["saved_scalar_trace", "time_trajectory", "hysteresis_loop"],
      },
    ],
    methods: [{ id: "time_traces", label: "Scalar traces & table", supportsFemNodal: true }],
    outputKinds: ["saved_scalar_trace"],
    viewKinds: [
      { id: "time-traces", label: "Traces & Table", outputKey: "traces", requiresComputeByDefault: false },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-time-traces/public"),
        "analysis.time-traces",
        "timeTracesAnalysisPlugin",
      ),
  },
  {
    id: "analysis.space-time-fft",
    title: "Space-Time FFT",
    shortTitle: "S(k, f)",
    category: "spin-waves",
    description:
      "Compute 1D S(k, f) or 2D/3D S(kx, ky, f) space-time Fourier spectra on a verified regular-grid Target scope for Dispersion & IFC.",
    icon: Waves,
    order: 25,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["time_trajectory"],
    supportsFemNodal: false,
    minSpatialAxes: 1,
    acceptedReferenceQuantities: ["f_of_k", "f_of_kx_ky"],
    defaultViewKind: "space-time-heatmap",
    defaultViewLabel: "S(k, f) Map",
    inputRoles: [
      {
        role: "trajectory",
        label: "Spatial time trajectory",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["time_trajectory"],
      },
    ],
    methods: [
      { id: "dispersion_1d", label: "1D S(k, f)", supportsFemNodal: false, requiredSpatialAxes: 1 },
      { id: "dispersion_3d", label: "2D/3D S(kx, ky, f)", supportsFemNodal: false, requiredSpatialAxes: 2 },
    ],
    outputKinds: ["dsf_1d", "dsf_3d"],
    viewKinds: [
      { id: "space-time-heatmap", label: "S(k, f) Map", outputKey: "dsf", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: true,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: true,
      defaultSplitMode: "solo",
    },
    defaultDraftParams: {
      operation: "dispersion_1d",
      baseline: "mean",
      component: "mz",
      spaceWindow: "hann",
      kZeroPadFactor: 2,
      window: "hann",
      zeroPadFactor: 2,
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-space-time-fft/public"),
        "analysis.space-time-fft",
        "spaceTimeFftAnalysisPlugin",
      ),
  },
  {
    id: "analysis.stft",
    title: "Spectrogram STFT",
    shortTitle: "STFT",
    category: "time-domain",
    description:
      "Compute short-time Fourier spectrograms P(t, f) on uniformly sampled FDM or FEM physical-ROI trajectories.",
    icon: AudioWaveform,
    order: 28,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["time_trajectory", "stft_spectrogram"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["f0_scalar"],
    defaultViewKind: "stft-spectrogram",
    defaultViewLabel: "Spectrogram",
    inputRoles: [
      {
        role: "trajectory",
        label: "Time trajectory",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["time_trajectory", "stft_spectrogram"],
      },
    ],
    methods: [{ id: "stft", label: "Windowed STFT", supportsFemNodal: true }],
    outputKinds: ["stft_spectrogram"],
    viewKinds: [
      { id: "stft-spectrogram", label: "P(t, f)", outputKey: "stft", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: true,
      defaultSplitMode: "solo",
    },
    defaultDraftParams: {
      operation: "stft",
      window: "hann",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-stft/public"),
        "analysis.stft",
        "stftAnalysisPlugin",
      ),
  },
  {
    id: "analysis.dispersion",
    title: "Dispersion & IFC",
    shortTitle: "Dispersion",
    category: "spin-waves",
    description:
      "Inspect spin-wave dispersion branches f(k), 2D iso-frequency contours f(kx, ky), group velocity, and caustics.",
    icon: Waves,
    order: 30,
    configVersion: "1.0.0",
    inputContract: "parent-output",
    requiredDatasetKinds: [
      "dispersion_1d",
      "dispersion_2d_ifc",
      "dsf_1d",
      "dsf_3d",
      "parametric_cube",
    ],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["f_of_k", "f_of_kx_ky", "v_g_of_k"],
    defaultViewKind: "dispersion",
    defaultViewLabel: "Dispersion",
    inputRoles: [
      {
        role: "dispersion_input",
        label: "Published dispersion or Space-Time FFT output",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset", "instance_output"],
        acceptedDatasetKinds: [
          "dispersion_1d",
          "dispersion_2d_ifc",
          "dsf_1d",
          "dsf_3d",
          "parametric_cube",
        ],
      },
    ],
    methods: [
      { id: "dispersion_1d", label: "1D Dispersion f(k)", supportsFemNodal: true },
      { id: "dispersion_2d_ifc", label: "2D IFC & Caustics", supportsFemNodal: true, requiredSpatialAxes: 2 },
    ],
    outputKinds: ["dispersion_1d", "dispersion_2d_ifc"],
    viewKinds: [
      { id: "dispersion", label: "Dispersion", outputKey: "dispersion", requiresComputeByDefault: false },
      { id: "ifc", label: "2D IFC", outputKey: "ifc", requiresComputeByDefault: false },
    ],
    spatialCapabilities: CORE_MANIFEST_BY_ID.get("analysis.dispersion")!.spatialCapabilities,
    isLegacyBridge: false,
    load: lazyCoreLoader("analysis.dispersion"),
  },
  {
    id: "analysis.resonance",
    title: "FMR & Resonance",
    shortTitle: "FMR",
    category: "spectroscopy",
    description:
      "Resonance susceptibility χ(f), absorption P_abs, Lorentz/Dyson fitting, field-frequency maps, and linewidth damping.",
    icon: Activity,
    order: 32,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: [
      "fmr_spectrum",
      "fmr_field_map",
      "folder_sweep_map",
      "folder_overlay_bundle",
      "eigen_spectrum",
    ],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["f0_scalar", "f_of_H", "delta_f_of_f", "chi_of_f"],
    defaultViewKind: "fmr",
    defaultViewLabel: "FMR Spectrum",
    inputRoles: [
      {
        role: "spectrum",
        label: "FMR response or spectral output",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset", "instance_output"],
        acceptedDatasetKinds: [
          "fmr_spectrum",
          "fmr_field_map",
          "folder_sweep_map",
          "eigen_spectrum",
        ],
      },
    ],
    methods: [
      { id: "fmr_peaks", label: "Resonance peaks & Lorentz/Dyson fit", supportsFemNodal: true },
      { id: "linewidth_damping", label: "Linewidth Δf(f) & Gilbert damping", supportsFemNodal: true },
    ],
    outputKinds: ["fmr_spectrum", "fmr_field_map"],
    viewKinds: [
      { id: "fmr", label: "Resonance", outputKey: "fmr", requiresComputeByDefault: false },
    ],
    spatialCapabilities: CORE_MANIFEST_BY_ID.get("analysis.resonance")!.spatialCapabilities,
    isLegacyBridge: false,
    load: lazyCoreLoader("analysis.resonance"),
  },
  {
    id: "analysis.linewidth-damping",
    title: "Linewidth & Damping",
    shortTitle: "Linewidth",
    category: "spectroscopy",
    description:
      "Analyze Δf(f) linewidth dependence, Gilbert damping α, inhomogeneous broadening Δf₀, and opt-in two-magnon references.",
    icon: TrendingUp,
    order: 34,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["fmr_spectrum", "fmr_field_map", "folder_sweep_map"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["delta_f_of_f"],
    defaultViewKind: "linewidth-vs-frequency",
    defaultViewLabel: "Δf(f) & Damping",
    inputRoles: [
      {
        role: "linewidth",
        label: "FMR peaks or field-frequency sweep",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset", "instance_output"],
        acceptedDatasetKinds: ["fmr_spectrum", "fmr_field_map", "folder_sweep_map"],
      },
    ],
    methods: [{ id: "gilbert_fit", label: "Gilbert Δf(f) linear fit", supportsFemNodal: true }],
    outputKinds: ["fmr_spectrum"],
    viewKinds: [
      { id: "linewidth-vs-frequency", label: "Δf(f) & Damping", outputKey: "linewidth", requiresComputeByDefault: false },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-linewidth-damping/public"),
        "analysis.linewidth-damping",
        "linewidthDampingAnalysisPlugin",
      ),
  },
  {
    id: "analysis.sweep-map",
    title: "Parameter Sweep Map",
    shortTitle: "Sweep Map",
    category: "spectroscopy",
    description:
      "Run a shared analysis configuration across multiple sources with per-item overrides, SI unit harmonization, explicit gaps, and synthetic-preview quarantine.",
    icon: Layers,
    order: 36,
    configVersion: "1.0.0",
    inputContract: "multi-input",
    requiredDatasetKinds: ["time_trajectory", "folder_sweep_map", "folder_overlay_bundle"],
    supportsFemNodal: true,
    rejectsSyntheticInputs: true,
    acceptedReferenceQuantities: ["f_of_H", "f_of_k", "delta_f_of_f"],
    defaultViewKind: "parameter-sweep-map",
    defaultViewLabel: "Sweep Map",
    inputRoles: [
      {
        role: "sweep_members",
        label: "Sweep sources",
        required: true,
        cardinality: "2..n",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["time_trajectory", "folder_sweep_map", "folder_overlay_bundle"],
      },
    ],
    methods: [{ id: "sweep_map", label: "Multi-source sweep map", supportsFemNodal: true }],
    outputKinds: ["folder_sweep_map"],
    viewKinds: [
      { id: "parameter-sweep-map", label: "Sweep Map", outputKey: "sweep_map", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-sweep-map/public"),
        "analysis.sweep-map",
        "sweepMapAnalysisPlugin",
      ),
  },

  // =========================================================================
  // Stage 3 Modular Plugins (Eigenmodes, Overlap, Hysteresis, MFM & Textures)
  // =========================================================================
  {
    id: "analysis.eigensolve",
    title: "Eigenmode Analysis",
    shortTitle: "Eigenmodes",
    category: "eigenmodes",
    description:
      "Inspect modal eigenvalues, spatial mode profiles, and parametric mode cubes with sort-invariant mode identity.",
    icon: Atom,
    order: 40,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["eigen_spectrum", "parametric_cube"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["f0_scalar", "f_of_H", "f_of_k"],
    defaultViewKind: "eigen-spectrum",
    defaultViewLabel: "Eigenmodes",
    inputRoles: [
      {
        role: "eigen",
        label: "Eigenmode spectrum or parametric cube",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["eigen_spectrum", "parametric_cube"],
      },
    ],
    methods: [{ id: "eigenmodes", label: "Eigenmode table & profiles", supportsFemNodal: true }],
    outputKinds: ["eigen_spectrum", "parametric_cube"],
    viewKinds: [
      { id: "eigen-spectrum", label: "Modes", outputKey: "eigen", requiresComputeByDefault: false },
    ],
    spatialCapabilities: CORE_MANIFEST_BY_ID.get("analysis.eigensolve")!.spatialCapabilities,
    isLegacyBridge: false,
    evaluateAvailability: (context) => {
      const confirmed = new Set([
        ...(context.capabilities?.availableDatasets ?? []),
        ...(context.datasets?.map((d) => d.kind) ?? []),
      ]);
      if (confirmed.has("eigen_spectrum") || confirmed.has("parametric_cube")) {
        return { status: "available", reason: null };
      }
      const stage = context.solverResults?.find(
        (node) => node.sourceId === context.activeSource?.id &&
          node.targetModuleId === "analysis.eigensolve" &&
          (node.status === "running" || node.status === "pending"),
      );
      if (stage) {
        const label = stage.label.toLowerCase().includes("eigensolve")
          ? stage.label
          : `Eigensolve · ${stage.label}`;
        return {
          status: "unavailable",
          reason: stage.status === "running"
            ? `${label} is running. Waiting for published eigenmodes.`
            : `${label} is configured in Study and awaiting Solve.`,
          missingRequirements: ["Published eigenmode results"],
        };
      }
      if (context.activeSource && (context.isInspecting || (!context.datasets && !context.capabilities))) {
        return {
          status: "inspecting",
          reason: `Inspecting published datasets for ${context.activeSource.label}…`,
        };
      }
      return {
        status: "unavailable",
        reason: "Eigensolve requires an eigenmode study stage or saved eigenmode results.",
        missingRequirements: ["Eigenmode study stage or saved eigenmode results"],
      };
    },
    load: lazyCoreLoader("analysis.eigensolve"),
  },
  {
    id: "analysis.mode-overlap",
    title: "Mode Overlap",
    shortTitle: "Overlap",
    category: "eigenmodes",
    description:
      "Compare selected eigenmode fields via weighted Hermitian inner product on a verified common mesh/grid topology.",
    icon: Sparkles,
    order: 42,
    configVersion: "1.0.0",
    inputContract: "multi-input",
    requiredDatasetKinds: ["eigen_spectrum"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: [],
    defaultViewKind: "mode-overlap",
    defaultViewLabel: "Mode Overlap",
    inputRoles: [
      {
        role: "modes",
        label: "Eigenmode sets to compare",
        required: true,
        cardinality: "2..n",
        acceptedBindingKinds: ["source_dataset", "instance_output"],
        acceptedDatasetKinds: ["eigen_spectrum"],
      },
    ],
    methods: [{ id: "hermitian_overlap", label: "Weighted Hermitian overlap", supportsFemNodal: true }],
    outputKinds: ["eigen_spectrum"],
    viewKinds: [
      { id: "mode-overlap", label: "Mode Overlap", outputKey: "overlap", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-mode-overlap/public"),
        "analysis.mode-overlap",
        "modeOverlapAnalysisPlugin",
      ),
  },
  {
    id: "analysis.hysteresis",
    title: "Hysteresis",
    shortTitle: "Hysteresis",
    category: "quasi-static",
    description:
      "Analyze ordered M(H) hysteresis branches, minor loops, coercivity, remanence, and point magnetization states.",
    icon: Magnet,
    order: 50,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["hysteresis_loop", "saved_scalar_trace", "folder_overlay_bundle"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: [],
    defaultViewKind: "loop",
    defaultViewLabel: "M(H) Loop",
    inputRoles: [
      {
        role: "hysteresis",
        label: "Hysteresis loop dataset",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["hysteresis_loop", "saved_scalar_trace"],
      },
    ],
    methods: [{ id: "hysteresis_loop", label: "Loop & branch metrics", supportsFemNodal: true }],
    outputKinds: ["hysteresis_loop"],
    viewKinds: [
      { id: "loop", label: "M(H) Loop", outputKey: "loop", requiresComputeByDefault: false },
    ],
    spatialCapabilities: CORE_MANIFEST_BY_ID.get("analysis.hysteresis")!.spatialCapabilities,
    isLegacyBridge: false,
    load: lazyCoreLoader("analysis.hysteresis"),
  },
  {
    id: "analysis.mfm-lift-scan",
    title: "MFM Lift-Scan",
    shortTitle: "MFM",
    category: "magnetic-imaging",
    description:
      "Compute stray-field MFM cantilever phase/force-gradient scans from a live magnetization state or open saved MFM scans offline.",
    icon: Radar,
    order: 52,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["saved_scalar_trace", "time_trajectory"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: [],
    defaultViewKind: "mfm-scan",
    defaultViewLabel: "MFM Signal",
    inputRoles: [
      {
        role: "magnetization",
        label: "Live magnetization state or saved MFM scan",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["saved_scalar_trace", "time_trajectory"],
      },
    ],
    methods: [
      { id: "dipole_tip", label: "Dipole tip lift-scan", supportsFemNodal: true },
      { id: "monopole_tip", label: "Monopole tip lift-scan", supportsFemNodal: true },
    ],
    outputKinds: ["saved_scalar_trace"],
    viewKinds: [
      { id: "mfm-scan", label: "MFM Signal", outputKey: "mfm", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: true,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-mfm-lift-scan/public"),
        "analysis.mfm-lift-scan",
        "mfmLiftScanAnalysisPlugin",
      ),
  },
  {
    id: "analysis.core-tracking",
    title: "Core Tracking",
    shortTitle: "Core Track",
    category: "magnetic-textures",
    description:
      "Multi-core trajectories with PBC seam breaks, topological events, inverse Thiele fit with force-scale identifiability, and lossless fullmag.skyrmion.v1 import.",
    icon: Crosshair,
    order: 61,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["core_trajectory", "time_trajectory"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["core_orbit_xy_t", "f0_scalar"],
    defaultViewKind: "core-tracking",
    defaultViewLabel: "Core Tracks & Events",
    inputRoles: [
      {
        role: "trajectory",
        label: "Texture trajectory or fullmag.skyrmion.v1 report",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["core_trajectory", "time_trajectory"],
      },
    ],
    methods: [
      { id: "core_tracking", label: "Multi-core tracking & Thiele fit", supportsFemNodal: true },
    ],
    outputKinds: ["core_trajectory"],
    viewKinds: [
      { id: "core-tracking", label: "Core Tracks & Events", outputKey: "core_tracks", requiresComputeByDefault: false },
    ],
    spatialCapabilities: {
      supports2D: true,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: true,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-core-tracking/public"),
        "analysis.core-tracking",
        "coreTrackingAnalysisPlugin",
      ),
  },
  {
    id: "analysis.topological-charge",
    title: "Topological Charge",
    shortTitle: "Charge Q",
    category: "magnetic-textures",
    description:
      "Time trace Q(t) and 3D thickness profile Q(z) with explicit TopologicalInvariantTrust and lossless fullmag.skyrmion.v1 null-gap preservation.",
    icon: Orbit,
    order: 62,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["core_trajectory", "time_trajectory"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: [],
    defaultViewKind: "topological-charge",
    defaultViewLabel: "Charge Q(t) & Q(z)",
    inputRoles: [
      {
        role: "trajectory",
        label: "Texture trajectory or fullmag.skyrmion.v1 report",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["core_trajectory", "time_trajectory"],
      },
    ],
    methods: [
      { id: "berg_luscher_q", label: "Berg–Lüscher solid-angle charge Q", supportsFemNodal: true },
    ],
    outputKinds: ["core_trajectory"],
    viewKinds: [
      { id: "topological-charge", label: "Charge Q(t) & Q(z)", outputKey: "charge_q", requiresComputeByDefault: false },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-topological-charge/public"),
        "analysis.topological-charge",
        "topologicalChargeAnalysisPlugin",
      ),
  },
  {
    id: "analysis.texture-lattice",
    title: "Texture Lattice",
    shortTitle: "Lattice",
    category: "magnetic-textures",
    description:
      "Voronoi/Delaunay skyrmion and vortex lattices with boundary-excluded 5–7 disclinations, ψ₆/ψ₄ order, g(r), S_R(k), and collective MSD modes.",
    icon: Grid2x2,
    order: 63,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["core_trajectory", "time_trajectory"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: [],
    defaultViewKind: "texture-lattice",
    defaultViewLabel: "Lattice & Defects",
    inputRoles: [
      {
        role: "trajectory",
        label: "Spatial trajectory (full field frames required)",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["core_trajectory", "time_trajectory"],
      },
    ],
    methods: [
      { id: "voronoi_lattice", label: "Voronoi / Delaunay lattice analysis", supportsFemNodal: true },
    ],
    outputKinds: ["core_trajectory"],
    viewKinds: [
      { id: "texture-lattice", label: "Lattice & Defects", outputKey: "lattice", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: true,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-texture-lattice/public"),
        "analysis.texture-lattice",
        "textureLatticeAnalysisPlugin",
      ),
  },
  {
    id: "analysis.waveguide-transport",
    title: "Waveguide Transport",
    shortTitle: "Waveguide",
    category: "magnetic-textures",
    description:
      "Curvilinear (s, u) trajectories, edge clearance d_edge(t), GLS-qualified skyrmion Hall angle, conditioned T_ba/R_ba scattering spectra, and W0–W5 protocols.",
    icon: Compass,
    order: 64,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["core_trajectory", "time_trajectory"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["core_orbit_xy_t"],
    defaultViewKind: "waveguide-transport",
    defaultViewLabel: "Waveguide Transport",
    inputRoles: [
      {
        role: "trajectory",
        label: "Waveguide spatial trajectory",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset"],
        acceptedDatasetKinds: ["core_trajectory", "time_trajectory"],
      },
    ],
    methods: [
      { id: "waveguide_transport", label: "Curvilinear transport & Hall angle", supportsFemNodal: true },
    ],
    outputKinds: ["core_trajectory"],
    viewKinds: [
      { id: "waveguide-transport", label: "Waveguide Transport", outputKey: "transport", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: true,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-waveguide-transport/public"),
        "analysis.waveguide-transport",
        "waveguideTransportAnalysisPlugin",
      ),
  },
  {
    id: "analysis.topological-modes",
    title: "Topological Modes",
    shortTitle: "Top. Modes",
    category: "magnetic-textures",
    description:
      "Polar (r, φ) cylindrical harmonic classification f(n_r, m), gyroscopic doublets, circular dichroism, Verba–Körber damping, 3MS bicoherence, and Floquet stability.",
    icon: Orbit,
    order: 65,
    configVersion: "1.0.0",
    inputContract: "single-source",
    requiredDatasetKinds: ["eigen_spectrum", "fmr_spectrum", "time_trajectory"],
    supportsFemNodal: true,
    acceptedReferenceQuantities: ["f0_scalar", "chi_of_f"],
    defaultViewKind: "topological-modes",
    defaultViewLabel: "Topological Modes",
    inputRoles: [
      {
        role: "modes",
        label: "Spatial modes or dynamic trajectory",
        required: true,
        cardinality: "1",
        acceptedBindingKinds: ["source_dataset", "instance_output"],
        acceptedDatasetKinds: ["eigen_spectrum", "fmr_spectrum", "time_trajectory"],
      },
    ],
    methods: [
      { id: "topological_modes", label: "Polar multiplet & 3MS/Floquet analysis", supportsFemNodal: true },
    ],
    outputKinds: ["eigen_spectrum"],
    viewKinds: [
      { id: "topological-modes", label: "Topological Modes", outputKey: "topological_modes", requiresComputeByDefault: true },
    ],
    spatialCapabilities: {
      supports2D: true,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-topological-modes/public"),
        "analysis.topological-modes",
        "topologicalModesAnalysisPlugin",
      ),
  },
  {
    id: "analysis.report-export",
    title: "Export Report",
    shortTitle: "Report",
    category: "magnetic-textures",
    description:
      "Shared 7-section 16:9 ECMA-376 .pptx report builder and canonical editable Python script exporter with strict input-revision and provenance validation.",
    icon: FileSpreadsheet,
    order: 66,
    configVersion: "1.0.0",
    inputContract: "multi-input",
    requiredDatasetKinds: [
      "core_trajectory",
      "eigen_spectrum",
      "fmr_spectrum",
      "time_trajectory",
      "hysteresis_loop",
      "dispersion_1d",
    ],
    supportsFemNodal: true,
    rejectsSyntheticInputs: true,
    acceptedReferenceQuantities: [],
    defaultViewKind: "report-export",
    defaultViewLabel: "Report & Python Export",
    inputRoles: [
      {
        role: "report_inputs",
        label: "Verified analysis outputs to include",
        required: true,
        cardinality: "1..n",
        acceptedBindingKinds: ["instance_output", "source_dataset"],
      },
    ],
    methods: [
      { id: "pptx_report", label: "7-section .pptx + Python export", supportsFemNodal: true },
    ],
    outputKinds: ["folder_overlay_bundle"],
    viewKinds: [
      { id: "report-export", label: "Report & Python Export", outputKey: "report", requiresComputeByDefault: false },
    ],
    spatialCapabilities: {
      supports2D: false,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    isLegacyBridge: false,
    load: () =>
      resolvePluginModule(
        () => import("@/modules/analysis-report-export/public"),
        "analysis.report-export",
        "reportExportAnalysisPlugin",
      ),
  },
];

export interface ListAnalyzeManifestsOptions {
  /** When `true`, includes disabled optional manifests in addition to core & enabled optional ones. */
  readonly includeDisabledOptional?: boolean;
}

export interface RegisterAnalyzeManifestOptions {
  /** Initial enabled state for non-core optional manifests (defaults to `false`). */
  readonly enabled?: boolean;
}

/**
 * Plugin-first declarative registry for Modular Analyze Studio (`AnalyzeModuleDefinition`
 * catalog + backward-compatible `AnalyzeModuleManifest` bridge).
 *
 * Adding a definition extends the `＋ Add Analysis` catalog ONLY — never adds
 * icons to the workspace side rail (Spec 36 §2 & §4).
 */
export class AnalyzeModuleRegistry {
  private readonly manifests = new Map<AnalyzeModuleId, AnalyzeModuleManifest>();
  private readonly definitions = new Map<AnalyzeModuleId, AnalyzeModuleDefinition>();
  private readonly synthesizedManifests = new Map<AnalyzeModuleId, AnalyzeModuleManifest>();
  private readonly enabledOptionalIds = new Set<AnalyzeModuleId>();
  private readonly loadedPlugins = new Map<AnalyzeModuleId, AnalyzeModulePlugin>();
  private readonly inflightLoads = new Map<AnalyzeModuleId, Promise<AnalyzeModulePlugin>>();
  private readonly listeners = new Set<RegistryListener>();
  private revision = 0;
  private readonly initialManifests: readonly AnalyzeModuleManifest[];
  private readonly initialDefinitions: readonly AnalyzeModuleDefinition[];

  constructor(
    initialManifests?: readonly AnalyzeModuleManifest[],
    initialDefinitions?: readonly AnalyzeModuleDefinition[],
  ) {
    const resolvedManifests = initialManifests ?? CORE_ANALYZE_MODULE_MANIFESTS;
    const resolvedDefinitions =
      initialDefinitions !== undefined
        ? initialDefinitions
        : initialManifests === undefined
          ? BUILTIN_ANALYZE_MODULE_DEFINITIONS
          : [];
    this.initialManifests = [...resolvedManifests];
    this.initialDefinitions = [...resolvedDefinitions];
    for (const manifest of resolvedManifests) {
      this.manifests.set(manifest.id, manifest);
    }
    for (const definition of resolvedDefinitions) {
      this.definitions.set(definition.id, definition);
    }
  }

  // ==========================================================================
  // Stage 1C Modular Catalog Definitions
  // ==========================================================================

  listDefinitions(): readonly AnalyzeModuleDefinition[] {
    return Array.from(this.definitions.values()).sort(
      (a, b) => a.order - b.order || a.id.localeCompare(b.id),
    );
  }

  getDefinition(id: AnalyzeModuleId): AnalyzeModuleDefinition | undefined {
    return this.definitions.get(id);
  }

  registerDefinition(definition: AnalyzeModuleDefinition): () => void {
    this.definitions.set(definition.id, definition);
    this.synthesizedManifests.delete(definition.id);
    this.loadedPlugins.delete(definition.id);
    this.inflightLoads.delete(definition.id);
    this.notify();
    return () => {
      this.unregisterDefinition(definition.id);
    };
  }

  unregisterDefinition(id: AnalyzeModuleId): boolean {
    const existed = this.definitions.delete(id);
    if (!existed) return false;
    this.synthesizedManifests.delete(id);
    if (!this.manifests.has(id)) {
      this.loadedPlugins.delete(id);
      this.inflightLoads.delete(id);
    }
    this.notify();
    return true;
  }

  resolveLegacyPluginId(id: AnalyzeModuleId): AnalyzeModuleId {
    const def = this.definitions.get(id);
    if (def?.isLegacyBridge && def.legacyPluginId) {
      return def.legacyPluginId;
    }
    return id;
  }

  // ==========================================================================
  // Backward-Compatible Manifest API (Stages 1C–3 transition)
  // ==========================================================================

  listManifests(options: ListAnalyzeManifestsOptions = {}): readonly AnalyzeModuleManifest[] {
    const includeDisabled = options.includeDisabledOptional === true;
    return Array.from(this.manifests.values())
      .filter((m) => m.core || includeDisabled || this.enabledOptionalIds.has(m.id))
      .sort((a, b) => a.order - b.order || a.id.localeCompare(b.id));
  }

  listCoreManifests(): readonly AnalyzeModuleManifest[] {
    return Array.from(this.manifests.values())
      .filter((m) => m.core)
      .sort((a, b) => a.order - b.order || a.id.localeCompare(b.id));
  }

  listOptionalManifests(): readonly AnalyzeModuleManifest[] {
    return Array.from(this.manifests.values())
      .filter((m) => !m.core)
      .sort((a, b) => a.order - b.order || a.id.localeCompare(b.id));
  }

  getManifest(id: AnalyzeModuleId): AnalyzeModuleManifest | undefined {
    const existing = this.manifests.get(id);
    if (existing) return existing;
    const cached = this.synthesizedManifests.get(id);
    if (cached) return cached;
    const def = this.definitions.get(id);
    if (!def) return undefined;
    const synthesized: AnalyzeModuleManifest = {
      id: def.id,
      label: def.title,
      icon: def.icon,
      order: def.order,
      core: true,
      acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
      acceptsDatasetKinds: def.requiredDatasetKinds,
      supportsBatchFolder: true,
      spatialCapabilities: def.spatialCapabilities,
      load: def.load,
    };
    this.synthesizedManifests.set(id, synthesized);
    return synthesized;
  }

  registerManifest(
    manifest: AnalyzeModuleManifest,
    options: RegisterAnalyzeManifestOptions = {},
  ): () => void {
    this.manifests.set(manifest.id, manifest);
    this.synthesizedManifests.delete(manifest.id);
    this.loadedPlugins.delete(manifest.id);
    this.inflightLoads.delete(manifest.id);
    if (!manifest.core) {
      if (options.enabled === true) {
        this.enabledOptionalIds.add(manifest.id);
      } else if (options.enabled === false) {
        this.enabledOptionalIds.delete(manifest.id);
      }
    }
    this.notify();
    return () => {
      this.unregisterManifest(manifest.id);
    };
  }

  unregisterManifest(id: AnalyzeModuleId): boolean {
    const existed = this.manifests.delete(id);
    if (!existed) return false;
    this.synthesizedManifests.delete(id);
    this.enabledOptionalIds.delete(id);
    this.loadedPlugins.delete(id);
    this.inflightLoads.delete(id);
    this.notify();
    return true;
  }

  isOptionalModuleEnabled(id: AnalyzeModuleId): boolean {
    const manifest = this.manifests.get(id);
    if (!manifest) return false;
    return manifest.core || this.enabledOptionalIds.has(id);
  }

  toggleOptionalModule(id: AnalyzeModuleId, enabled?: boolean): boolean {
    const manifest = this.manifests.get(id);
    if (!manifest) return false;
    if (manifest.core) return true;

    const currentlyEnabled = this.enabledOptionalIds.has(id);
    const nextEnabled = enabled !== undefined ? enabled : !currentlyEnabled;
    if (nextEnabled === currentlyEnabled) return nextEnabled;

    if (nextEnabled) {
      this.enabledOptionalIds.add(id);
    } else {
      this.enabledOptionalIds.delete(id);
    }
    this.notify();
    return nextEnabled;
  }

  getLoadedPlugin(id: AnalyzeModuleId): AnalyzeModulePlugin | undefined {
    const direct = this.loadedPlugins.get(id);
    if (direct) return direct;
    const def = this.definitions.get(id);
    if (def?.isLegacyBridge && def.legacyPluginId) {
      return this.loadedPlugins.get(def.legacyPluginId);
    }
    return undefined;
  }

  async loadPlugin(id: AnalyzeModuleId): Promise<AnalyzeModulePlugin> {
    const cached = this.getLoadedPlugin(id);
    if (cached) return cached;

    const inflight = this.inflightLoads.get(id);
    if (inflight) return inflight;

    const definition = this.definitions.get(id);
    const manifest = this.manifests.get(id);
    const loader = definition?.load ?? manifest?.load;
    if (!loader) {
      throw new Error(`Analyze module "${id}" is not registered in ANALYZE_MODULE_REGISTRY.`);
    }

    const loadPromise = Promise.resolve(loader())
      .then((mod) => {
        const plugin = mod?.default;
        if (!plugin) {
          throw new Error(
            `Analyze module "${id}" loader resolved without a default AnalyzeModulePlugin.`,
          );
        }
        this.loadedPlugins.set(id, plugin);
        if (definition?.isLegacyBridge && definition.legacyPluginId) {
          this.loadedPlugins.set(definition.legacyPluginId, plugin);
        }
        this.inflightLoads.delete(id);
        this.notify();
        return plugin;
      })
      .catch((error) => {
        this.inflightLoads.delete(id);
        throw error;
      });

    this.inflightLoads.set(id, loadPromise);
    return loadPromise;
  }

  getRevision(): number {
    return this.revision;
  }

  subscribe(listener: RegistryListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  reset(): void {
    this.manifests.clear();
    this.definitions.clear();
    this.synthesizedManifests.clear();
    this.enabledOptionalIds.clear();
    this.loadedPlugins.clear();
    this.inflightLoads.clear();
    for (const manifest of this.initialManifests) {
      this.manifests.set(manifest.id, manifest);
    }
    for (const definition of this.initialDefinitions) {
      this.definitions.set(definition.id, definition);
    }
    this.notify();
  }

  private notify(): void {
    this.revision += 1;
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createAnalyzeModuleRegistry(
  initialManifests?: readonly AnalyzeModuleManifest[],
  initialDefinitions?: readonly AnalyzeModuleDefinition[],
): AnalyzeModuleRegistry {
  return new AnalyzeModuleRegistry(initialManifests, initialDefinitions);
}

export const ANALYZE_MODULE_REGISTRY = new AnalyzeModuleRegistry(
  CORE_ANALYZE_MODULE_MANIFESTS,
  BUILTIN_ANALYZE_MODULE_DEFINITIONS,
);

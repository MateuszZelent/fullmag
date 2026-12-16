import { Compass, Radio, ScanLine, Zap } from "lucide-react";

import type { AnalyzeModuleManifest } from "@/kernel/analysis";

/**
 * Extensible `+` Left-Rail catalog of lightweight optional Mauve Analyze Studio
 * plugin manifests (`core: false`).
 *
 * Metadata only at startup: each plugin implementation is lazily loaded via
 * `import("./optionalPluginsRuntime")` only when a user enables and opens it.
 */
export const OPTIONAL_ANALYZE_MANIFESTS: readonly AnalyzeModuleManifest[] = [
  {
    id: "analysis.transmission",
    label: "Transmission S₂₁(f)",
    icon: Radio,
    order: 70,
    core: false,
    acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
    acceptsDatasetKinds: [
      "fmr_spectrum",
      "dsf_1d",
      "time_trajectory",
      "folder_sweep_map",
    ],
    supportsBatchFolder: true,
    spatialCapabilities: {
      supports2D: true,
      supports3D: false,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    load: async () => {
      const mod = await import("./optionalPluginsRuntime");
      return { default: mod.transmissionOptionalPlugin };
    },
  },
  {
    id: "analysis.magnon-optics",
    label: "Magnon Optics / Ray Tracing",
    icon: Compass,
    order: 80,
    core: false,
    acceptsSources: ["active-study", "saved-run", "standalone-file"],
    acceptsDatasetKinds: ["dispersion_2d_ifc", "dsf_3d", "dispersion_1d"],
    supportsBatchFolder: false,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "split-2d",
    },
    load: async () => {
      const mod = await import("./optionalPluginsRuntime");
      return { default: mod.magnonOpticsOptionalPlugin };
    },
  },
  {
    id: "analysis.nonlinear-sto",
    label: "Nonlinear STO",
    icon: Zap,
    order: 90,
    core: false,
    acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
    acceptsDatasetKinds: [
      "stft_spectrogram",
      "time_trajectory",
      "core_trajectory",
      "folder_sweep_map",
    ],
    supportsBatchFolder: true,
    spatialCapabilities: {
      supports2D: true,
      supports3D: true,
      supportsCompareAB: true,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    load: async () => {
      const mod = await import("./optionalPluginsRuntime");
      return { default: mod.nonlinearStoOptionalPlugin };
    },
  },
  {
    id: "analysis.mfm",
    label: "MFM Lift-Scan",
    icon: ScanLine,
    order: 95,
    core: false,
    acceptsSources: ["active-study", "saved-run", "standalone-file"],
    acceptsDatasetKinds: ["time_trajectory", "hysteresis_loop"],
    supportsBatchFolder: false,
    spatialCapabilities: {
      supports2D: true,
      supports3D: false,
      supportsCompareAB: false,
      supportsRoiBrushing: false,
      defaultSplitMode: "solo",
    },
    load: async () => {
      const mod = await import("./optionalPluginsRuntime");
      return { default: mod.mfmLiftScanOptionalPlugin };
    },
  },
];

import {
  Activity,
  Atom,
  Database,
  LineChart,
  Magnet,
  Orbit,
  SlidersHorizontal,
  Waves,
} from "lucide-react";

import type {
  AnalyzeModuleId,
  AnalyzeModuleManifest,
  AnalyzeModulePlugin,
} from "./analysisContextTypes";

type RegistryListener = () => void;

async function resolvePluginModule(
  loader: () => Promise<unknown>,
  moduleId: AnalyzeModuleId,
): Promise<{ readonly default: AnalyzeModulePlugin }> {
  const mod = (await loader()) as {
    readonly default?: AnalyzeModulePlugin;
    readonly plugin?: AnalyzeModulePlugin;
  };
  const resolved = mod?.default ?? mod?.plugin;
  if (!resolved) {
    throw new Error(
      `Analyze module "${moduleId}" did not export a default AnalyzeModulePlugin.`,
    );
  }
  return { default: resolved };
}

/**
 * The 6 built-in core Mauve Analyze Studio module manifests.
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
  {
    id: "analysis.postprocess",
    label: "Postprocess",
    icon: SlidersHorizontal,
    order: 60,
    core: true,
    acceptsSources: ["standalone-file", "folder-batch", "active-study", "saved-run"],
    acceptsDatasetKinds: [
      "time_trajectory",
      "stft_spectrogram",
      "core_trajectory",
      "dsf_1d",
      "dsf_3d",
      "folder_sweep_map",
      "folder_overlay_bundle",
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
        () => import("@/modules/analysis-postprocess/public"),
        "analysis.postprocess",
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
 * Plugin-first declarative registry for Mauve Analyze Studio modules
 * (supersedes ADR 0054 `kernel/analysis-modules/`).
 */
export class AnalyzeModuleRegistry {
  private readonly manifests = new Map<AnalyzeModuleId, AnalyzeModuleManifest>();
  private readonly enabledOptionalIds = new Set<AnalyzeModuleId>();
  private readonly loadedPlugins = new Map<AnalyzeModuleId, AnalyzeModulePlugin>();
  private readonly inflightLoads = new Map<AnalyzeModuleId, Promise<AnalyzeModulePlugin>>();
  private readonly listeners = new Set<RegistryListener>();
  private readonly initialManifests: readonly AnalyzeModuleManifest[];

  constructor(initialManifests: readonly AnalyzeModuleManifest[] = CORE_ANALYZE_MODULE_MANIFESTS) {
    this.initialManifests = [...initialManifests];
    for (const manifest of initialManifests) {
      this.manifests.set(manifest.id, manifest);
    }
  }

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
    return this.manifests.get(id);
  }

  registerManifest(
    manifest: AnalyzeModuleManifest,
    options: RegisterAnalyzeManifestOptions = {},
  ): () => void {
    this.manifests.set(manifest.id, manifest);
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
    return this.loadedPlugins.get(id);
  }

  async loadPlugin(id: AnalyzeModuleId): Promise<AnalyzeModulePlugin> {
    const cached = this.loadedPlugins.get(id);
    if (cached) return cached;

    const inflight = this.inflightLoads.get(id);
    if (inflight) return inflight;

    const manifest = this.manifests.get(id);
    if (!manifest) {
      throw new Error(`Analyze module "${id}" is not registered in ANALYZE_MODULE_REGISTRY.`);
    }

    const loadPromise = Promise.resolve(manifest.load())
      .then((mod) => {
        const plugin = mod?.default;
        if (!plugin) {
          throw new Error(
            `Analyze module "${id}" loader resolved without a default AnalyzeModulePlugin.`,
          );
        }
        this.loadedPlugins.set(id, plugin);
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

  subscribe(listener: RegistryListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  reset(): void {
    this.manifests.clear();
    this.enabledOptionalIds.clear();
    this.loadedPlugins.clear();
    this.inflightLoads.clear();
    for (const manifest of this.initialManifests) {
      this.manifests.set(manifest.id, manifest);
    }
    this.notify();
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createAnalyzeModuleRegistry(
  initialManifests: readonly AnalyzeModuleManifest[] = CORE_ANALYZE_MODULE_MANIFESTS,
): AnalyzeModuleRegistry {
  return new AnalyzeModuleRegistry(initialManifests);
}

export const ANALYZE_MODULE_REGISTRY = new AnalyzeModuleRegistry(
  CORE_ANALYZE_MODULE_MANIFESTS,
);

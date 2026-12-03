/**
 * Pure TypeScript layout planner and lazy plugin loader helper for `AnalyzeStudioHost`.
 *
 * Strictly physics-free: imports ONLY from `@/kernel/analysis` (zero imports
 * from `modules/analysis-{runs,dispersion,resonance,eigensolve,hysteresis,postprocess}`).
 */

import type {
  AnalyzeModuleId,
  AnalyzeModulePlugin,
  AnalyzeModuleRegistry,
  AnalyzeSpatialCapabilities,
  AnalyzeSplitMode,
  AnalyzeViewSurface,
} from "@/kernel/analysis";

import type { SpatialModeViewerMode } from "./spatialModeViewerModel";

export type AnalyzeStudioLayoutPlan =
  | {
      readonly kind: "charts-solo";
      readonly showMaster: true;
      readonly showSpatial: false;
      readonly spatialMode: null;
      readonly masterDefaultSize: 100;
      readonly detailDefaultSize: 0;
    }
  | {
      readonly kind: "spatial-solo";
      readonly showMaster: false;
      readonly showSpatial: true;
      readonly spatialMode: "2d" | "3d";
      readonly masterDefaultSize: 0;
      readonly detailDefaultSize: 100;
    }
  | {
      readonly kind: "master-detail";
      readonly showMaster: true;
      readonly showSpatial: true;
      readonly spatialMode: SpatialModeViewerMode;
      readonly masterDefaultSize: number;
      readonly detailDefaultSize: number;
    };

export type AnalyzePluginLoadState =
  | {
      readonly status: "loading";
      readonly moduleId: AnalyzeModuleId;
      readonly plugin: null;
      readonly error: null;
    }
  | {
      readonly status: "ready";
      readonly moduleId: AnalyzeModuleId;
      readonly plugin: AnalyzeModulePlugin;
      readonly error: null;
    }
  | {
      readonly status: "error";
      readonly moduleId: AnalyzeModuleId;
      readonly plugin: null;
      readonly error: string;
    };

/**
 * Resolves the internal Master-Detail layout plan owned exclusively by
 * `AnalyzeStudioHost` (`[Charts | Analyze 2D | Analyze 3D]` × `[Solo | + 2D | + 3D | A vs B]`),
 * without touching `ViewportTabHost` or external Live split state.
 */
export function resolveAnalyzeStudioLayout(
  viewSurface: AnalyzeViewSurface,
  splitMode: AnalyzeSplitMode,
  capabilities?: AnalyzeSpatialCapabilities | null,
): AnalyzeStudioLayoutPlan {
  if (viewSurface === "analyze-2d") {
    return {
      kind: "spatial-solo",
      showMaster: false,
      showSpatial: true,
      spatialMode: "2d",
      masterDefaultSize: 0,
      detailDefaultSize: 100,
    };
  }

  if (viewSurface === "analyze-3d") {
    return {
      kind: "spatial-solo",
      showMaster: false,
      showSpatial: true,
      spatialMode: "3d",
      masterDefaultSize: 0,
      detailDefaultSize: 100,
    };
  }

  if (splitMode === "split-2d" && capabilities?.supports2D !== false) {
    return {
      kind: "master-detail",
      showMaster: true,
      showSpatial: true,
      spatialMode: "2d",
      masterDefaultSize: 58,
      detailDefaultSize: 42,
    };
  }

  if (splitMode === "split-3d" && capabilities?.supports3D !== false) {
    return {
      kind: "master-detail",
      showMaster: true,
      showSpatial: true,
      spatialMode: "3d",
      masterDefaultSize: 58,
      detailDefaultSize: 42,
    };
  }

  if (splitMode === "compare-ab" && capabilities?.supportsCompareAB !== false) {
    return {
      kind: "master-detail",
      showMaster: true,
      showSpatial: true,
      spatialMode: "compare-ab",
      masterDefaultSize: 48,
      detailDefaultSize: 52,
    };
  }

  return {
    kind: "charts-solo",
    showMaster: true,
    showSpatial: false,
    spatialMode: null,
    masterDefaultSize: 100,
    detailDefaultSize: 0,
  };
}

/**
 * Loads an Analyze module plugin lazily via `ANALYZE_MODULE_REGISTRY.loadPlugin(moduleId)`
 * and returns a structured `AnalyzePluginLoadState` without throwing unhandled rejections.
 */
export async function loadAnalyzePluginState(
  registry: Pick<AnalyzeModuleRegistry, "getLoadedPlugin" | "loadPlugin">,
  moduleId: AnalyzeModuleId,
): Promise<AnalyzePluginLoadState> {
  const cached = registry.getLoadedPlugin(moduleId);
  if (cached) {
    return { status: "ready", moduleId, plugin: cached, error: null };
  }
  try {
    const plugin = await registry.loadPlugin(moduleId);
    return { status: "ready", moduleId, plugin, error: null };
  } catch (err) {
    const message =
      err instanceof Error ? err.message : `Failed to load analyze module "${moduleId}".`;
    return { status: "error", moduleId, plugin: null, error: message };
  }
}

export function extractErrorMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  if (typeof error === "string" && error.trim().length > 0) {
    return error;
  }
  return "An unexpected error occurred while rendering this analysis module.";
}

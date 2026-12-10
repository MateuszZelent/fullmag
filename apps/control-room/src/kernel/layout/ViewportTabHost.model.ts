import type { ViewportCompanion, ViewportCompanionPlacement } from "./layoutTypes";
import type { ModuleManifest } from "../types";
import type { WorkspaceSessionMode } from "./workspaceSessionMode";

export const ANALYZE_VIEWPORT_MODULE_ID = "analysis-plots";
export const LIVE_CHARTS_VIEWPORT_MODULE_ID = "live-charts";

export const LIVE_VIEWPORT_MODULE_IDS = [
  "viewport-3d",
  "field-map",
  "live-charts",
  "script-editor",
] as const;

export type ViewportTabDomain = "blue" | "teal" | "green" | "mauve" | "neutral";

export interface ViewportTabDisplayMeta {
  readonly shortLabel: string;
  readonly compactLabel: string;
  readonly domain: ViewportTabDomain;
  readonly isLive: boolean;
}

export interface ViewportSplitPreset {
  readonly companionId: string;
  readonly id: string;
  readonly label: string;
  readonly primaryId: string;
}

const PREFERRED_COMPANIONS: Readonly<Record<string, readonly string[]>> = {
  "field-map": ["live-charts", "viewport-3d", "script-editor"],
  "live-charts": ["field-map", "viewport-3d", "script-editor"],
  "script-editor": ["viewport-3d", "field-map", "live-charts"],
  "viewport-3d": ["script-editor", "field-map", "live-charts"],
  "analysis-plots": [],
};

/**
 * Curated split presets in `ViewportTabHost` are strictly Live-only (Call A).
 * `AnalyzeStudioHost` exclusively owns `[Solo | + 2D | + 3D | A vs B]`.
 */
export const CURATED_SPLIT_PRESETS: ReadonlyArray<ViewportSplitPreset> = [
  {
    id: "viewport-3d+field-map",
    label: "3D View + 2D View",
    primaryId: "viewport-3d",
    companionId: "field-map",
  },
  {
    id: "viewport-3d+live-charts",
    label: "3D View + Live Charts",
    primaryId: "viewport-3d",
    companionId: "live-charts",
  },
  {
    id: "field-map+live-charts",
    label: "2D View + Live Charts",
    primaryId: "field-map",
    companionId: "live-charts",
  },
];

/** Only `viewport-3d` owns a WebGL/R3F context (frontend.md §11). */
export function isWebGlViewportModule(moduleId: string): boolean {
  return moduleId === "viewport-3d";
}

export function isAnalyzeViewportModule(moduleId: string): boolean {
  return moduleId === ANALYZE_VIEWPORT_MODULE_ID;
}

export function isLiveChartsViewportModule(
  moduleId: string | null | undefined,
): boolean {
  return moduleId === LIVE_CHARTS_VIEWPORT_MODULE_ID;
}

export function isLiveViewportModule(moduleId: string): boolean {
  return (LIVE_VIEWPORT_MODULE_IDS as readonly string[]).includes(moduleId);
}

export function resolveViewportTabDisplayMeta(
  moduleId: string,
  fallbackTitle: string,
): ViewportTabDisplayMeta {
  switch (moduleId) {
    case "viewport-3d":
      return {
        shortLabel: "3D View",
        compactLabel: "3D",
        domain: "blue",
        isLive: true,
      };
    case "field-map":
      return {
        shortLabel: "2D View",
        compactLabel: "2D",
        domain: "teal",
        isLive: true,
      };
    case "live-charts":
      return {
        shortLabel: "Live Charts",
        compactLabel: "Live",
        domain: "green",
        isLive: true,
      };
    case "script-editor":
      return {
        shortLabel: "Script",
        compactLabel: "Code",
        domain: "neutral",
        isLive: true,
      };
    case ANALYZE_VIEWPORT_MODULE_ID:
      return {
        shortLabel: "Analyze",
        compactLabel: "Anlz",
        domain: "mauve",
        isLive: false,
      };
    default:
      return {
        shortLabel: fallbackTitle,
        compactLabel: fallbackTitle,
        domain: "neutral",
        isLive: true,
      };
  }
}

export function resolveViewportTabDisabledState(
  moduleId: string,
  sessionMode: WorkspaceSessionMode,
): { readonly disabled: boolean; readonly reason: string | null } {
  if (sessionMode === "live-session") {
    return { disabled: false, reason: null };
  }
  if (isAnalyzeViewportModule(moduleId)) {
    return { disabled: false, reason: null };
  }
  if (isLiveViewportModule(moduleId)) {
    return {
      disabled: true,
      reason: "Start or open a simulation session to use Live viewports.",
    };
  }
  return { disabled: false, reason: null };
}

/**
 * Validates whether `candidateModuleId` may be mounted in a split view alongside
 * `activeModuleId`. Prevents duplicate module instances, forbids pairing with
 * `"analysis-plots"` (Call A), and enforces at most one active WebGL context
 * across the center viewport host.
 */
export function canPairAsViewportCompanion(
  activeModuleId: string,
  candidateModuleId: string,
): boolean {
  if (!activeModuleId || !candidateModuleId || activeModuleId === candidateModuleId) {
    return false;
  }
  if (
    isAnalyzeViewportModule(activeModuleId) ||
    isAnalyzeViewportModule(candidateModuleId)
  ) {
    return false;
  }
  if (
    isWebGlViewportModule(activeModuleId) &&
    isWebGlViewportModule(candidateModuleId)
  ) {
    return false;
  }
  return true;
}

export function filterAllowedViewportModules(
  modules: readonly ModuleManifest[],
  allowedModuleIds?: readonly string[],
): ModuleManifest[] {
  if (!allowedModuleIds || allowedModuleIds.length === 0) {
    return [...modules];
  }
  const allowed = new Set(allowedModuleIds);
  const filtered = modules.filter((module) => allowed.has(module.id));
  return filtered.length > 0 ? filtered : [...modules];
}

export function selectActiveViewportModule(
  modules: readonly ModuleManifest[],
  activeModuleId: string,
): ModuleManifest | null {
  return (
    modules.find((module) => module.id === activeModuleId) ??
    modules[0] ??
    null
  );
}

export function resolveViewportCompanionModule(
  modules: readonly ModuleManifest[],
  activeModule: ModuleManifest | null,
  companion: ViewportCompanion | null,
): ModuleManifest | null {
  if (!activeModule || !companion) return null;
  if (!canPairAsViewportCompanion(activeModule.id, companion.moduleId)) {
    return null;
  }
  return modules.find((module) => module.id === companion.moduleId) ?? null;
}

export function availableCompanionModules(
  modules: readonly ModuleManifest[],
  activeModuleId: string,
): ModuleManifest[] {
  return modules.filter((module) =>
    canPairAsViewportCompanion(activeModuleId, module.id),
  );
}

export function selectDefaultCompanionModule(
  modules: readonly ModuleManifest[],
  activeModuleId: string,
): ModuleManifest | null {
  const candidates = availableCompanionModules(modules, activeModuleId);
  if (candidates.length === 0) return null;
  const preferredOrder = PREFERRED_COMPANIONS[activeModuleId] ?? [];
  for (const preferredId of preferredOrder) {
    const match = candidates.find((module) => module.id === preferredId);
    if (match) return match;
  }
  return candidates[0] ?? null;
}

export function resolveSplitCompanionPresets(
  modules: readonly ModuleManifest[],
): ViewportSplitPreset[] {
  const registeredIds = new Set(modules.map((module) => module.id));
  return CURATED_SPLIT_PRESETS.filter(
    (preset) =>
      registeredIds.has(preset.primaryId) &&
      registeredIds.has(preset.companionId) &&
      canPairAsViewportCompanion(preset.primaryId, preset.companionId),
  );
}

export function toggleViewportCompanionPlacement(
  placement: ViewportCompanionPlacement,
): ViewportCompanionPlacement {
  return placement === "below" ? "beside" : "below";
}

export function countActiveWebGlViewports(
  activeModule: ModuleManifest | null,
  companionModule: ModuleManifest | null,
): number {
  let count = 0;
  if (activeModule && isWebGlViewportModule(activeModule.id)) count += 1;
  if (companionModule && isWebGlViewportModule(companionModule.id)) count += 1;
  return count;
}

export const __viewportTabHostTestUtils = {
  ANALYZE_VIEWPORT_MODULE_ID,
  CURATED_SPLIT_PRESETS,
  LIVE_CHARTS_VIEWPORT_MODULE_ID,
  LIVE_VIEWPORT_MODULE_IDS,
  availableCompanionModules,
  canPairAsViewportCompanion,
  countActiveWebGlViewports,
  filterAllowedViewportModules,
  isAnalyzeViewportModule,
  isLiveChartsViewportModule,
  isLiveViewportModule,
  isWebGlViewportModule,
  resolveSplitCompanionPresets,
  resolveViewportCompanionModule,
  resolveViewportTabDisabledState,
  resolveViewportTabDisplayMeta,
  selectActiveViewportModule,
  selectDefaultCompanionModule,
  toggleViewportCompanionPlacement,
};

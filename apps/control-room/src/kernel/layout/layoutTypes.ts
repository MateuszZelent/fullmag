import type { SlotId } from "../types";
import type { ModuleId } from "../types";

/**
 * Ribbon tab identifiers — kernel-canonical set.
 * Modules reference these when contributing ribbon groups.
 */
export type RibbonTabId =
  | "home"
  | "view"
  | "definitions"
  | "geometry"
  | "materials"
  | "physics"
  | "mesh"
  | "study"
  | "results"
  | "automation";

export type PanelPosition = "left" | "right" | "bottom";

export type BottomPanelTabId =
  | "diagnostics"
  | "engine"
  | "logs"
  | "operations"
  | "problems"
  | "quick-chart"
  | "telemetry";

/** Kernel-owned workspace compositions; modules never create a second shell. */
export type WorkspaceLayoutPresetId = "workspace.results.frequency-domain";

export type ViewportCompanionPlacement = "beside" | "below";

export type CenterPaneFocus = "primary" | "companion";

export const VIEWPORT_MAIN_MODULE_IDS = [
  "viewport-3d",
  "field-map",
  "live-charts",
  "analysis-plots",
  "script-editor",
] as const;

export type KnownViewportMainModuleId = (typeof VIEWPORT_MAIN_MODULE_IDS)[number];

/**
 * A second viewport-main module shown next to the active one, e.g. the 3D
 * viewport beside an analysis chart or script editor (ADR 0054, ADR 0091).
 * Each module still has a single mounted instance; `reversed` swaps which
 * visual slot (left/top vs right/bottom) each surface portals into without
 * remounting either surface.
 */
export interface ViewportCompanion {
  moduleId: ModuleId;
  placement: ViewportCompanionPlacement;
  reversed?: boolean;
}

/**
 * Returns true when `moduleId` is currently mounted and visible in the center
 * workspace — either as the primary surface or as the split companion.
 */
export function isCenterModuleVisible(
  layout:
    | {
        activeViewportMainModuleId: ModuleId;
        viewportCompanion?: Pick<ViewportCompanion, "moduleId"> | null;
      }
    | null
    | undefined,
  moduleId: ModuleId,
): boolean {
  if (!layout) return false;
  return (
    layout.activeViewportMainModuleId === moduleId ||
    layout.viewportCompanion?.moduleId === moduleId
  );
}

export interface LayoutState {
  /** Currently active ribbon tab */
  activeModuleTab: RibbonTabId;
  /** Transient source selected in the Results navigator. */
  resultsSource?: "current" | "saved";
  /** Active center viewport surface module */
  activeViewportMainModuleId: ModuleId;
  /** Last spatial center surface, retained while a non-spatial module is active. */
  lastSpatialViewportMainModuleId?: "field-map" | "viewport-3d";
  /** Optional second center surface shown in a split with the active one (Live-only). */
  viewportCompanion?: ViewportCompanion | null;
  /** Which center pane receives tab selections when split view is active. */
  focusedCenterPane?: CenterPaneFocus;
  /** Live split companion suspended while Analyze Studio owns its internal split. */
  suspendedViewportCompanion?: ViewportCompanion | null;
  /** Panel visibility */
  panelVisible: Record<PanelPosition, boolean>;
  /** Selected tab in the shared bottom diagnostics surface. */
  activeBottomPanelTab: BottomPanelTabId;
  /** Which slot currently has keyboard/interaction focus */
  focusedSlot: SlotId | null;
}

export const DEFAULT_LAYOUT: LayoutState = {
  activeModuleTab: "home",
  resultsSource: "current",
  activeBottomPanelTab: "telemetry",
  activeViewportMainModuleId: "viewport-3d",
  lastSpatialViewportMainModuleId: "viewport-3d",
  focusedCenterPane: "primary",
  panelVisible: { left: true, right: true, bottom: true },
  focusedSlot: null,
};

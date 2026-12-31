import {
  analysisContextStore,
  ANALYZE_VIEWPORT_MODULE_ID,
  buildActiveStudySourceId,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
  type AnalysisContextStore,
  type AnalysisSource,
  type AnalyzeModuleId,
  type AnalyzeOpenIntentKind,
  type AnalyzeSplitMode,
  type AnalyzeViewSurface,
} from "@/kernel/analysis";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import type {
  FrozenSpinsDefinition,
  LiveStatusResource,
  VisualizationStatePatch,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";
import { normalizeQuantityIdOrDefault } from "@/kernel/api/quantityIds";
import type {
  CommandContext,
  CommandContribution,
  CommandResult,
} from "@/kernel/commands/commandTypes";
import {
  visualizationTargetIdForSceneObject,
  type Selection,
} from "@/kernel/selection/selectionTypes";
import type { SceneObjectPresentationRole } from "@/shared/domain/physics/objectMagneticModel";
import {
  MODEL_FROZEN_SPIN_PATH,
  MODEL_FROZEN_SPINS_PATH,
  MODEL_SCENE_PATH,
  VISUALIZATION_STATE_PATH,
} from "@/kernel/api/apiPaths";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import { resolveSessionDiscretization } from "@/kernel/resources/sessionDiscretization";
import { resolveActiveLaneOperation } from "@/kernel/resources/useActiveLaneCapabilities";
import { beginPlanarMonitorDraft } from "@/kernel/workspace/crossSectionWorkspace";
import { addAbsorbingBoundaryCommand } from "./absorbingBoundaryCommand";
import { cycleRibbonDensity } from "./ribbonPreference";
import {
  BACKEND_INTERACTION_IDS,
  findInteractionSpec,
  interactionAvailabilityForDiscretization,
  normalizeInteractionDiscretization,
  type InteractionDiscretization,
  type PhysicsInteractionId,
} from "@/shared/domain/physics/interactions";
import {
  AIRBOX_VISUALIZATION_TARGET,
  airboxLocalVisualizationPatchFromTargetPatch,
  airboxVisualizationStatePatchFromTargetPatch,
  hasVisualizationStatePatch,
  mergeVisualizationStateTargetOverride,
  persistentVisualizationTargetPatch,
  removeTargetOverrideField,
  resetAirboxVisualizationState,
  visualizationStateOverrideMatchesTarget,
  visualizationStatePatchFromDefaultTargetPatch,
  visualizationTargetKey,
  visualizationTargetUnsupportedPatchFields,
  type ViewportTargetRenderingPreferences,
  type VisualizationTargetKind,
  type VisualizationTargetPatch,
  type VisualizationTargetRef,
} from "@/kernel/visualization/ObjectVisualizationController";

export const RIBBON_ANALYSIS_SHOW_CHART_COMMAND = "ribbon.analysis.show-chart";
export const RIBBON_ANALYSIS_SHOW_FIELD_COMMAND = "ribbon.analysis.show-field";
export const RIBBON_ANALYSIS_SHOW_CHART_AND_FIELD_COMMAND = "ribbon.analysis.show-chart-and-field";
export const RIBBON_RESULTS_OPEN_ANALYZE_COMMAND = "ribbon.results.open-analyze";
export const RIBBON_RESULTS_ADD_ANALYSIS_COMMAND = "ribbon.results.add-analysis";
export const RIBBON_RESULTS_OPEN_POSTPROCESS_COMMAND = "ribbon.results.open-postprocess";
export const RIBBON_RESULTS_OPEN_FOLDER_BATCH_COMMAND = "ribbon.results.open-folder-batch";
export const RIBBON_RESULTS_COMPARE_RUNS_COMMAND = "ribbon.results.compare-runs";
export const RIBBON_RESULTS_COMPARE_MODES_AB_COMMAND = "ribbon.results.compare-modes-ab";
export const RIBBON_RESULTS_LAYOUT_CHARTS_COMMAND = "ribbon.results.layout-charts";
export const RIBBON_RESULTS_LAYOUT_2D_COMMAND = "ribbon.results.layout-2d";
export const RIBBON_RESULTS_LAYOUT_3D_COMMAND = "ribbon.results.layout-3d";
export const RIBBON_RESULTS_LAYOUT_SPLIT_2D_COMMAND = "ribbon.results.layout-split-2d";
export const RIBBON_RESULTS_LAYOUT_SPLIT_3D_COMMAND = "ribbon.results.layout-split-3d";
export const RIBBON_RESULTS_EXPORT_FIGURE_COMMAND = "ribbon.results.export-figure";
export const RIBBON_RESULTS_COPY_PYTHON_COMMAND = "ribbon.results.copy-python";
export const RIBBON_RESULTS_EXPORT_DATA_COMMAND = "ribbon.results.export-data";
export const RIBBON_VISUALIZATION_PATCH_STATE_COMMAND =
  "ribbon.visualization.patch-state";
export const RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND =
  "ribbon.visualization.apply-global-quantity";
export const RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND =
  "ribbon.visualization.patch-defaults";
export const RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND =
  "ribbon.visualization.patch-target";
const RIBBON_VISUALIZATION_CLEAR_TARGET_COMMAND =
  "ribbon.visualization.clear-target";
export const RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND =
  "ribbon.visualization.patch-airbox";
export const RIBBON_VISUALIZATION_RESET_AIRBOX_COMMAND =
  "ribbon.visualization.reset-airbox";
export const RIBBON_SELECTION_FOCUS_AIRBOX_COMMAND =
  "ribbon.selection.focus-airbox";
export const RIBBON_SELECTION_SELECT_TARGET_COMMAND =
  "ribbon.selection.select-target";
export const RIBBON_INSPECTOR_OPEN_VISUALIZATION_COMMAND =
  "ribbon.inspector.open-visualization";
export const RIBBON_INSPECTOR_OPEN_AIRBOX_SETTINGS_COMMAND =
  "ribbon.inspector.open-airbox-settings";
export const RIBBON_INSPECTOR_OPEN_MAGNETIC_TEXTURE_COMMAND =
  "ribbon.inspector.open-magnetic-texture";
export const RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND =
  "ribbon.physics.select-interaction";
export const RIBBON_PHYSICS_CREATE_FIELD_DRIVE_COMMAND =
  "ribbon.physics.create-field-drive";
export const RIBBON_PHYSICS_CREATE_MASK_ANTENNA_COMMAND =
  "ribbon.physics.create-mask-antenna";
export const RIBBON_PHYSICS_CREATE_SPIN_TRANSPORT_COMMAND =
  "ribbon.physics.create-spin-transport";
export const RIBBON_PHYSICS_CREATE_SPIN_INTERFACE_COMMAND =
  "ribbon.physics.create-spin-interface";
export const RIBBON_PHYSICS_CREATE_TUNNEL_BARRIER_COMMAND =
  "ribbon.physics.create-tunnel-barrier";
export const RIBBON_PHYSICS_CREATE_EXCHANGE_BIAS_COMMAND =
  "ribbon.physics.create-exchange-bias";
export const RIBBON_PHYSICS_CREATE_INTERFACIAL_ANISOTROPY_COMMAND =
  "ribbon.physics.create-interfacial-anisotropy";
export const RIBBON_PHYSICS_CREATE_EXTERNAL_CIRCUIT_COMMAND =
  "ribbon.physics.create-external-circuit";
export const RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND =
  "ribbon.physics.create-frozen-spins";
export const RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND =
  "ribbon.physics.create-mechanical-bc";
export const RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND =
  "ribbon.physics.create-acoustic-drive";
export const RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND =
  "ribbon.physics.create-electric-bc";
export const RIBBON_PHYSICS_CREATE_MECHANICAL_INTERFACE_COMMAND =
  "ribbon.physics.create-mechanical-interface";
export const RIBBON_CROSS_SECTION_BEGIN_DRAFT_COMMAND =
  "ribbon.cross-section.begin-draft";
export const RIBBON_GEOMETRY_MOVE_SELECTED_COMMAND = "geometry.move-selected";

interface PatchDefaultsInput {
  clearConflictingOverrides?: boolean;
  patch: VisualizationTargetPatch;
  targetKinds: VisualizationTargetKind[];
}

export interface RibbonSelectTargetInput {
  objectId?: string;
  objectLabel?: string;
  objectRole?: SceneObjectPresentationRole;
  tab?: "view" | "geometry" | "materials" | "physics" | "mesh";
  targetKind: "all" | "airbox" | "object";
}

export interface RibbonOpenVisualizationInspectorInput {
  objectId?: string;
  objectLabel?: string;
  objectRole?: SceneObjectPresentationRole;
  targetKind: "airbox" | "object";
}

export interface RibbonOpenMagneticTextureInspectorInput {
  objectId?: string;
  objectLabel?: string;
  objectRole?: SceneObjectPresentationRole;
}

interface PatchTargetInput {
  patch: VisualizationTargetPatch;
  target: VisualizationTargetRef;
}

export interface ApplyGlobalQuantityInput {
  activeQuantityId: string;
  clearTargetQuantities?: boolean;
  requiresConfirmation?: boolean;
  targetQuantityOverrideCount?: number;
}

export function visualizationStateCommandInput(
  patch: VisualizationStatePatch,
): VisualizationStatePatch {
  return patch;
}

export function globalQuantityCommandInput(
  activeQuantityId: string,
  clearTargetQuantities = false,
  requiresConfirmation = false,
  targetQuantityOverrideCount = 0,
): ApplyGlobalQuantityInput {
  return {
    activeQuantityId: normalizeQuantityIdOrDefault(activeQuantityId),
    clearTargetQuantities,
    requiresConfirmation,
    targetQuantityOverrideCount,
  };
}

export function visualizationDefaultsCommandInput(
  patch: VisualizationTargetPatch,
  targetKinds: VisualizationTargetKind[] = ["object", "part", "fdm-native-layer"],
  options: { clearConflictingOverrides?: boolean } = {},
): PatchDefaultsInput {
  return {
    patch,
    targetKinds,
    ...(options.clearConflictingOverrides ? { clearConflictingOverrides: true } : {}),
  };
}

export function selectRibbonTargetCommandInput(
  input: RibbonSelectTargetInput,
): RibbonSelectTargetInput {
  return input;
}

export function openVisualizationInspectorCommandInput(
  input: RibbonOpenVisualizationInspectorInput,
): RibbonOpenVisualizationInspectorInput {
  return input;
}

export function openMagneticTextureInspectorCommandInput(
  input: RibbonOpenMagneticTextureInspectorInput = {},
): RibbonOpenMagneticTextureInspectorInput {
  return input;
}

export function visualizationTargetCommandInput(
  target: VisualizationTargetRef,
  patch: VisualizationTargetPatch,
): PatchTargetInput {
  return { patch, target };
}

export function visualizationAirboxCommandInput(
  patch: VisualizationTargetPatch,
): VisualizationTargetPatch {
  return patch;
}

export const RIBBON_COMMANDS: CommandContribution[] = [
  {
    id: "ribbon.display.cycle-density",
    title: "Cycle ribbon density",
    group: "ribbon-display",
    category: "View",
    scope: "global",
    shortcut: "Ctrl+F1",
    run: () => {
      cycleRibbonDensity();
      return { status: "completed" };
    },
  },
  {
    id: RIBBON_ANALYSIS_SHOW_CHART_COMMAND,
    title: "Show analysis charts",
    group: "ribbon-analysis",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) => {
      const state = getRibbonAnalysisContext(context).get();
      return (
        context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
        state.viewSurface === "charts" &&
        state.splitMode === "solo"
      );
    },
    run: (context) => applyAnalyzeSurfaceLayout(context, { viewSurface: "charts", splitMode: "solo" }),
  },
  {
    id: RIBBON_ANALYSIS_SHOW_FIELD_COMMAND,
    title: "Show Analyze 3D field",
    group: "ribbon-analysis",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) => {
      const state = getRibbonAnalysisContext(context).get();
      return (
        context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
        state.viewSurface === "analyze-3d" &&
        state.splitMode === "solo"
      );
    },
    run: (context) => applyAnalyzeSurfaceLayout(context, { viewSurface: "analyze-3d", splitMode: "solo" }),
  },
  {
    id: RIBBON_ANALYSIS_SHOW_CHART_AND_FIELD_COMMAND,
    title: "Show analysis charts and Analyze 3D side by side",
    group: "ribbon-analysis",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) =>
      context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
      getRibbonAnalysisContext(context).get().splitMode === "split-3d",
    run: (context) => applyAnalyzeSurfaceLayout(context, { viewSurface: "charts", splitMode: "split-3d" }),
  },
  {
    id: RIBBON_RESULTS_OPEN_ANALYZE_COMMAND,
    title: "Open in Analyze Studio",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) =>
      context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID,
    run: (context) => openRibbonAnalyzeTarget(context),
  },
  {
    id: RIBBON_RESULTS_ADD_ANALYSIS_COMMAND,
    title: "Add Analysis",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) =>
      context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
      analyzeShellState.getSnapshot().leftDrawerView === "analyze-catalog",
    run: (context) => {
      if (!context.layout) {
        return { status: "failed", message: "Workspace layout is unavailable." };
      }
      analyzeShellState.setLeftDrawerView("analyze-catalog");
      context.layout.setPanelVisible("left", true);
      context.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
      context.layout.setFocusedSlot("viewport-main");
      return { status: "completed", message: "Opened Add Analysis catalog." };
    },
  },
  {
    id: RIBBON_RESULTS_OPEN_POSTPROCESS_COMMAND,
    title: "Postprocess .zarr / .h5 trajectory",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) =>
      context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
      getRibbonAnalysisContext(context).get().activeModuleId === "analysis.fft-spectrum",
    run: (context) =>
      openRibbonAnalyzeTarget(context, {
        moduleId: "analysis.fft-spectrum",
        openIntent: "create-draft",
      }),
  },
  {
    id: RIBBON_RESULTS_OPEN_FOLDER_BATCH_COMMAND,
    title: "Open simulation folder or batch sweep",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) =>
      context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
      getRibbonAnalysisContext(context).get().activeModuleId === "analysis.runs",
    run: (context) =>
      openRibbonAnalyzeTarget(context, {
        moduleId: "analysis.runs",
        openIntent: "open-source",
        rightToolId: "runs-summary",
      }),
  },
  {
    id: RIBBON_RESULTS_COMPARE_RUNS_COMMAND,
    title: "Compare Runs",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    run: async (context) => {
      const source = resolveRibbonAnalysisSource(context);
      getRibbonAnalysisContext(context).pinCompareSource(source);
      return openRibbonAnalyzeTarget(context, {
        moduleId: "analysis.comparison",
        openIntent: "create-draft",
      });
    },
  },
  {
    id: RIBBON_RESULTS_COMPARE_MODES_AB_COMMAND,
    title: "Compare Mode A vs B",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) =>
      context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
      getRibbonAnalysisContext(context).get().splitMode === "compare-ab",
    run: (context) => applyAnalyzeSurfaceLayout(context, { splitMode: "compare-ab" }),
  },
  {
    id: RIBBON_RESULTS_LAYOUT_CHARTS_COMMAND,
    title: "Analyze Charts surface",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) => {
      const state = getRibbonAnalysisContext(context).get();
      return (
        context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
        state.viewSurface === "charts" &&
        state.splitMode === "solo"
      );
    },
    run: (context) => applyAnalyzeSurfaceLayout(context, { viewSurface: "charts", splitMode: "solo" }),
  },
  {
    id: RIBBON_RESULTS_LAYOUT_2D_COMMAND,
    title: "Analyze 2D spatial surface",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) => {
      const state = getRibbonAnalysisContext(context).get();
      return (
        context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
        state.viewSurface === "analyze-2d" &&
        state.splitMode === "solo"
      );
    },
    run: (context) => applyAnalyzeSurfaceLayout(context, { viewSurface: "analyze-2d", splitMode: "solo" }),
  },
  {
    id: RIBBON_RESULTS_LAYOUT_3D_COMMAND,
    title: "Analyze 3D spatial surface",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) => {
      const state = getRibbonAnalysisContext(context).get();
      return (
        context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
        state.viewSurface === "analyze-3d" &&
        state.splitMode === "solo"
      );
    },
    run: (context) => applyAnalyzeSurfaceLayout(context, { viewSurface: "analyze-3d", splitMode: "solo" }),
  },
  {
    id: RIBBON_RESULTS_LAYOUT_SPLIT_2D_COMMAND,
    title: "Analyze Split +2D surface",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) =>
      context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
      getRibbonAnalysisContext(context).get().splitMode === "split-2d",
    run: (context) => applyAnalyzeSurfaceLayout(context, { splitMode: "split-2d" }),
  },
  {
    id: RIBBON_RESULTS_LAYOUT_SPLIT_3D_COMMAND,
    title: "Analyze Split +3D surface",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    isActive: (context) =>
      context.layout?.get().activeViewportMainModuleId === ANALYZE_VIEWPORT_MODULE_ID &&
      getRibbonAnalysisContext(context).get().splitMode === "split-3d",
    run: (context) => applyAnalyzeSurfaceLayout(context, { splitMode: "split-3d" }),
  },
  {
    id: RIBBON_RESULTS_EXPORT_FIGURE_COMMAND,
    title: "Export Publication Figure",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    run: (context) =>
      openRibbonAnalyzeTarget(context, {
        moduleId: getRibbonAnalysisContext(context).get().activeModuleId,
        rightToolId: "export",
      }),
  },
  {
    id: RIBBON_RESULTS_COPY_PYTHON_COMMAND,
    title: "Copy reproducible Python script",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: () => true,
    run: async (context) => {
      const source = resolveRibbonAnalysisSource(context);
      const state = getRibbonAnalysisContext(context).get();
      const snippet = buildRibbonAnalysisPythonSnippet(source, state.activeModuleId);
      try {
        if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(snippet);
        }
      } catch {
        // Clipboard permission unavailable in headless/non-secure contexts.
      }
      if (context.layout) {
        await openRibbonAnalyzeTarget(context, {
          moduleId: state.activeModuleId,
          rightToolId: "export",
        });
      }
      return {
        status: "completed",
        message: `Prepared Python analysis script for ${source.label}.`,
      };
    },
  },
  {
    id: RIBBON_RESULTS_EXPORT_DATA_COMMAND,
    title: "Export analysis data",
    group: "ribbon-results",
    category: "Results",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.layout),
    disabledReason: (context) => (context.layout ? null : "Workspace layout is unavailable."),
    run: (context) =>
      openRibbonAnalyzeTarget(context, {
        moduleId: getRibbonAnalysisContext(context).get().activeModuleId,
        rightToolId: "export",
      }),
  },
  {
    id: RIBBON_GEOMETRY_MOVE_SELECTED_COMMAND,
    title: "Move selected object",
    group: "ribbon-geometry",
    category: "Geometry",
    scope: "selection",
    isEnabled: (context) => moveSelectedDisabledReason(context) === null,
    disabledReason: moveSelectedDisabledReason,
    isActive: (context) => {
      const objectId = selectedSceneObjectId(context);
      return Boolean(
        objectId && context.objectMoveTool?.getSnapshot()?.objectId === objectId,
      );
    },
    run: (context) => {
      const reason = moveSelectedDisabledReason(context);
      const objectId = selectedSceneObjectId(context);
      if (reason || !objectId || !context.objectMoveTool) {
        return { message: reason ?? "Move tool state is unavailable.", status: "failed" };
      }
      context.objectMoveTool.activate(objectId);
      context.layout?.setActiveViewportMainModule("viewport-3d");
      context.layout?.setFocusedSlot("viewport-main");
      return { status: "completed" };
    },
  },
  {
    id: RIBBON_VISUALIZATION_PATCH_STATE_COMMAND,
    title: "Patch Visualization State",
    group: "ribbon-visualization",
    category: "View",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.api),
    disabledReason: (context) =>
      context.api ? null : "Control Room API is not available.",
    run: patchVisualizationStateFromCommand,
  },
  {
    id: RIBBON_VISUALIZATION_APPLY_GLOBAL_QUANTITY_COMMAND,
    title: "Apply Global Visualization Quantity",
    group: "ribbon-visualization",
    category: "View",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.api),
    disabledReason: (context) =>
      context.api ? null : "Control Room API is not available.",
    run: applyGlobalQuantityFromCommand,
  },
  {
    id: RIBBON_VISUALIZATION_PATCH_DEFAULTS_COMMAND,
    title: "Patch Visualization Defaults",
    group: "ribbon-visualization",
    category: "View",
    scope: "workspace",
    run: patchVisualizationDefaultsFromCommand,
  },
  {
    id: RIBBON_VISUALIZATION_PATCH_TARGET_COMMAND,
    title: "Patch Visualization Target",
    group: "ribbon-visualization",
    category: "View",
    scope: "workspace",
    run: patchVisualizationTargetFromCommand,
  },
  {
    id: RIBBON_VISUALIZATION_CLEAR_TARGET_COMMAND,
    title: "Clear Visualization Target Overrides",
    group: "ribbon-visualization",
    category: "View",
    scope: "workspace",
    run: clearVisualizationTargetFromCommand,
  },
  {
    id: RIBBON_VISUALIZATION_PATCH_AIRBOX_COMMAND,
    title: "Patch Airbox Visualization",
    group: "ribbon-visualization",
    category: "View",
    scope: "workspace",
    isEnabled: (context) => airboxCommandDisabledReason(context) === null,
    disabledReason: airboxCommandDisabledReason,
    run: patchAirboxVisualizationFromCommand,
  },
  {
    id: RIBBON_VISUALIZATION_RESET_AIRBOX_COMMAND,
    title: "Reset Airbox Visualization",
    group: "ribbon-visualization",
    category: "View",
    scope: "workspace",
    isEnabled: (context) => airboxCommandDisabledReason(context) === null,
    disabledReason: airboxCommandDisabledReason,
    run: resetAirboxVisualizationFromCommand,
  },
  {
    id: RIBBON_SELECTION_FOCUS_AIRBOX_COMMAND,
    title: "Focus Airbox",
    group: "ribbon-selection",
    category: "View",
    scope: "workspace",
    isEnabled: (context) =>
      Boolean(context.selection) && airboxCommandDisabledReason(context) === null,
    disabledReason: (context) =>
      context.selection
        ? airboxCommandDisabledReason(context)
        : "Selection controller is not available.",
    run: focusAirboxFromCommand,
  },
  {
    id: RIBBON_SELECTION_SELECT_TARGET_COMMAND,
    title: "Select Ribbon Target",
    group: "ribbon-selection",
    category: "View",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) =>
      context.selection ? null : "Selection controller is not available.",
    run: selectRibbonTargetFromCommand,
  },
  {
    id: RIBBON_INSPECTOR_OPEN_VISUALIZATION_COMMAND,
    title: "Open Target Visualization Inspector",
    group: "ribbon-selection",
    category: "View",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) =>
      context.selection ? null : "Selection controller is not available.",
    run: openVisualizationInspectorFromCommand,
  },
  {
    id: RIBBON_INSPECTOR_OPEN_AIRBOX_SETTINGS_COMMAND,
    title: "Open Airbox Settings",
    group: "ribbon-selection",
    category: "View",
    scope: "workspace",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) =>
      context.selection ? null : "Selection controller is not available.",
    run: openAirboxSettingsFromCommand,
  },
  {
    id: RIBBON_INSPECTOR_OPEN_MAGNETIC_TEXTURE_COMMAND,
    title: "Open Magnetic Texture Inspector",
    group: "ribbon-selection",
    category: "Materials",
    scope: "selection",
    isEnabled: (context) => openMagneticTextureInspectorDisabledReason(context) === null,
    disabledReason: openMagneticTextureInspectorDisabledReason,
    run: openMagneticTextureInspectorFromCommand,
  },
  {
    id: RIBBON_CROSS_SECTION_BEGIN_DRAFT_COMMAND,
    title: "Create Planar Monitor",
    group: "ribbon-visualization",
    category: "View",
    scope: "workspace",
    run: beginCrossSectionDraftFromCommand,
  },
  addAbsorbingBoundaryCommand,
  {
    id: RIBBON_PHYSICS_CREATE_FROZEN_SPINS_COMMAND,
    title: "Create Frozen Spins",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: frozenSpinsCommandEnabled,
    disabledReason: frozenSpinsCommandDisabledReason,
    run: createFrozenSpinsFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_FIELD_DRIVE_COMMAND,
    title: "Create Global Field Drive",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createFieldDriveFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_MECHANICAL_BC_COMMAND,
    title: "Create Mechanical Boundary Condition",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createMechanicalBcFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_ACOUSTIC_DRIVE_COMMAND,
    title: "Create Acoustic Drive",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createAcousticDriveFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_ELECTRIC_BC_COMMAND,
    title: "Create Electric Boundary Condition",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createElectricBcFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_MECHANICAL_INTERFACE_COMMAND,
    title: "Create Mechanical Interface",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createMechanicalInterfaceFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_MASK_ANTENNA_COMMAND,
    title: "Create Mask Antenna",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createMaskAntennaFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_SPIN_TRANSPORT_COMMAND,
    title: "Create Spin Transport / SHE",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createSpinTransportFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_SPIN_INTERFACE_COMMAND,
    title: "Create Spin Interface",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createSpinInterfaceFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_TUNNEL_BARRIER_COMMAND,
    title: "Create Tunnel Barrier",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createTunnelBarrierFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_EXCHANGE_BIAS_COMMAND,
    title: "Create Exchange Bias Interface",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createExchangeBiasFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_INTERFACIAL_ANISOTROPY_COMMAND,
    title: "Create Interfacial Anisotropy",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createInterfacialAnisotropyFromCommand,
  },
  {
    id: RIBBON_PHYSICS_CREATE_EXTERNAL_CIRCUIT_COMMAND,
    title: "Create External Circuit",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) => Boolean(context.selection),
    disabledReason: (context) => context.selection
      ? null
      : "Selection controller is not available.",
    run: createExternalCircuitFromCommand,
  },
  {
    id: RIBBON_PHYSICS_SELECT_INTERACTION_COMMAND,
    title: "Select Physics Interaction",
    group: "ribbon-physics",
    category: "Physics",
    scope: "selection",
    isEnabled: (context) =>
      Boolean(context.selection) && physicsInteractionOperation(context).enabled,
    disabledReason: (context) => {
      if (!context.selection) return "Selection controller is not available.";
      const operation = physicsInteractionOperation(context);
      return operation.enabled ? null : operation.reason;
    },
    run: selectPhysicsInteractionFromCommand,
  },
];

function getRibbonAnalysisContext(context: CommandContext): AnalysisContextStore {
  return context.analysisContext ?? analysisContextStore;
}

function resolveLiveStageIdForRibbon(
  context: CommandContext,
  status: Partial<LiveStatusResource> | null | undefined,
): string | undefined {
  const selectionRef = context.selection?.get?.()?.ref;
  if (selectionRef?.type === "study-stage") {
    const selectedId = selectionRef.stageId?.trim();
    if (selectedId && selectedId !== "hysteresis") return selectedId;
  }

  const stageExecRec = asRecord(asRecord(status)?.stage_execution);
  const rawExecStages = Array.isArray(stageExecRec?.stages)
    ? stageExecRec.stages
    : [];
  const hysteresisExecStages = rawExecStages
    .map((entry) => asRecord(entry))
    .filter(
      (st): st is Record<string, unknown> =>
        st !== null &&
        (st.kind === "hysteresis" || st.kind === "flat_hysteresis"),
    );
  const pickedExec =
    hysteresisExecStages.find((st) => st.status === "running") ??
    [...hysteresisExecStages].reverse().find((st) => st.status === "completed") ??
    hysteresisExecStages[0];
  if (pickedExec) {
    const authored =
      typeof pickedExec.authored_stage_id === "string"
        ? pickedExec.authored_stage_id.trim()
        : "";
    const rawId =
      typeof pickedExec.stage_id === "string" ? pickedExec.stage_id.trim() : "";
    const id = authored || rawId;
    if (id) return id;
  }

  const rawScene = context.resourceData?.[MODEL_SCENE_PATH];
  const sceneRec = asRecord(rawScene);
  const sceneData = asRecord(sceneRec?.data ?? rawScene);
  const studyRec = asRecord(sceneData?.study);
  const sceneStages = Array.isArray(studyRec?.stages) ? studyRec.stages : [];
  for (let idx = 0; idx < sceneStages.length; idx += 1) {
    const st = asRecord(sceneStages[idx]);
    if (st?.kind === "hysteresis") {
      const id = typeof st.stage_id === "string" ? st.stage_id.trim() : "";
      return id || `stage-${String(idx).padStart(3, "0")}`;
    }
  }
  return undefined;
}

function resolveRibbonAnalysisSource(context: CommandContext): AnalysisSource {
  const rawStatus = context.resourceData?.[SESSION_STATUS_RESOURCE_KEY];
  const record = asRecord(rawStatus);
  const status = (record?.data ?? rawStatus) as Partial<LiveStatusResource> | null | undefined;
  const resolvedStageId = resolveLiveStageIdForRibbon(context, status);

  const active = getRibbonAnalysisContext(context).get().activeSource;
  if (active) {
    if (
      active.kind === "active-study" &&
      resolvedStageId &&
      (!active.stageId || active.stageId === "hysteresis")
    ) {
      return { ...active, stageId: resolvedStageId };
    }
    return active;
  }

  const runId = status?.run?.run_id ?? "current";
  const sessionId =
    status?.session?.session_id ?? context.api?.getActiveSessionId?.() ?? "current";
  const discretizationRaw = status?.domain?.discretization?.toLowerCase();
  const discretization =
    discretizationRaw === "fdm" || discretizationRaw === "fem"
      ? discretizationRaw
      : undefined;

  return {
    kind: "active-study",
    id: buildActiveStudySourceId({
      apiBaseUrl: context.api?.getBaseUrl?.(),
      sessionId,
      sessionScopeKey: context.api?.getSessionScopeKey?.() ?? context.sessionScopeKey ?? null,
      runId,
    }),
    sessionId,
    runId,
    ...(resolvedStageId ? { stageId: resolvedStageId } : {}),
    status: "completed",
    label: runId === "current" ? "Active Study" : `Run ${runId}`,
    ...(discretization ? { discretization } : {}),
  };
}

async function openRibbonAnalyzeTarget(
  context: CommandContext,
  options: {
    readonly moduleId?: AnalyzeModuleId;
    readonly openIntent?: AnalyzeOpenIntentKind;
    readonly rightToolId?: string;
    readonly splitMode?: AnalyzeSplitMode;
    readonly viewSurface?: AnalyzeViewSurface;
  } = {},
): Promise<CommandResult> {
  if (!context.layout) {
    return { status: "failed", message: "Workspace layout is unavailable." };
  }
  const analysisContext = getRibbonAnalysisContext(context);
  const capturedContextScope = context.sessionScopeKey ?? null;
  const source = resolveRibbonAnalysisSource(context);
  const focusStageId =
    source.kind === "active-study" && source.stageId ? source.stageId : undefined;
  const outcome = await openAnalyzeForSource(
    {
      source,
      ...(options.openIntent ? { openIntent: options.openIntent } : {}),
      ...(focusStageId ? { focus: { stageId: focusStageId } } : {}),
      ...(options.moduleId ? { moduleId: options.moduleId } : {}),
      ...(options.rightToolId ? { rightToolId: options.rightToolId } : {}),
      ...(options.splitMode ? { splitMode: options.splitMode } : {}),
      ...(options.viewSurface ? { viewSurface: options.viewSurface } : {}),
    },
    {
      analysisContext,
      ...(context.analyzeWorkspace ? { analyzeWorkspace: context.analyzeWorkspace } : {}),
      ...(context.derivedDatasets ? { derivedRegistry: context.derivedDatasets } : {}),
      ...(context.api ? { api: context.api } : {}),
      layout: context.layout,
      shouldApply: () => {
        if (context.signal?.aborted) return false;
        const liveScope = context.api?.getSessionScopeKey?.() ?? null;
        if (capturedContextScope && liveScope && capturedContextScope !== liveScope) {
          return false;
        }
        return true;
      },
    },
  );
  if (outcome.cancelled) {
    return {
      status: "cancelled",
      commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
      message: "Cancelled opening Analyze Studio because the active session changed.",
    };
  }
  return {
    status: "completed",
    commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
    message: `Opened ${outcome.source.label} in ${outcome.moduleId}.`,
  };
}

function applyAnalyzeSurfaceLayout(
  context: CommandContext,
  patch: {
    readonly splitMode?: AnalyzeSplitMode;
    readonly viewSurface?: AnalyzeViewSurface;
  },
): CommandResult {
  if (!context.layout) {
    return { status: "failed", message: "Workspace layout is unavailable." };
  }
  const analysisContext = getRibbonAnalysisContext(context);
  if (patch.viewSurface !== undefined) {
    analysisContext.setViewSurface(patch.viewSurface);
  }
  if (patch.splitMode !== undefined) {
    analysisContext.setSplitMode(patch.splitMode);
  }
  context.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
  context.layout.setFocusedSlot("viewport-main");
  return { status: "completed" };
}

function buildRibbonAnalysisPythonSnippet(
  source: AnalysisSource,
  moduleId: AnalyzeModuleId,
): string {
  const sourceComment =
    source.kind === "standalone-file"
      ? `source_path = ${JSON.stringify(source.path)}`
      : source.kind === "folder-batch"
        ? `folder_path = ${JSON.stringify(source.rootPath)}`
        : source.kind === "saved-run" && source.folderPath
          ? `folder_path = ${JSON.stringify(source.folderPath)}`
          : `run_id = ${JSON.stringify(source.runId)}`;
  return [
    "# Fullmag Analyze Studio reproducible snippet",
    `# Module: ${moduleId}`,
    sourceComment,
    "import numpy as np",
  ].join("\n");
}

function selectedSceneObjectId(context: CommandContext): string | null {
  const selection = context.selection?.get();
  if (selection?.ref?.type !== "scene-object") return null;
  return selection.ref.objectId ?? selection.objectId ?? null;
}

function moveSelectedDisabledReason(context: CommandContext): string | null {
  if (!context.api) return "The current session API is unavailable.";
  if (!context.objectMoveTool) return "Move tool state is unavailable.";
  const objectId = selectedSceneObjectId(context);
  if (!objectId) return "Select a canonical magnetic scene object to move.";
  const scene = context.resourceData?.[MODEL_SCENE_PATH];
  if (!scene || typeof scene !== "object" || Array.isArray(scene)) {
    return "The revisioned model scene is not ready.";
  }
  const record = scene as Record<string, unknown>;
  if (typeof record.revision !== "number") {
    return "The revisioned model scene is not ready.";
  }
  const objects = Array.isArray(record.objects) ? record.objects : [];
  const object = objects.find((candidate) => {
    if (!candidate || typeof candidate !== "object" || Array.isArray(candidate)) return false;
    return (candidate as Record<string, unknown>).id === objectId;
  }) as Record<string, unknown> | undefined;
  return object?.role === "magnet"
    ? null
    : "Select a canonical magnetic scene object to move.";
}

function frozenSpinsSelection(context: CommandContext): {
  objectId: string;
  regionId: string | null;
} | null {
  const selection = context.selection?.get() as Selection | null | undefined;
  if (!selection?.objectId) return null;
  if (
    selection.kind !== "object.root" &&
    selection.kind !== "object.region"
  ) {
    return null;
  }
  if (
    selection.ref?.type !== "scene-object" ||
    selection.ref.objectRole !== "magnet"
  ) {
    return null;
  }
  return {
    objectId: selection.objectId,
    regionId:
      selection.ref?.type === "scene-object"
        ? selection.ref.regionId ?? null
        : null,
  };
}

function frozenSpinsCommandEnabled(context: CommandContext): boolean {
  return frozenSpinsCommandDisabledReason(context) === null;
}

function frozenSpinsInteractionOperation(context: CommandContext) {
  const rawStatus = context.resourceData?.[SESSION_STATUS_RESOURCE_KEY];
  const record = asRecord(rawStatus);
  const status = (record?.data ?? rawStatus) as
    | LiveStatusResource
    | null
    | undefined;
  if (!status?.capabilities?.active_lane) {
    return null;
  }
  return resolveActiveLaneOperation(
    status.capabilities.active_lane,
    "interaction.frozen_spins",
  );
}

function frozenSpinsCommandDisabledReason(
  context: CommandContext,
): string | null {
  if (!context.api) return "Control Room API is not available.";
  if (!frozenSpinsSelection(context)) {
    return "Select a ferromagnet or one of its regions first.";
  }
  const op = frozenSpinsInteractionOperation(context);
  if (op) {
    if (!op.enabled) {
      return op.reason || "Frozen spins constraint is not supported by the active execution lane.";
    }
  } else {
    const lane = ribbonInteractionDiscretization(context);
    if (lane === "unknown") {
      return "Frozen-spins capability is unavailable while the execution lane is unresolved.";
    }
    if (lane !== "fdm") {
      return "Frozen spins constraints are currently available on FDM lanes only.";
    }
  }
  return null;
}

async function createFrozenSpinsFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  const reason = frozenSpinsCommandDisabledReason(context);
  if (reason || !context.api) {
    return { message: reason ?? "Frozen-spins capability is unavailable.", status: "failed" };
  }
  const target = frozenSpinsSelection(context);
  if (!target) {
    return { message: "Select a ferromagnet or region first.", status: "failed" };
  }
  try {
    const collection = await context.api.model.frozenSpins.list();
    const id = nextFrozenSpinsId(collection.definitions.map((entry) => entry.id));
    const definition: FrozenSpinsDefinition = {
      activation: { kind: "all_stages" },
      empty_selection: "error",
      enabled: true,
      id,
      inactive_selection: "warn_and_intersect",
      membership: { kind: "static" },
      name: target.regionId ? `Frozen spins · ${target.regionId}` : "Frozen spins",
      reference: { kind: "capture_current_at_activation" },
      schema_version: "frozen_spins.v1",
      selector: target.regionId
        ? {
            kind: "in_region",
            object_id: target.objectId,
            region_id: target.regionId,
          }
        : { kind: "in_object", object_id: target.objectId },
    };
    const created = await context.api.model.frozenSpins.create({
      definition,
      expected_revision: collection.revision,
    });
    context.resources?.invalidate(
      MODEL_FROZEN_SPINS_PATH,
      created.revision,
    );
    const definitionKey = MODEL_FROZEN_SPIN_PATH.replace(
      "{constraint_id}",
      encodeURIComponent(id),
    );
    context.resources?.invalidate(definitionKey, created.revision);
    const nodeParent = target.regionId
      ? `model:object:${target.objectId}:regions:${target.regionId}`
      : `model:object:${target.objectId}`;
    const nodeId = `${nodeParent}:frozen-spins:${encodeURIComponent(id)}`;
    context.selection?.set(
      {
        kind: "object.frozen-spins",
        label: "Frozen Spins",
        nodeId,
        objectId: target.objectId,
        ref: {
          constraintId: id,
          kind: "object.frozen-spins",
          nodeId,
          objectId: target.objectId,
          ...(target.regionId ? { regionId: target.regionId } : {}),
          type: "frozen-spins",
        },
      },
      context.source,
    );
    context.layout?.setPanelVisible("right", true);
    return { status: "completed" };
  } catch (error) {
    const message =
      error instanceof Error
        ? error.message
        : "Failed to create frozen-spins constraint.";
    return { message, status: "failed" };
  }
}

function nextFrozenSpinsId(existing: readonly string[]): string {
  const used = new Set(existing);
  let index = 1;
  while (used.has(`frozen-spins-${index}`)) index += 1;
  return `frozen-spins-${index}`;
}

async function patchVisualizationStateFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  if (!context.visualizationSync && !context.api) {
    return { message: "Control Room API is not available.", status: "failed" };
  }
  const patch = asRecord(context.input) as VisualizationStatePatch | null;
  if (!patch) {
    return { message: "Visualization state patch is missing.", status: "failed" };
  }

  await patchVisualizationState(context, patch, { flush: true });
  return { status: "completed" };
}

async function applyGlobalQuantityFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  if (!context.visualizationSync && !context.api) {
    return { message: "Control Room API is not available.", status: "failed" };
  }
  const input = asApplyGlobalQuantityInput(context.input);
  if (!input) {
    return {
      message: "Global quantity input is missing.",
      status: "failed",
    };
  }

  const overlayController = context.analysisFieldOverlay;
  const overlayBeforeQuantityPatch = overlayController?.getSnapshot() ?? null;
  const patch: VisualizationStatePatch = {
    active_quantity_id: input.activeQuantityId,
    quantity: { active_quantity_id: input.activeQuantityId },
  };
  const state = visualizationStateFromContext(context);
  if (input.clearTargetQuantities && state) {
    patch.overrides = [];
    for (const entry of state.overrides ?? []) {
      const nextEntry = clearTargetQuantityOverride(entry);
      if (nextEntry) {
        patch.overrides.push(nextEntry);
      }
    }
  }
  if (input.clearTargetQuantities) {
    context.visualization?.removeAllTargetOverrideFields("activeQuantityId");
  }

  await patchVisualizationState(context, patch, { flush: true });
  // A mode field is the viewport quantity while it is shown (ADR 0054);
  // choosing another quantity leaves the mode visualization.
  // The controller replaces its snapshot whenever typed identity, provenance,
  // revision, or payload changes. Treat that object as the overlay generation
  // so a late acknowledgement cannot clear a newer field selected meanwhile.
  if (
    overlayController &&
    overlayBeforeQuantityPatch &&
    overlayController.getSnapshot() === overlayBeforeQuantityPatch
  ) {
    overlayController.clear();
  }
  return { status: "completed" };
}

async function patchVisualizationDefaultsFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  const input = asPatchDefaultsInput(context.input);
  if (!input || !context.visualization) {
    return {
      message: "Visualization defaults input is missing.",
      status: "failed",
    };
  }

  const localPatch = airboxLocalVisualizationPatchFromTargetPatch(input.patch);
  const localFields = Object.keys(localPatch) as Array<
    keyof ViewportTargetRenderingPreferences
  >;
  const persistentPatch = persistentVisualizationTargetPatch(input.patch);
  const patchedFields = Object.keys(persistentPatch) as Array<
    keyof VisualizationTargetPatch
  >;
  for (const kind of input.targetKinds) {
    if (localFields.length > 0) {
      context.visualization.patchViewportPreferenceDefaults(kind, localPatch);
    }
    if (patchedFields.length > 0) {
      context.visualization.patchDefaults(kind, persistentPatch);
    }
  }
  if (
    input.clearConflictingOverrides &&
    (patchedFields.length > 0 || localFields.length > 0)
  ) {
    clearLocalObjectOverridesForFields(
      context,
      input.targetKinds,
      patchedFields,
      localFields,
    );
  }
  const statePatch = visualizationStatePatchFromDefaultTargetPatch(persistentPatch);
  const state = visualizationStateFromContext(context);
  if (
    input.clearConflictingOverrides &&
    patchedFields.length > 0 &&
    state?.overrides?.length
  ) {
    const nextOverrides = clearRemoteObjectOverridesForFields(
      state.overrides,
      input.targetKinds,
      patchedFields,
    );
    if (nextOverrides !== null) {
      statePatch.overrides = nextOverrides;
    }
  }
  if (
    (context.visualizationSync || context.api) &&
    hasVisualizationStatePatch(statePatch)
  ) {
    await patchVisualizationState(context, statePatch);
  }
  return { status: "completed" };
}

function clearLocalObjectOverridesForFields(
  context: CommandContext,
  targetKinds: readonly VisualizationTargetKind[],
  fields: readonly (keyof VisualizationTargetPatch)[],
  localFields: readonly (keyof ViewportTargetRenderingPreferences)[] = [],
): void {
  const visualization = context.visualization;
  if (!visualization) return;
  const allowObject = targetKinds.includes("object");
  const allowPart = targetKinds.includes("part");
  const allowFdmNativeLayer = targetKinds.includes("fdm-native-layer");
  const allowRegion = targetKinds.includes("region");
  const snapshot = visualization.getSnapshot();
  const keys = new Set([
    ...Object.keys(snapshot.overrides),
    ...Object.keys(snapshot.pendingOverrides ?? {}),
    ...Object.keys(snapshot.viewportPreferences ?? {}),
  ]);
  for (const key of keys) {
    if (key === "airbox") continue;
    let target: VisualizationTargetRef | null = null;
    if (key.startsWith("object:") && allowObject) {
      target = { id: key, kind: "object" };
    } else if (key.startsWith("part:") && allowPart) {
      target = { id: key, kind: "part" };
    } else if (key.startsWith("fdm-native-layer:") && allowFdmNativeLayer) {
      target = { id: key, kind: "fdm-native-layer" };
    } else if (key.startsWith("region:") && allowRegion) {
      target = { id: key, kind: "region" };
    }
    if (!target) continue;
    for (const field of fields) {
      visualization.removeTargetOverrideField(target, field);
    }
    for (const localField of localFields) {
      visualization.removeTargetViewportPreferenceField(target, localField);
    }
  }
}

function clearRemoteObjectOverridesForFields(
  overrides: VisualizationStateResource["overrides"],
  targetKinds: readonly VisualizationTargetKind[],
  fields: readonly (keyof VisualizationTargetPatch)[],
): VisualizationStateResource["overrides"] | null {
  const scopes = new Set<string>();
  if (targetKinds.includes("object")) scopes.add("object");
  if (targetKinds.includes("part")) scopes.add("part");
  if (targetKinds.includes("fdm-native-layer")) scopes.add("fdm_native_layer");
  if (targetKinds.includes("region")) scopes.add("region");
  let nextOverrides = overrides;
  let changed = false;
  for (const entry of overrides) {
    if (!scopes.has(entry.scope)) continue;
    const kind: VisualizationTargetKind =
      entry.scope === "part"
        ? "part"
        : entry.scope === "fdm_native_layer"
          ? "fdm-native-layer"
          : entry.scope === "region"
            ? "region"
            : "object";
    const target: VisualizationTargetRef = {
      id: entry.scope_id,
      kind,
    };
    for (const field of fields) {
      const updated = removeTargetOverrideField(nextOverrides, target, field);
      if (updated !== nextOverrides) {
        nextOverrides = updated;
        changed = true;
      }
    }
  }
  return changed ? nextOverrides : null;
}

async function patchVisualizationTargetFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  const input = asPatchTargetInput(context.input);
  if (!input || !context.visualization) {
    return { message: "Visualization target input is missing.", status: "failed" };
  }

  if (input.target.kind === "airbox") {
    return patchAirboxVisualization(context, input.patch);
  }

  const unsupportedFields = visualizationTargetUnsupportedPatchFields(
    input.target,
    input.patch,
  );
  if (unsupportedFields.length > 0) {
    return {
      message: `Visualization target does not support: ${unsupportedFields.join(", ")}.`,
      status: "failed",
    };
  }

  const localPatch = airboxLocalVisualizationPatchFromTargetPatch(input.patch);
  if (Object.keys(localPatch).length > 0) {
    context.visualization.patchViewportPreferences(input.target, localPatch);
  }
  const persistentPatch = persistentVisualizationTargetPatch(input.patch);
  if (Object.keys(persistentPatch).length > 0) {
    const state = visualizationStateFromContext(context);
    if (!context.visualizationSync && !context.api) {
      context.visualization.patchTarget(input.target, persistentPatch);
      return { status: "completed" };
    }
    if (!state) {
      context.visualization.patchTarget(input.target, persistentPatch);
      return { status: "completed" };
    }
    const patched = await patchTargetOverrideResource(
      context,
      input.target,
      persistentPatch,
    );
    if (!patched) {
      return {
        message: "Session visualization state is unavailable.",
        status: "failed",
      };
    }
  }
  return { status: "completed" };
}

async function clearVisualizationTargetFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  const target = asVisualizationTargetRef(context.input);
  if (!target || !context.visualization) {
    return { message: "Visualization target input is missing.", status: "failed" };
  }

  if (!(await clearTargetOverrideResource(context, target))) {
    return {
      message: "Session visualization state is unavailable.",
      status: "failed",
    };
  }
  return { status: "completed" };
}

async function patchAirboxVisualizationFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  const guard = requireResolvedAirboxLane(context);
  if (guard) return guard;
  const patch = asRecord(context.input) as VisualizationTargetPatch | null;
  if (!patch) {
    return { message: "Airbox visualization patch is missing.", status: "failed" };
  }
  return patchAirboxVisualization(context, patch);
}

async function resetAirboxVisualizationFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  const guard = requireResolvedAirboxLane(context);
  if (guard) return guard;
  if (context.visualizationSync || context.api) {
    await patchVisualizationState(
      context,
      resetAirboxVisualizationState(
        visualizationStateFromContext(context) ?? { overrides: [] },
      ),
    );
  }
  context.visualization?.clearTarget(AIRBOX_VISUALIZATION_TARGET);
  return { status: "completed" };
}

function focusAirboxFromCommand(context: CommandContext): CommandResult {
  const guard = requireResolvedAirboxLane(context);
  if (guard) return guard;
  context.selection?.set(
    {
      kind: "airbox.visualization",
      label: "Airbox Visualization",
      nodeId: "model:airbox:visualization",
      objectId: null,
      ref: {
        kind: "airbox.visualization",
        nodeId: "model:airbox:visualization",
        type: "airbox",
        visualizationTargetId: "airbox",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function selectRibbonTargetFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return { message: "Selection controller is not available.", status: "failed" };
  }
  const input = asRibbonSelectTargetInput(context.input);
  if (!input) {
    return { message: "Target selection input is missing.", status: "failed" };
  }
  if (input.targetKind === "all") {
    context.selection.set(
      {
        kind: "objects.root",
        label: "Objects",
        nodeId: "model:objects",
        objectId: null,
        ref: {
          kind: "objects.root",
          nodeId: "model:objects",
          scopeId: "objects",
          type: "model-scope",
        },
      },
      context.source,
    );
    return { status: "completed" };
  }
  if (input.targetKind === "airbox") {
    context.selection.set(
      {
        kind: "airbox.visualization",
        label: "Airbox Visualization",
        nodeId: "model:airbox:visualization",
        objectId: null,
        ref: {
          kind: "airbox.visualization",
          nodeId: "model:airbox:visualization",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      },
      context.source,
    );
    return { status: "completed" };
  }
  if (!input.objectId) {
    return { message: "Target object ID is missing.", status: "failed" };
  }
  const current = context.selection.get() as Selection | undefined;
  const objectRole =
    input.objectRole ?? resolveSceneObjectRole(context, input.objectId) ?? "magnet";
  const label = input.objectLabel || input.objectId;
  let kind: "object.root" | "object.visualization" | "object.magnetic-texture" | "object.physics" =
    "object.root";
  let nodeId = `model:object:${input.objectId}`;
  if (input.tab === "materials" && current?.kind?.startsWith("object.magnetic-texture")) {
    kind = "object.magnetic-texture";
    nodeId = `model:object:${input.objectId}:magnetic-texture`;
  } else if (input.tab === "view" && current?.kind === "object.visualization") {
    kind = "object.visualization";
    nodeId = `model:object:${input.objectId}:visualization`;
  } else if (input.tab === "physics" && current?.kind === "object.physics") {
    kind = "object.physics";
    nodeId = `model:object:${input.objectId}:physics`;
  }
  context.selection.set(
    {
      kind,
      label,
      nodeId,
      objectId: input.objectId,
      ref: {
        kind,
        nodeId,
        objectId: input.objectId,
        objectRole,
        type: "scene-object",
        visualizationTargetId: visualizationTargetIdForSceneObject(input.objectId),
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function openVisualizationInspectorFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return { message: "Selection controller is not available.", status: "failed" };
  }
  const input = asOpenVisualizationInspectorInput(context.input);
  if (!input) {
    return { message: "Visualization inspector target is missing.", status: "failed" };
  }
  context.layout?.setPanelVisible("right", true);
  if (input.targetKind === "airbox") {
    context.selection.set(
      {
        kind: "airbox.visualization",
        label: "Airbox Visualization",
        nodeId: "model:airbox:visualization",
        objectId: null,
        ref: {
          kind: "airbox.visualization",
          nodeId: "model:airbox:visualization",
          type: "airbox",
          visualizationTargetId: "airbox",
        },
      },
      context.source,
    );
    return { status: "completed" };
  }
  if (!input.objectId) {
    return { message: "Select a magnetic object or Airbox first.", status: "failed" };
  }
  const objectRole =
    input.objectRole ?? resolveSceneObjectRole(context, input.objectId) ?? "magnet";
  const nodeId = `model:object:${input.objectId}:visualization`;
  context.selection.set(
    {
      kind: "object.visualization",
      label: input.objectLabel ? `${input.objectLabel} · Visualization` : "Visualization",
      nodeId,
      objectId: input.objectId,
      ref: {
        kind: "object.visualization",
        nodeId,
        objectId: input.objectId,
        objectRole,
        type: "scene-object",
        visualizationTargetId: visualizationTargetIdForSceneObject(input.objectId),
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function openAirboxSettingsFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return { message: "Selection controller is not available.", status: "failed" };
  }
  context.layout?.setPanelVisible("right", true);
  context.selection.set(
    {
      kind: "airbox.root",
      label: "Airbox",
      nodeId: "model:airbox",
      objectId: null,
      ref: {
        kind: "airbox.root",
        nodeId: "model:airbox",
        type: "airbox",
        visualizationTargetId: "airbox",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function resolveMagneticTextureTargetObject(
  context: CommandContext,
): { objectId: string; objectLabel: string; objectRole: SceneObjectPresentationRole } | null {
  const input = asRecord(context.input);
  const inputObjectId =
    typeof input?.objectId === "string" && input.objectId.trim()
      ? input.objectId.trim()
      : null;
  const current = context.selection?.get() as Selection | undefined;
  const objectId = inputObjectId ?? current?.objectId ?? null;
  const scene = asRecord(context.resourceData?.[MODEL_SCENE_PATH]);
  const objects = Array.isArray(scene?.objects) ? scene.objects : [];

  if (objectId) {
    const matched = objects.find(
      (candidate) => asRecord(candidate)?.id === objectId,
    );
    const matchedRecord = asRecord(matched);
    const role = asSceneObjectRole(input?.objectRole ?? matchedRecord?.role) ?? "magnet";
    if (role !== "magnet") return null;
    const label =
      (typeof input?.objectLabel === "string" && input.objectLabel.trim()) ||
      (typeof matchedRecord?.name === "string" && matchedRecord.name.trim()) ||
      objectId;
    return { objectId, objectLabel: label, objectRole: role };
  }

  for (const candidate of objects) {
    const record = asRecord(candidate);
    const id = typeof record?.id === "string" ? record.id : null;
    const role = asSceneObjectRole(record?.role) ?? "magnet";
    if (id && role === "magnet") {
      const label =
        typeof record?.name === "string" && record.name.trim() ? record.name.trim() : id;
      return { objectId: id, objectLabel: label, objectRole: role };
    }
  }
  return null;
}

function openMagneticTextureInspectorDisabledReason(
  context: CommandContext,
): string | null {
  if (!context.selection) return "Selection controller is not available.";
  const target = resolveMagneticTextureTargetObject(context);
  if (!target) {
    return "Select a magnetic object to open Magnetic Texture Inspector.";
  }
  return null;
}

function openMagneticTextureInspectorFromCommand(
  context: CommandContext,
): CommandResult {
  const reason = openMagneticTextureInspectorDisabledReason(context);
  const target = resolveMagneticTextureTargetObject(context);
  if (reason || !target || !context.selection) {
    return {
      message: reason ?? "Select a magnetic object to open Magnetic Texture Inspector.",
      status: "failed",
    };
  }
  context.layout?.setPanelVisible("right", true);
  const nodeId = `model:object:${target.objectId}:magnetic-texture`;
  context.selection.set(
    {
      kind: "object.magnetic-texture",
      label: "Magnetic Texture",
      nodeId,
      objectId: target.objectId,
      ref: {
        kind: "object.magnetic-texture",
        nodeId,
        objectId: target.objectId,
        objectRole: target.objectRole,
        type: "scene-object",
        visualizationTargetId: visualizationTargetIdForSceneObject(target.objectId),
      },
    },
    context.source,
  );
  return { status: "completed" };
}

async function beginCrossSectionDraftFromCommand(
  context: CommandContext,
): Promise<CommandResult> {
  if (!context.api) {
    return { message: "Domain bounds are unavailable for planar monitor placement.", status: "failed" };
  }
  const domain = await context.api.data.domain.meta();
  const draft = beginPlanarMonitorDraft(
    visualizationStateFromContext(context),
    {
      min: domain.bounds.min as [number, number, number],
      max: domain.bounds.max as [number, number, number],
    },
    { source: "ribbon" },
  );
  const nodeId = "model:definitions:planar-monitors:draft";
  selectPlanarMonitorDraft(context, draft.monitor.name, nodeId);
  context.layout?.setPanelVisible("left", true);
  context.layout?.setPanelVisible("right", true);
  context.layout?.setFocusedSlot("viewport-main");

  return { status: "completed" };
}

function selectPlanarMonitorDraft(
  context: CommandContext,
  label: string,
  nodeId: string,
): void {
  context.selection?.set(
    {
      kind: "model.planar.monitor.draft",
      label,
      nodeId,
      objectId: null,
      ref: {
        draftId: "draft",
        kind: "model.planar.monitor.draft",
        nodeId,
        type: "planar-monitor-draft",
        visualizationTargetId: "planar-monitor:draft",
      },
    },
    context.source,
  );
}

function selectPhysicsInteractionFromCommand(context: CommandContext): CommandResult {
  const input = asPhysicsInteractionInput(context.input);
  if (!input) {
    return {
      message: "Physics interaction input is missing.",
      status: "failed",
    };
  }

  const spec = findInteractionSpec(input.interactionId);
  if (!spec) {
    return {
      message: `Unknown physics interaction: ${input.interactionId}`,
      status: "failed",
    };
  }

  const availability = interactionAvailabilityForDiscretization(
    input.interactionId,
    ribbonInteractionDiscretization(context),
  );
  if (availability.status !== "supported") {
    return {
      message:
        availability.reason ??
        `Interaction '${input.interactionId}' is unavailable for the current lane.`,
      status: "failed",
    };
  }

  const current = context.selection?.get() as Selection | undefined;
  const selectedObjectId = current?.objectId ?? null;
  if (spec.scope === "object_or_region" && !selectedObjectId) {
    return {
      message: `Select an object or region before adding '${spec.label}'.`,
      status: "failed",
    };
  }
  const objectExchange = input.interactionId === "exchange" &&
    input.scope !== "global" && Boolean(selectedObjectId);
  if (objectExchange) {
    const scene = asRecord(context.resourceData?.[MODEL_SCENE_PATH]);
    if (!scene || !Array.isArray(scene.objects)) {
      return { status: "failed", message: "The revisioned model scene is not ready. Wait for it to load before adding Exchange." };
    }
    const object = Array.isArray(scene?.objects)
      ? scene.objects.find((candidate) => asRecord(candidate)?.id === selectedObjectId)
      : null;
    if (current?.ref?.type !== "scene-object" || asRecord(object)?.role !== "magnet") {
      return { status: "failed", message: "Select a canonical magnetic scene object before adding Exchange." };
    }
  }
  const objectId = objectExchange ? selectedObjectId : spec.scope === "global" ? null : selectedObjectId;
  const regionId =
    !objectExchange && current?.ref?.type === "scene-object" ? current.ref.regionId : undefined;
  const nodeId = objectId
    ? `model:object:${objectId}:physics:${input.interactionId}`
    : `model:physics:${input.interactionId}`;

  context.selection?.set(
    {
      kind: "object.physics",
      label: spec.label,
      nodeId,
      objectId,
      ref: objectId
        ? {
            kind: "object.physics",
            nodeId,
            objectId,
            ...(regionId ? { regionId } : {}),
            type: "scene-object",
            visualizationTargetId: `object:${objectId}`,
          }
        : null,
    },
    context.source,
  );
  return { status: "completed" };
}

function createFieldDriveFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  const nodeId = "model:physics:field-drive:draft";
  context.selection.set(
    {
      kind: "physics.field-drive",
      label: "New field drive",
      nodeId,
      objectId: null,
      ref: {
        draft: true,
        kind: "physics.field-drive",
        nodeId,
        type: "physics-field-drive",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function createMaskAntennaFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  const nodeId = "model:physics:mask-antenna:draft";
  context.selection.set(
    {
      kind: "physics.field-drive",
      label: "New mask antenna",
      nodeId,
      objectId: null,
      ref: {
        draft: true,
        fieldDriveKind: "mask",
        kind: "physics.field-drive",
        nodeId,
        type: "physics-field-drive",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function selectMtjDraftFromCommand(
  context: CommandContext,
  selection: Omit<Selection, "moduleSource">,
): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  context.selection.set(selection, context.source);
  return { status: "completed" };
}

function createTunnelBarrierFromCommand(context: CommandContext): CommandResult {
  const nodeId = "model:physics:tunnel-barrier:draft";
  return selectMtjDraftFromCommand(context, {
    kind: "physics.tunnel-barrier",
    label: "New tunnel barrier",
    nodeId,
    objectId: null,
    ref: { draft: true, kind: "physics.tunnel-barrier", nodeId, type: "tunnel-barrier" },
  });
}

function createExchangeBiasFromCommand(context: CommandContext): CommandResult {
  const nodeId = "model:physics:exchange-bias:draft";
  return selectMtjDraftFromCommand(context, {
    kind: "physics.exchange-bias",
    label: "New exchange bias interface",
    nodeId,
    objectId: null,
    ref: { draft: true, kind: "physics.exchange-bias", nodeId, type: "exchange-bias" },
  });
}

function createInterfacialAnisotropyFromCommand(context: CommandContext): CommandResult {
  const nodeId = "model:physics:interfacial-anisotropy:draft";
  return selectMtjDraftFromCommand(context, {
    kind: "physics.interfacial-anisotropy",
    label: "New interfacial anisotropy",
    nodeId,
    objectId: null,
    ref: { draft: true, kind: "physics.interfacial-anisotropy", nodeId, type: "interfacial-anisotropy" },
  });
}

function createExternalCircuitFromCommand(context: CommandContext): CommandResult {
  const nodeId = "model:physics:external-circuit:draft";
  return selectMtjDraftFromCommand(context, {
    kind: "physics.external-circuit",
    label: "New external circuit",
    nodeId,
    objectId: null,
    ref: { draft: true, kind: "physics.external-circuit", nodeId, type: "external-circuit" },
  });
}

function createSpinTransportFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  const current = context.selection.get() as Selection | null;
  const objectId = current?.objectId ?? null;
  const regionId = current?.ref && "regionId" in current.ref &&
    typeof current.ref.regionId === "string"
    ? current.ref.regionId
    : null;
  const nodeId = "model:physics:spin-transport:draft";
  context.selection.set(
    {
      kind: "physics.spin-transport",
      label: "New spin transport",
      nodeId,
      objectId,
      ref: {
        draft: true,
        kind: "physics.spin-transport",
        nodeId,
        ...(objectId && regionId ? { regionId } : {}),
        type: "spin-transport",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function createSpinInterfaceFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  const nodeId = "model:physics:spin-interface:draft";
  context.selection.set(
    {
      kind: "physics.spin-interface",
      label: "New spin interface",
      nodeId,
      objectId: null,
      ref: {
        draft: true,
        kind: "physics.spin-interface",
        nodeId,
        type: "spin-interface",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function createMechanicalBcFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  const inputRec = asRecord(context.input);
  const defaultKind =
    typeof inputRec?.kind === "string" && inputRec.kind.trim().length > 0
      ? inputRec.kind.trim()
      : undefined;
  const nodeId = defaultKind
    ? `model:physics:mechanical-bcs:draft:${defaultKind}`
    : "model:physics:mechanical-bcs:draft";
  context.selection.set(
    {
      kind: "physics.mechanical-bc",
      label: "New mechanical BC",
      nodeId,
      objectId: null,
      ref: {
        ...(defaultKind ? { defaultKind } : {}),
        draft: true,
        kind: "physics.mechanical-bc",
        nodeId,
        type: "mechanical-bc",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function createAcousticDriveFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  const inputRec = asRecord(context.input);
  const defaultKind =
    typeof inputRec?.kind === "string" && inputRec.kind.trim().length > 0
      ? inputRec.kind.trim()
      : undefined;
  const current = context.selection.get() as Selection | null;
  const objectId = current?.objectId ?? null;
  const nodeId = defaultKind
    ? `model:physics:acoustic-drives:draft:${defaultKind}`
    : "model:physics:acoustic-drives:draft";
  context.selection.set(
    {
      kind: "physics.acoustic-drive",
      label: "New acoustic drive",
      nodeId,
      objectId,
      ref: {
        ...(defaultKind ? { defaultKind } : {}),
        draft: true,
        kind: "physics.acoustic-drive",
        nodeId,
        type: "acoustic-drive",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function createElectricBcFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  const inputRec = asRecord(context.input);
  const defaultKind =
    typeof inputRec?.kind === "string" && inputRec.kind.trim().length > 0
      ? inputRec.kind.trim()
      : undefined;
  const current = context.selection.get() as Selection | null;
  const objectId = current?.objectId ?? null;
  const nodeId = defaultKind
    ? `model:physics:electric-bcs:draft:${defaultKind}`
    : "model:physics:electric-bcs:draft";
  context.selection.set(
    {
      kind: "physics.electric-bc",
      label: "New electric BC",
      nodeId,
      objectId,
      ref: {
        ...(defaultKind ? { defaultKind } : {}),
        draft: true,
        kind: "physics.electric-bc",
        nodeId,
        type: "electric-bc",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function createMechanicalInterfaceFromCommand(context: CommandContext): CommandResult {
  if (!context.selection) {
    return {
      message: "Selection controller is not available.",
      status: "failed",
    };
  }
  const inputRec = asRecord(context.input);
  const defaultKind =
    typeof inputRec?.kind === "string" && inputRec.kind.trim().length > 0
      ? inputRec.kind.trim()
      : "schoenberg_linear_slip";
  const nodeId = `model:physics:mechanical-interfaces:draft:${defaultKind}`;
  context.selection.set(
    {
      kind: "physics.mechanical-interface",
      label: "New Schoenberg interface",
      nodeId,
      objectId: null,
      ref: {
        defaultKind,
        draft: true,
        kind: "physics.mechanical-interface",
        nodeId,
        type: "mechanical-interface",
      },
    },
    context.source,
  );
  return { status: "completed" };
}

function physicsInteractionOperation(context: CommandContext) {
  const input = asPhysicsInteractionInput(context.input);
  if (!input) {
    return resolveActiveLaneOperation(null, "interaction.exchange");
  }
  const rawStatus = context.resourceData?.[SESSION_STATUS_RESOURCE_KEY];
  const record = asRecord(rawStatus);
  const status = (record?.data ?? rawStatus) as
    | LiveStatusResource
    | null
    | undefined;
  return resolveActiveLaneOperation(
    status?.capabilities?.active_lane ?? null,
    `interaction.${input.interactionId}`,
  );
}

async function patchAirboxVisualization(
  context: CommandContext,
  patch: VisualizationTargetPatch,
): Promise<CommandResult> {
  const guard = requireResolvedAirboxLane(context);
  if (guard) return guard;
  const localPatch = airboxLocalVisualizationPatchFromTargetPatch(patch);
  if (Object.keys(localPatch).length > 0) {
    context.visualization?.patchViewportPreferences(
      AIRBOX_VISUALIZATION_TARGET,
      localPatch,
    );
  }

  const state = visualizationStateFromContext(context);
  const statePatch = airboxVisualizationStatePatchFromTargetPatch(
    patch,
    state ? state.overrides ?? [] : undefined,
  );
  if (!hasVisualizationStatePatch(statePatch)) {
    return { status: "completed" };
  }

  if (!context.visualizationSync && !context.api) {
    context.visualization?.patchTarget(
      AIRBOX_VISUALIZATION_TARGET,
      persistentVisualizationTargetPatch(patch),
    );
    return { status: "completed" };
  }

  const receipt = await patchVisualizationState(context, statePatch, {
    targetIds: [visualizationTargetKey(AIRBOX_VISUALIZATION_TARGET)],
  });
  const revision = state?.revision;
  if (typeof revision === "number" && receipt) {
    context.visualization?.patchTargetPending(
      AIRBOX_VISUALIZATION_TARGET,
      persistentVisualizationTargetPatch(patch),
      revision,
      receipt.transactionId,
    );
  } else {
    context.visualization?.patchTarget(
      AIRBOX_VISUALIZATION_TARGET,
      persistentVisualizationTargetPatch(patch),
    );
  }
  return { status: "completed" };
}

async function patchVisualizationState(
  context: CommandContext,
  patch: VisualizationStatePatch,
  options: { flush?: boolean; targetIds?: readonly string[] } = {},
): Promise<{ transactionId: string } | null> {
  if (context.visualizationSync) {
    const receipt = context.visualizationSync.queuePatch(patch, options.targetIds);
    if (options.flush) {
      await context.visualizationSync.flushNow();
    }
    return receipt;
  }

  const state = await context.api?.visualization.patch(patch);
  if (state) {
    invalidateVisualizationState(context, state);
    return { transactionId: `direct-api:${state.revision}` };
  }
  return null;
}

function invalidateVisualizationState(
  context: CommandContext,
  state: Pick<VisualizationStateResource, "revision">,
): void {
  context.resources?.invalidate(VISUALIZATION_STATE_PATH, state.revision);
}

async function patchTargetOverrideResource(
  context: CommandContext,
  target: VisualizationTargetRef,
  patch: VisualizationTargetPatch,
): Promise<boolean> {
  const state = visualizationStateFromContext(context);
  if ((!context.visualizationSync && (!context.api || !context.resources)) || !state) {
    return false;
  }

  const receipt = await patchVisualizationState(
    context,
    {
      overrides: mergeVisualizationStateTargetOverride(
        state.overrides ?? [],
        target,
        patch,
      ),
    },
    { targetIds: [visualizationTargetKey(target)] },
  );
  if (receipt && typeof state.revision === "number") {
    context.visualization?.patchTargetPending(
      target,
      patch,
      state.revision,
      receipt.transactionId,
    );
  }
  return true;
}

async function clearTargetOverrideResource(
  context: CommandContext,
  target: VisualizationTargetRef,
): Promise<boolean> {
  const state = visualizationStateFromContext(context);
  if ((!context.visualizationSync && (!context.api || !context.resources)) || !state) {
    return false;
  }

  await patchVisualizationState(
    context,
    {
      overrides: (state.overrides ?? []).filter(
        (entry) => !visualizationStateOverrideMatchesTarget(entry, target),
      ),
    },
    { targetIds: [visualizationTargetKey(target)] },
  );
  context.visualization?.clearPendingTarget(target);
  return true;
}

function visualizationStateFromContext(
  context: CommandContext,
): VisualizationStateResource | null {
  const value = context.resourceData?.[VISUALIZATION_STATE_PATH];
  return value && typeof value === "object"
    ? (value as VisualizationStateResource)
    : null;
}

function asPatchDefaultsInput(value: unknown): PatchDefaultsInput | null {
  const record = asRecord(value);
  if (!record || !Array.isArray(record.targetKinds)) return null;
  const targetKinds = record.targetKinds.filter(isVisualizationTargetKind);
  const patch = asRecord(record.patch) as VisualizationTargetPatch | null;
  return targetKinds.length > 0 && patch
    ? {
        patch,
        targetKinds,
        ...(record.clearConflictingOverrides === true
          ? { clearConflictingOverrides: true }
          : {}),
      }
    : null;
}

function asSceneObjectRole(value: unknown): SceneObjectPresentationRole | undefined {
  return value === "antenna" ||
    value === "magnet" ||
    value === "conductor" ||
    value === "electrode" ||
    value === "auxiliary"
    ? value
    : undefined;
}

function resolveSceneObjectRole(
  context: CommandContext,
  objectId: string,
): SceneObjectPresentationRole | undefined {
  const scene = asRecord(context.resourceData?.[MODEL_SCENE_PATH]);
  const objects = Array.isArray(scene?.objects) ? scene.objects : [];
  for (const candidate of objects) {
    const record = asRecord(candidate);
    if (record?.id === objectId) {
      return asSceneObjectRole(record.role);
    }
  }
  return undefined;
}

function asRibbonSelectTargetInput(value: unknown): RibbonSelectTargetInput | null {
  const record = asRecord(value);
  if (!record) return null;
  const targetKind = record.targetKind;
  if (targetKind !== "all" && targetKind !== "airbox" && targetKind !== "object") {
    return null;
  }
  const tab =
    record.tab === "view" ||
    record.tab === "geometry" ||
    record.tab === "materials" ||
    record.tab === "physics" ||
    record.tab === "mesh"
      ? record.tab
      : undefined;
  return {
    targetKind,
    ...(typeof record.objectId === "string" && record.objectId.trim()
      ? { objectId: record.objectId.trim() }
      : {}),
    ...(typeof record.objectLabel === "string" && record.objectLabel.trim()
      ? { objectLabel: record.objectLabel.trim() }
      : {}),
    ...(asSceneObjectRole(record.objectRole)
      ? { objectRole: asSceneObjectRole(record.objectRole) }
      : {}),
    ...(tab ? { tab } : {}),
  };
}

function asOpenVisualizationInspectorInput(
  value: unknown,
): RibbonOpenVisualizationInspectorInput | null {
  const record = asRecord(value);
  if (!record) return null;
  const targetKind = record.targetKind;
  if (targetKind !== "airbox" && targetKind !== "object") return null;
  return {
    targetKind,
    ...(typeof record.objectId === "string" && record.objectId.trim()
      ? { objectId: record.objectId.trim() }
      : {}),
    ...(typeof record.objectLabel === "string" && record.objectLabel.trim()
      ? { objectLabel: record.objectLabel.trim() }
      : {}),
    ...(asSceneObjectRole(record.objectRole)
      ? { objectRole: asSceneObjectRole(record.objectRole) }
      : {}),
  };
}

function asPatchTargetInput(value: unknown): PatchTargetInput | null {
  const record = asRecord(value);
  if (!record) return null;
  const target = asVisualizationTargetRef(record.target);
  const patch = asRecord(record.patch) as VisualizationTargetPatch | null;
  return target && patch ? { patch, target } : null;
}

function asApplyGlobalQuantityInput(
  value: unknown,
): ApplyGlobalQuantityInput | null {
  const record = asRecord(value);
  const rawActiveQuantityId =
    typeof record?.activeQuantityId === "string"
      ? record.activeQuantityId.trim()
      : "";
  if (!record || !rawActiveQuantityId) return null;
  const activeQuantityId = normalizeQuantityIdOrDefault(rawActiveQuantityId);
  return {
    activeQuantityId,
    clearTargetQuantities: Boolean(record.clearTargetQuantities),
    requiresConfirmation: Boolean(record.requiresConfirmation),
    targetQuantityOverrideCount:
      typeof record.targetQuantityOverrideCount === "number"
        ? record.targetQuantityOverrideCount
        : 0,
  };
}

function clearTargetQuantityOverride(
  override: VisualizationStateResource["overrides"][number],
): VisualizationStateResource["overrides"][number] | null {
  if (!override.quantity) return override;
  const next: VisualizationStateResource["overrides"][number] = {
    scope: override.scope,
    scope_id: override.scope_id,
    ...(override.visible === undefined ? {} : { visible: override.visible }),
    ...(override.display ? { display: override.display } : {}),
    ...(override.style ? { style: override.style } : {}),
  };
  if (next.visible !== undefined || next.display || next.style) {
    return next;
  }
  return null;
}

function asVisualizationTargetRef(value: unknown): VisualizationTargetRef | null {
  const record = asRecord(value);
  if (!record) return null;
  const id = typeof record.id === "string" ? record.id : null;
  const kind = isVisualizationTargetKind(record.kind) ? record.kind : null;
  if (!id || !kind) return null;
  return {
    id,
    kind,
    label: typeof record.label === "string" ? record.label : null,
  };
}

function asPhysicsInteractionInput(
  value: unknown,
): { interactionId: PhysicsInteractionId; scope?: "global" } | null {
  const record = asRecord(value);
  if (!record) return null;
  const interactionId = record.interactionId;
  return typeof interactionId === "string" &&
    (BACKEND_INTERACTION_IDS as readonly string[]).includes(interactionId)
    ? { interactionId: interactionId as PhysicsInteractionId, ...(record.scope === "global" ? { scope: "global" as const } : {}) }
    : null;
}

export function isVisualizationTargetKind(
  value: unknown,
): value is VisualizationTargetKind {
  return (
    value === "airbox" ||
    value === "fdm-domain" ||
    value === "fdm-native-layer" ||
    value === "object" ||
    value === "part" ||
    value === "region"
  );
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function ribbonInteractionDiscretization(
  context: CommandContext,
): InteractionDiscretization {
  const rawResource = context.resourceData?.[SESSION_STATUS_RESOURCE_KEY];
  // Keep direct command consumers that predate session-status injection
  // compatible; live RibbonModule contexts publish the key explicitly and
  // therefore still fail closed while the lane is unresolved.
  if (rawResource === undefined) return "fem";
  const resource = asRecord(rawResource);
  const status = asRecord(resource?.data ?? resource);
  return normalizeInteractionDiscretization(resolveSessionDiscretization(status));
}

function airboxCommandDisabledReason(context: CommandContext): string | null {
  const lane = ribbonInteractionDiscretization(context);
  if (lane === "unknown") {
    return "Discretization lane is unresolved; airbox visualization is disabled.";
  }
  return null;
}

function requireResolvedAirboxLane(context: CommandContext): CommandResult | null {
  const reason = airboxCommandDisabledReason(context);
  return reason ? { message: reason, status: "failed" } : null;
}

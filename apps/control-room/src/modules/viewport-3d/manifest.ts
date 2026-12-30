import type { ModuleManifest } from "@/kernel/types";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import { isCenterModuleVisible } from "@/kernel/layout/layoutTypes";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import { resolveSessionDiscretization } from "@/kernel/resources/sessionDiscretization";
import { DEFAULT_CAMERA_REGISTRY_STATE } from "@/kernel/visualization/CameraRegistryController";
import { VIEWPORT_3D_QUALITY_PROFILE_LABELS } from "@/shared/viewport3dQualityLabels";

import {
  getViewport3DInspectorSnapshot,
  openViewport3DExportInspector,
  openViewport3DInspector,
  setViewport3DInspectorContext,
} from "./viewport3dInspectorState";
import { getViewport3DProjection, hasViewport3DProjectionOwner, toggleRegisteredViewport3DProjection } from "./viewport3dCameraCommands";
import { viewport3dStore } from "./viewport3dStore";
import { VIEW_DIRECTION_COMMANDS } from "./viewport3dViewDirections";
import type {
  Viewport3DDimensionFrameAnnotation,
  Viewport3DDimensionFrameDensity,
  Viewport3DDimensionFrameMode,
  Viewport3DFdmTopographyComponent,
  Viewport3DScaleUnitMode,
} from "./viewport3dStore";
import type { Viewport3DAppearanceSection } from "./viewport3dAppearancePreferences";
import {
  applyViewport3DTrimPreset,
  resolveViewport3DTrimAxisAlignedPlanarSlice,
  sameViewport3DTrimState,
  type Viewport3DTrimAxis,
  type Viewport3DTrimPreset,
} from "./viewport3dTrimModel";
import type { Viewport3DVisualProfileId } from "./viewport3dVisualProfile";

function isSavedMaterializedDatasetSelection(context: CommandContext): boolean {
  const selection = context.selection?.get();
  return selection?.kind === "results.materialized_dataset" &&
    selection.ref?.type === "materialized-dataset";
}

const VISUAL_PROFILE_COMMANDS: Array<{
  id: string;
  profileId: Viewport3DVisualProfileId;
  title: string;
}> = [
  {
    id: "viewport-3d.profile-interactive-lite",
    profileId: "interactive-lite",
    title: `Use ${VIEWPORT_3D_QUALITY_PROFILE_LABELS["interactive-lite"]} quality profile`,
  },
  {
    id: "viewport-3d.profile-interactive",
    profileId: "interactive",
    title: `Use ${VIEWPORT_3D_QUALITY_PROFILE_LABELS.interactive} quality profile`,
  },
  {
    id: "viewport-3d.profile-balanced",
    profileId: "balanced",
    title: `Use ${VIEWPORT_3D_QUALITY_PROFILE_LABELS.balanced} quality profile`,
  },
  {
    id: "viewport-3d.profile-figure",
    profileId: "figure",
    title: `Use ${VIEWPORT_3D_QUALITY_PROFILE_LABELS.figure} quality profile`,
  },
  {
    id: "viewport-3d.profile-capture",
    profileId: "capture",
    title: "Use Capture 3D Profile",
  },
];
const APPEARANCE_RESET_COMMANDS: Array<{
  id: string;
  section: Viewport3DAppearanceSection;
  title: string;
}> = [
  {
    id: "viewport-3d.reset-appearance-background",
    section: "background",
    title: "Reset 3D Background Preferences",
  },
  {
    id: "viewport-3d.reset-appearance-frame",
    section: "frame",
    title: "Reset 3D Frame Preferences",
  },
  {
    id: "viewport-3d.reset-appearance-lighting",
    section: "lighting",
    title: "Reset 3D Lighting Preferences",
  },
  {
    id: "viewport-3d.reset-appearance-effects",
    section: "effects",
    title: "Reset 3D Effects Preferences",
  },
  {
    id: "viewport-3d.reset-appearance-all",
    section: "all",
    title: "Reset All 3D Appearance Preferences",
  },
];
const DIMENSION_FRAME_MODE_COMMANDS: Array<{
  id: string;
  mode: Viewport3DDimensionFrameMode;
  title: string;
}> = [
  {
    id: "viewport-3d.dimension-frame-off",
    mode: "off",
    title: "Hide 3D Dimension Frame",
  },
  {
    id: "viewport-3d.dimension-frame-floor",
    mode: "floor",
    title: "Show 3D Floor Grid",
  },
  {
    id: "viewport-3d.dimension-frame-cage",
    mode: "cage",
    title: "Show 3D Dimension Cage",
  },
];
const DIMENSION_FRAME_ANNOTATION_COMMANDS: Array<{
  annotation: Viewport3DDimensionFrameAnnotation;
  id: string;
  title: string;
}> = [
  {
    annotation: "ticks",
    id: "viewport-3d.dimension-annotation-ticks",
    title: "Annotate 3D Frame With Tick Scales",
  },
  {
    annotation: "extents",
    id: "viewport-3d.dimension-annotation-extents",
    title: "Annotate 3D Frame With Overall Extents",
  },
  {
    annotation: "both",
    id: "viewport-3d.dimension-annotation-both",
    title: "Annotate 3D Frame With Ticks And Extents",
  },
];
const DIMENSION_FRAME_DENSITY_COMMANDS: Array<{
  density: Viewport3DDimensionFrameDensity;
  id: string;
  title: string;
}> = [
  {
    density: "auto",
    id: "viewport-3d.dimension-density-auto",
    title: "Use Auto Dimension Grid Density",
  },
  {
    density: "coarse",
    id: "viewport-3d.dimension-density-coarse",
    title: "Use Coarse Dimension Grid Density",
  },
  {
    density: "fine",
    id: "viewport-3d.dimension-density-fine",
    title: "Use Fine Dimension Grid Density",
  },
];
const SCALE_UNIT_COMMANDS: Array<{
  id: string;
  title: string;
  unitMode: Viewport3DScaleUnitMode;
}> = [
  {
    id: "viewport-3d.scale-unit-auto",
    title: "Use Automatic Scale Units",
    unitMode: "auto",
  },
  {
    id: "viewport-3d.scale-unit-nm",
    title: "Use Nanometer Scale Units",
    unitMode: "nm",
  },
  {
    id: "viewport-3d.scale-unit-um",
    title: "Use Micrometer Scale Units",
    unitMode: "um",
  },
  {
    id: "viewport-3d.scale-unit-mm",
    title: "Use Millimeter Scale Units",
    unitMode: "mm",
  },
  {
    id: "viewport-3d.scale-unit-m",
    title: "Use Meter Scale Units",
    unitMode: "m",
  },
];
const FDM_TOPOGRAPHY_COMPONENT_COMMANDS: Array<{
  component: Viewport3DFdmTopographyComponent;
  id: string;
  title: string;
}> = [
  {
    component: "z",
    id: "viewport-3d.fdm-topography-component-z",
    title: "Use Z FDM Topography",
  },
  {
    component: "magnitude",
    id: "viewport-3d.fdm-topography-component-magnitude",
    title: "Use Magnitude FDM Topography",
  },
  {
    component: "x",
    id: "viewport-3d.fdm-topography-component-x",
    title: "Use X FDM Topography",
  },
  {
    component: "y",
    id: "viewport-3d.fdm-topography-component-y",
    title: "Use Y FDM Topography",
  },
];
const TRIM_PRESET_COMMANDS: Array<{
  id: string;
  preset: Viewport3DTrimPreset;
  title: string;
}> = [
  {
    id: "viewport-3d.trim-preset-half-x",
    preset: "half-x",
    title: "Trim 3D Scene: Half X",
  },
  {
    id: "viewport-3d.trim-preset-half-y",
    preset: "half-y",
    title: "Trim 3D Scene: Half Y",
  },
  {
    id: "viewport-3d.trim-preset-half-z",
    preset: "half-z",
    title: "Trim 3D Scene: Half Z",
  },
  {
    id: "viewport-3d.trim-preset-quarter",
    preset: "quarter",
    title: "Trim 3D Scene: Quarter Cutaway",
  },
  {
    id: "viewport-3d.trim-preset-octant",
    preset: "octant",
    title: "Trim 3D Scene: Octant Cutaway",
  },
  {
    id: "viewport-3d.trim-preset-slab-z",
    preset: "slab-z",
    title: "Trim 3D Scene: Z Slab",
  },
];

function fdmTopographyDisabledReason(context: CommandContext): string | null {
  const resource = context.resourceData?.[SESSION_STATUS_RESOURCE_KEY];
  if (!resource || typeof resource !== "object" || Array.isArray(resource)) {
    return "Session domain capabilities are unavailable.";
  }
  const resourceRecord = resource as Record<string, unknown>;
  const record = resourceRecord.data && typeof resourceRecord.data === "object"
    ? resourceRecord.data as Record<string, unknown>
    : resourceRecord;
  const capabilities = record.capabilities;
  const discretization = resolveSessionDiscretization(
    record as Parameters<typeof resolveSessionDiscretization>[0],
  );
  const structuredGrid =
    capabilities && typeof capabilities === "object" && !Array.isArray(capabilities)
      ? (capabilities as Record<string, unknown>).structured_grid
      : null;
  const explicitTopology =
    capabilities && typeof capabilities === "object" && !Array.isArray(capabilities)
      ? (capabilities as Record<string, unknown>).explicit_topology
      : null;

  if (discretization === "fem" || explicitTopology === true) {
    return "Voxel topography is not applicable to a FEM explicit-topology session.";
  }
  if (discretization !== "fdm" || structuredGrid !== true) {
    return "Voxel topography requires an FDM structured-grid session.";
  }
  return null;
}

export const viewport3dManifest: ModuleManifest = {
  id: "viewport-3d",
  title: "3D Viewport",
  version: "0.1.0",
  slots: ["viewport-main"],
  component: () => import("./Viewport3DModule"),
  contributes: {
    commands: [
      {
        id: "viewport-3d.open",
        title: "Open 3D Scene",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: (context) =>
          context.layout?.get().activeViewportMainModuleId === "viewport-3d",
        run: (context) => {
          context.layout?.setActiveViewportMainModule("viewport-3d");
          context.layout?.setFocusedSlot("viewport-main");
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.fit",
        title: "Fit 3D View",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        run: () => {
          viewport3dStore.requestFit();
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.fit-selection",
        title: "Fit 3D View to Selection",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        run: () => {
          viewport3dStore.requestFit("selection");
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.reset-camera",
        title: "Reset 3D Camera",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        run: (context) => {
          viewport3dStore.resetCamera();
          if (!isSavedMaterializedDatasetSelection(context)) {
            context.cameraRegistry?.patchCamera(DEFAULT_CAMERA_REGISTRY_STATE);
          }
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.open-camera-dialog",
        title: "Open 3D Camera Controls",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => getViewport3DInspectorSnapshot().context === "view" && getViewport3DInspectorSnapshot().section === "view",
        run: (context) => {
          openViewport3DInspector("view");
          context.layout?.setPanelVisible("right", true);
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.capture-frame",
        title: "Capture 3D Frame",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        run: () => {
          viewport3dStore.requestCapture();
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.export-model",
        title: "Export 3D model",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isEnabled: ({ layout }) => {
          const view = layout?.get();
          return !view || isCenterModuleVisible(view, "viewport-3d");
        },
        disabledReason: () => "Open the 3D viewport to export a model.",
        run: () => {
          viewport3dStore.openExport3DDialog();
          return { status: "completed" };
        },
      },
      ...VIEW_DIRECTION_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        run: () => {
          viewport3dStore.requestViewDirection(command.direction);
          return { status: "completed" as const };
        },
      })),
      {
        id: "viewport-3d.toggle-viewcube",
        title: "Toggle ViewCube",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => viewport3dStore.getSnapshot().widgets.viewCubeVisible,
        run: () => {
          viewport3dStore.toggleViewCube();
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.inspect-toggle",
        title: "Inspect Field Value",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => viewport3dStore.getSnapshot().widgets.inspectEnabled,
        run: () => {
          viewport3dStore.toggleInspect();
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.trim-toggle",
        title: "Toggle 3D Trim Cutaway",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => viewport3dStore.getSnapshot().widgets.trim.mode !== "off",
        run: () => {
          viewport3dStore.toggleTrim();
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.trim-reset",
        title: "Reset 3D Trim Cutaway",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        run: () => {
          viewport3dStore.resetTrim();
          return { status: "completed" };
        },
      },
      ...TRIM_PRESET_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        isActive: () => {
          const current = viewport3dStore.getSnapshot().widgets.trim;
          if (current.mode === "off") return false;
          return sameViewport3DTrimState(
            current,
            applyViewport3DTrimPreset(current, command.preset),
          );
        },
        run: () => {
          viewport3dStore.applyTrimPreset(command.preset);
          return { status: "completed" as const };
        },
      })),
      {
        id: "viewport-3d.trim-toggle-axis",
        title: "Toggle 3D Trim Box Axis",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        requiresInput: true,
        isActive: (context) => {
          const input =
            context.input && typeof context.input === "object"
              ? (context.input as { axis?: unknown })
              : null;
          const axis = input?.axis;
          const idx: 0 | 1 | 2 | null =
            axis === "x" ? 0 : axis === "y" ? 1 : axis === "z" ? 2 : null;
          if (idx === null) return false;
          const trim = viewport3dStore.getSnapshot().widgets.trim;
          if (trim.mode !== "box") return false;
          return trim.boxMin[idx] > 1e-4 || trim.boxMax[idx] < 1 - 1e-4;
        },
        run: (context) => {
          const input =
            context.input && typeof context.input === "object"
              ? (context.input as { axis?: unknown })
              : null;
          const axis = input?.axis as Viewport3DTrimAxis | undefined;
          const idx: 0 | 1 | 2 | null =
            axis === "x" ? 0 : axis === "y" ? 1 : axis === "z" ? 2 : null;
          if (idx === null) {
            return { message: "Trim axis must be x, y, or z.", status: "failed" };
          }
          const trim = viewport3dStore.getSnapshot().widgets.trim;
          const nextMin: [number, number, number] = [...trim.boxMin];
          const nextMax: [number, number, number] = [...trim.boxMax];
          const axisCurrentlyTrimmed =
            trim.mode === "box" &&
            (nextMin[idx] > 1e-4 || nextMax[idx] < 1 - 1e-4);
          if (axisCurrentlyTrimmed) {
            nextMin[idx] = 0;
            nextMax[idx] = 1;
          } else {
            nextMin[idx] = 0;
            nextMax[idx] = 0.5;
          }
          viewport3dStore.setTrim({
            boxMax: nextMax,
            boxMin: nextMin,
            mode: "box",
          });
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.trim-set-box-bound",
        title: "Set 3D Trim Box Bound",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        requiresInput: true,
        run: (context) => {
          const input =
            context.input && typeof context.input === "object"
              ? (context.input as {
                  axis?: unknown;
                  bound?: unknown;
                  percent?: unknown;
                })
              : null;
          if (!input) {
            return {
              message: "Invalid 3D trim box bound parameters.",
              status: "failed",
            };
          }
          const axis = input.axis;
          const bound = input.bound;
          const rawPercent = input.percent;
          const idx: 0 | 1 | 2 | null =
            axis === "x" ? 0 : axis === "y" ? 1 : axis === "z" ? 2 : null;
          if (
            idx === null ||
            (bound !== "min" && bound !== "max") ||
            typeof rawPercent !== "number" ||
            !Number.isFinite(rawPercent)
          ) {
            return {
              message: "Invalid 3D trim box bound parameters.",
              status: "failed",
            };
          }
          const trim = viewport3dStore.getSnapshot().widgets.trim;
          const nextMin: [number, number, number] = [...trim.boxMin];
          const nextMax: [number, number, number] = [...trim.boxMax];
          const frac = Math.min(1, Math.max(0, rawPercent / 100));
          if (bound === "min") {
            nextMin[idx] = Math.min(frac, Math.max(0, nextMax[idx] - 0.02));
          } else {
            nextMax[idx] = Math.max(frac, Math.min(1, nextMin[idx] + 0.02));
          }
          viewport3dStore.setTrim({
            boxMax: nextMax,
            boxMin: nextMin,
            mode: "box",
          });
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.trim-reset-axis",
        title: "Reset 3D Trim Box Axis",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        requiresInput: true,
        run: (context) => {
          const input =
            context.input && typeof context.input === "object"
              ? (context.input as { axis?: unknown })
              : null;
          const axis = input?.axis;
          const idx: 0 | 1 | 2 | null =
            axis === "x" ? 0 : axis === "y" ? 1 : axis === "z" ? 2 : null;
          if (idx === null) {
            return { message: "Trim axis must be x, y, or z.", status: "failed" };
          }
          const trim = viewport3dStore.getSnapshot().widgets.trim;
          const nextMin: [number, number, number] = [...trim.boxMin];
          const nextMax: [number, number, number] = [...trim.boxMax];
          nextMin[idx] = 0;
          nextMax[idx] = 1;
          viewport3dStore.setTrim({ boxMax: nextMax, boxMin: nextMin });
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.trim-open-in-2d",
        title: "Inspect Active 3D Trim Slice in 2D View",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isEnabled: () =>
          resolveViewport3DTrimAxisAlignedPlanarSlice(
            viewport3dStore.getSnapshot().widgets.trim,
          ) !== null,
        disabledReason: () =>
          resolveViewport3DTrimAxisAlignedPlanarSlice(
            viewport3dStore.getSnapshot().widgets.trim,
          )
            ? null
            : "Enable an axis-aligned 3D trim plane to inspect it in 2D View.",
        run: (context) => {
          const slice = resolveViewport3DTrimAxisAlignedPlanarSlice(
            viewport3dStore.getSnapshot().widgets.trim,
          );
          if (!slice) {
            return {
              message:
                "Enable an axis-aligned 3D trim plane to inspect it in 2D View.",
              status: "failed",
            };
          }
          if (context.visualizationSync) {
            context.visualizationSync.queuePatch({
              planar: {
                crop: null,
                default_slice: {
                  operator: { kind: "plane_sample" },
                  plane: slice.plane,
                  position_fraction: slice.positionFraction,
                },
                source: { kind: "default" },
              },
            });
            void context.visualizationSync.flushNow?.();
          }
          context.layout?.setActiveViewportMainModule("field-map");
          context.layout?.setFocusedSlot("viewport-main");
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.dynamic-camera-peel-toggle",
        title: "Toggle Dynamic Camera Proximity Peel",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => viewport3dStore.getSnapshot().widgets.dynamicCameraPeel.enabled,
        run: () => {
          viewport3dStore.toggleDynamicCameraPeel();
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.dynamic-camera-peel-reset",
        title: "Reset Dynamic Camera Proximity Peel",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        run: () => {
          viewport3dStore.resetDynamicCameraPeel();
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.open-settings",
        title: "Open 3D Viewport Settings",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => getViewport3DInspectorSnapshot().context === "view",
        run: (context) => {
          openViewport3DInspector();
          context.layout?.setPanelVisible("right", true);
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.toggle-settings",
        title: "Toggle 3D View Inspector",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => getViewport3DInspectorSnapshot().context === "view",
        run: (context) => {
          if (getViewport3DInspectorSnapshot().context === "view" && context.layout?.get().panelVisible.right !== false) {
            setViewport3DInspectorContext("selection");
          } else {
            openViewport3DInspector();
            context.layout?.setPanelVisible("right", true);
          }
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.open-export",
        title: "Open 3D Export Panel",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => getViewport3DInspectorSnapshot().context === "export",
        run: (context) => {
          openViewport3DExportInspector();
          context.layout?.setPanelVisible("right", true);
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.toggle-export",
        title: "Toggle 3D Export Panel",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => getViewport3DInspectorSnapshot().context === "export",
        run: (context) => {
          if (getViewport3DInspectorSnapshot().context === "export" && context.layout?.get().panelVisible.right !== false) {
            setViewport3DInspectorContext("selection");
          } else {
            openViewport3DExportInspector();
            context.layout?.setPanelVisible("right", true);
          }
          return { status: "completed" };
        },
      },
      ...APPEARANCE_RESET_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        run: () => {
          viewport3dStore.resetAppearance(command.section);
          return { status: "completed" as const };
        },
      })),
      {
        id: "workspace.visualization-settings",
        title: "Visualization Settings",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        run: (context) => {
          openViewport3DInspector();
          context.layout?.setPanelVisible("right", true);
          return { status: "completed" };
        },
      },
      {
        id: "view-projection",
        title: "Toggle projection",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isEnabled: hasViewport3DProjectionOwner,
        disabledReason: () => "Open the 3D viewport to change its projection.",
        isActive: () => getViewport3DProjection() === "orthographic",
        run: () => toggleRegisteredViewport3DProjection()
          ? { status: "completed" }
          : { status: "cancelled", message: "The 3D camera is no longer available." },
      },
      {
        id: "viewport-3d.hsl-reference-auto",
        title: "HSL Reference Auto",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.hslReferenceMode === "auto",
        run: () => {
          viewport3dStore.setHslReferenceMode("auto");
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.hsl-reference-on",
        title: "Show HSL Reference",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.hslReferenceMode === "on",
        run: () => {
          viewport3dStore.setHslReferenceMode("on");
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.hsl-reference-off",
        title: "Hide HSL Reference",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.hslReferenceMode === "off",
        run: () => {
          viewport3dStore.setHslReferenceMode("off");
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.rotation-camera",
        title: "Use Free Camera Rotation",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.rotationMode === "camera",
        run: () => {
          viewport3dStore.setRotationMode("camera");
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.rotation-object",
        title: "Use Object-Bound Rotation",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.rotationMode === "object",
        run: () => {
          viewport3dStore.setRotationMode("object");
          return { status: "completed" };
        },
      },
      ...DIMENSION_FRAME_MODE_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.dimensionFrameMode ===
          command.mode,
        run: () => {
          viewport3dStore.setDimensionFrameMode(command.mode);
          return { status: "completed" as const };
        },
      })),
      ...DIMENSION_FRAME_ANNOTATION_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.dimensionFrameAnnotation ===
          command.annotation,
        run: () => {
          viewport3dStore.setDimensionFrameAnnotation(command.annotation);
          return { status: "completed" as const };
        },
      })),
      ...DIMENSION_FRAME_DENSITY_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.dimensionFrameDensity ===
          command.density,
        run: () => {
          viewport3dStore.setDimensionFrameDensity(command.density);
          return { status: "completed" as const };
        },
      })),
      {
        id: "viewport-3d.scale-labels-toggle",
        title: "Toggle 3D Scale Labels",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isActive: () => viewport3dStore.getSnapshot().widgets.scaleLabelsVisible,
        run: () => {
          const current =
            viewport3dStore.getSnapshot().widgets.scaleLabelsVisible;
          viewport3dStore.setScaleLabelsVisible(!current);
          return { status: "completed" };
        },
      },
      ...SCALE_UNIT_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.scaleUnitMode ===
          command.unitMode,
        run: () => {
          viewport3dStore.setScaleUnitMode(command.unitMode);
          return { status: "completed" as const };
        },
      })),
      {
        id: "viewport-3d.fdm-topography-toggle",
        title: "Toggle FDM Voxel Topography",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isEnabled: (context) => fdmTopographyDisabledReason(context) === null,
        disabledReason: fdmTopographyDisabledReason,
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.fdmTopographyEnabled,
        run: () => {
          const current =
            viewport3dStore.getSnapshot().widgets.fdmTopographyEnabled;
          viewport3dStore.setFdmTopographyEnabled(!current);
          return { status: "completed" };
        },
      },
      {
        id: "viewport-3d.fdm-topography-amplitude",
        title: "Set FDM Voxel Topography Amplitude",
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport",
        isEnabled: (context) => fdmTopographyDisabledReason(context) === null,
        disabledReason: fdmTopographyDisabledReason,
        run: (context) => {
          const value = Number(context.input);
          viewport3dStore.setFdmTopographyAmplitudeCells(value);
          return { status: "completed" };
        },
      },
      ...FDM_TOPOGRAPHY_COMPONENT_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        isEnabled: (context: CommandContext) =>
          fdmTopographyDisabledReason(context) === null,
        disabledReason: fdmTopographyDisabledReason,
        isActive: () =>
          viewport3dStore.getSnapshot().widgets.fdmTopographyComponent ===
          command.component,
        run: () => {
          viewport3dStore.setFdmTopographyComponent(command.component);
          return { status: "completed" as const };
        },
      })),
      ...VISUAL_PROFILE_COMMANDS.map((command) => ({
        id: command.id,
        title: command.title,
        group: "viewport-3d",
        category: "Viewport",
        scope: "viewport" as const,
        isActive: () =>
          viewport3dStore.getSnapshot().visualProfileId === command.profileId,
        run: () => {
          viewport3dStore.setVisualProfile(command.profileId);
          return { status: "completed" as const };
        },
      })),
    ],
  },
  emits: ["workspace:selection-changed"],
  listens: [
    "resource:invalidated",
    "viewport:mesh-size-bin-hovered",
    "workspace:selection-changed",
  ],
};
